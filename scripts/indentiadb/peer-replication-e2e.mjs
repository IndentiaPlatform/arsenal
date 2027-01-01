// Replicate container images between two real Arsenals, each on its own
// IndentiaDB, over HTTP. A relay between them counts what crosses the link and
// can cut a transfer, which is what a site-to-site connection does.
//
// registry-e2e.mjs provides a disposable engine to the command it runs. This
// script asks for it twice: once for the source and once for the replica.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { mkdtemp, mkdir, open, readFile, rm } from 'node:fs/promises';
import http from 'node:http';
import { networkInterfaces, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const self = fileURLToPath(import.meta.url);
const roles = ['SOURCE', 'REPLICA'];
const engineKeys = ['INDENTIADB_URL', 'ARSENAL_TENANT', 'INDENTIADB_TOKEN'];

// Collect one engine per role, then run the test inside both.
const depth = Number(process.env.PEER_E2E_ENGINES || 0);
if (depth > 0) {
  for (const key of engineKeys) process.env[roles[depth - 1] + '_' + key] = process.env[key];
}
if (depth < roles.length) {
  const harness = fileURLToPath(new URL('./registry-e2e.mjs', import.meta.url));
  const child = spawn(process.execPath, [harness, '--with-engine', process.execPath, self], {
    stdio: 'inherit', env: { ...process.env, PEER_E2E_ENGINES: String(depth + 1) },
  });
  const [code] = await once(child, 'exit');
  process.exit(code ?? 1);
}

const MIB = 1024 * 1024;
const REPLICATION = 'x-artifact-keeper-replication';
const arsenal = resolve(process.env.ARSENAL_TEST_BIN || 'target/debug/arsenal');
const work = await mkdtemp(join(process.env.ARSENAL_TEST_STATE_DIR || tmpdir(), 'arsenal-peers-'));
const secret = () => randomBytes(32).toString('base64url');
const digestOf = bytes => 'sha256:' + createHash('sha256').update(bytes).digest('hex');
const children = [];

// Arsenal refuses loopback peers whatever the allowlist says, so the relay
// listens on this machine's own private address.
const lan = Object.values(networkInterfaces()).flat()
  .find(a => a.family === 'IPv4' && !a.internal && /^(10|192\.168|172\.(1[6-9]|2\d|3[01]))\./.test(a.address))
  ?.address;
assert(lan, 'This test needs a private IPv4 address on this machine');

async function until(what, probe, seconds = 60) {
  const end = Date.now() + seconds * 1000;
  let last;
  while (Date.now() < end) {
    try { if (await probe()) return; last = undefined; } catch (error) { last = error; }
    await delay(250);
  }
  throw Error('Timed out waiting for ' + what + (last ? ': ' + last.message : ''));
}

async function freePort() {
  const server = http.createServer().listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();
  await new Promise(done => server.close(done));
  return port;
}

async function startArsenal(role) {
  const port = await freePort();
  const base = 'http://127.0.0.1:' + port;
  const dir = join(work, role);
  const password = 'Local7!' + secret();
  await mkdir(join(dir, 'storage'), { recursive: true });
  const log = await open(join(dir, 'arsenal.log'), 'a', 0o600);
  const child = spawn(arsenal, [], {
    cwd: dir, stdio: ['ignore', log.fd, log.fd],
    env: {
      RUNNER_TRACKING_ID: process.env.RUNNER_TRACKING_ID,
      HOME: dir, TMPDIR: dir, LANG: 'en_US.UTF-8', PATH: process.env.PATH,
      ...Object.fromEntries(engineKeys.map(key => [key, process.env[role + '_' + key]])),
      ADMIN_PASSWORD: password, JWT_SECRET: secret() + secret(), AK_ENV_FILE: '/dev/null',
      BIND_ADDRESS: '127.0.0.1:' + port, STORAGE_PATH: join(dir, 'storage'),
      GRPC_BIND_IP: '127.0.0.1', GRPC_PORT: '0', METRICS_BIND_IP: '127.0.0.1', METRICS_PORT: '0',
      ENVIRONMENT: 'development', DISABLE_TELEMETRY: 'true', RUST_LOG: 'info',
      PEER_INSTANCE_NAME: role.toLowerCase(), PEER_API_KEY: secret(), PEER_PUBLIC_ENDPOINT: base,
      AK_SSRF_ALLOW_PRIVATE_CIDRS: lan,
      SYNC_TASK_RETRY_BACKOFF_BASE_SECS: '2', SYNC_TASK_RETRY_BACKOFF_MAX_SECS: '5',
    },
  });
  await log.close();
  children.push(child);
  await until(role + ' to start', async () => {
    if (child.exitCode !== null) throw Error('exited with ' + child.exitCode);
    return (await fetch(base + '/health')).ok;
  }, 120);

  let bearer;
  async function call(path, { method = 'GET', body, headers = {}, expect = [200, 201, 202, 204] } = {}) {
    const raw = Buffer.isBuffer(body);
    const response = await fetch(base + path, {
      method, redirect: 'manual', signal: AbortSignal.timeout(60000),
      body: raw || body === undefined ? body : JSON.stringify(body),
      headers: {
        ...(bearer && { authorization: 'Bearer ' + bearer }),
        ...(body !== undefined && { 'content-type': raw ? 'application/octet-stream' : 'application/json' }),
        ...headers,
      },
    });
    if (!expect.includes(response.status)) {
      throw Error(role + ' ' + method + ' ' + path + ': ' + response.status + ' ' + (await response.text()).slice(0, 300));
    }
    return response;
  }
  const json = async (path, options) => (await call(path, options)).json();
  bearer = (await json('/api/v1/auth/login', { method: 'POST', body: { username: 'admin', password } })).access_token;
  assert(bearer);
  return { role, base, port, call, json, child };
}

// Forward everything to the replica; count layer uploads by digest.
async function startRelay(target) {
  const seen = { layers: [], cutNext: null };
  const server = http.createServer((request, response) => {
    const layer = request.method === 'PUT' && decodeURIComponent(request.url).match(/\/oci\/blobs\/(sha256:[0-9a-f]{64})/)?.[1];
    const entry = layer && { digest: layer, bytes: 0, started: performance.now(), ended: null };
    if (entry) {
      assert.equal(request.headers[REPLICATION], 'true');
      // Measure the upload through the relay, excluding the replica's commit and response.
      request.once('end', () => { entry.ended = performance.now(); });
      seen.layers.push(entry);
    }
    const upstream = http.request({
      host: '127.0.0.1', port: target.port, method: request.method, path: request.url, headers: request.headers,
    }, answer => {
      response.writeHead(answer.statusCode, answer.headers);
      answer.pipe(response);
    });
    upstream.on('error', () => response.destroy());
    request.on('error', () => upstream.destroy());
    request.on('data', chunk => {
      if (!entry) return;
      entry.bytes += chunk.length;
      if (seen.cutNext === layer && entry.bytes > 12 * MIB) {
        seen.cutNext = null;
        entry.cut = true;
        request.destroy();
        upstream.destroy();
      }
    });
    request.pipe(upstream);
  });
  server.listen(0, lan);
  await once(server, 'listening');
  const { port } = server.address();
  return { seen, url: 'http://' + lan + ':' + port, close: () => { server.closeAllConnections(); server.close(); } };
}

async function pushImage(at, repository, image, tags, layers) {
  const upload = async bytes => {
    const digest = digestOf(bytes);
    const start = await at.call('/v2/' + repository + '/' + image + '/blobs/uploads/', { method: 'POST' });
    const next = new URL(start.headers.get('location'), at.base);
    next.searchParams.set('digest', digest);
    await at.call(next.pathname + next.search, { method: 'PUT', body: bytes });
    return { digest, size: bytes.length };
  };
  const config = await upload(Buffer.from(JSON.stringify({
    architecture: 'amd64', os: 'linux', config: {}, created: '2026-01-01T00:00:00Z',
    rootfs: { type: 'layers', diff_ids: layers.map(digestOf) },
  })));
  const manifest = Buffer.from(JSON.stringify({
    schemaVersion: 2, mediaType: 'application/vnd.oci.image.manifest.v1+json',
    config: { mediaType: 'application/vnd.oci.image.config.v1+json', ...config },
    layers: await Promise.all(layers.map(async bytes => (
      { mediaType: 'application/vnd.oci.image.layer.v1.tar', ...await upload(bytes) }
    ))),
  }));
  for (const tag of tags) {
    await at.call('/v2/' + repository + '/' + image + '/manifests/' + tag, {
      method: 'PUT', body: manifest, headers: { 'content-type': 'application/vnd.oci.image.manifest.v1+json' },
    });
  }
  return digestOf(manifest);
}

const accept = { accept: 'application/vnd.oci.image.manifest.v1+json' };
async function tagDigest(at, repository, image, tag) {
  const response = await at.call('/v2/' + repository + '/' + image + '/manifests/' + tag,
    { headers: accept, expect: [200, 404] });
  return response.status === 200 ? digestOf(Buffer.from(await response.arrayBuffer())) : null;
}
async function verifyLayers(at, repository, image, layers) {
  for (const bytes of layers) {
    const response = await at.call('/v2/' + repository + '/' + image + '/blobs/' + digestOf(bytes));
    assert(Buffer.from(await response.arrayBuffer()).equals(bytes), 'layer bytes differ on the replica');
  }
}

let relay;
let passed = false;
try {
  const [source, replica] = await Promise.all(roles.map(startArsenal));
  relay = await startRelay(replica);
  const sent = bytes => relay.seen.layers.filter(entry => entry.digest === digestOf(bytes));

  for (const at of [source, replica]) {
    await at.call('/api/v1/repositories', { method: 'POST',
      body: { key: 'images', name: 'Images', format: 'docker', repo_type: 'local', visibility: 'private' } });
  }
  const images = await source.json('/api/v1/repositories/images');
  const { token } = await replica.json('/api/v1/auth/tokens',
    { method: 'POST', body: { name: 'replication', scopes: ['*'], expires_in_days: 1 } });
  assert(token);
  const peer = await source.json('/api/v1/peers',
    { method: 'POST', body: { name: 'homelab', endpoint_url: relay.url, api_key: token } });

  // Content that exists before the subscription, in and outside the policy.
  const base = randomBytes(20 * MIB);
  const v1 = [base, randomBytes(MIB)];
  const v2 = [base, randomBytes(MIB)];
  const other = [randomBytes(MIB)];
  const first = await pushImage(source, 'images', 'app', ['v1', 'latest'], v1);
  await pushImage(source, 'images', 'unwanted', ['v1'], other);

  // The link drops in the middle of the shared layer; replication recovers.
  relay.seen.cutNext = digestOf(base);
  const policy = await source.json('/api/v1/sync-policies', { method: 'POST', body: {
    name: 'selected-images', replication_mode: 'mirror',
    repo_selector: { match_repos: [images.id] }, peer_selector: { match_peers: [peer.id] },
    artifact_filter: { include_paths: ['v2/app/*'] },
  } });
  assert(policy.id);
  await source.call('/api/v1/sync-policies/evaluate', { method: 'POST' });

  await until('the peer to be online', async () =>
    (await source.json('/api/v1/peers/' + peer.id)).status === 'online', 120);
  await until('the first image on the replica', async () =>
    await tagDigest(replica, 'images', 'app', 'v1') === first
      && await tagDigest(replica, 'images', 'app', 'latest') === first, 240);
  await verifyLayers(replica, 'images', 'app', v1);
  assert.equal(sent(base).filter(entry => entry.cut).length, 1, 'the cut transfer was not exercised');
  // Both tags were replicated at the same time; each layer crossed once, and
  // the cut one went on where it stopped.
  const [begun, continued, ...again] = sent(base);
  assert(begun.cut && continued && !again.length, 'two tags sent the shared layer twice');
  const repeated = begun.bytes + continued.bytes - base.length;
  assert(continued.bytes < base.length && repeated >= 0 && repeated < 2 * MIB,
    'the cut layer was sent again: ' + begun.bytes + ' and then ' + continued.bytes + ' bytes');
  assert.equal(sent(v1[1]).length, 1, 'two tags sent the small layer twice');
  console.log('Verified an existing image, both tags and its bytes after a connection dropped at',
    (begun.bytes / MIB).toFixed(1), 'of 20 MiB; the rest was', (continued.bytes / MIB).toFixed(1), 'MiB');

  // A moved tag, and a layer the replica already holds.
  const baseSends = sent(base).length;
  const second = await pushImage(source, 'images', 'app', ['v2', 'latest'], v2);
  assert.notEqual(second, first);
  await until('the moved tag on the replica', async () =>
    await tagDigest(replica, 'images', 'app', 'latest') === second
      && await tagDigest(replica, 'images', 'app', 'v2') === second, 120);
  assert.equal(await tagDigest(replica, 'images', 'app', 'v1'), first);
  await verifyLayers(replica, 'images', 'app', v2);
  assert.equal(sent(base).length, baseSends, 'a layer the replica holds was sent again');
  console.log('Verified a moved tag, without resending the shared layer');

  // "Sync now" keeps to the policy, as the pass above did.
  const queued = await source.json('/api/v1/peers/' + peer.id + '/repositories/' + images.id + '/sync', { method: 'POST' });
  assert.equal(queued.tasks_queued, 0, 'sync now queued content the replica holds or the policy excludes');
  assert.equal(await tagDigest(replica, 'images', 'unwanted', 'v1'), null);
  assert.equal(sent(other[0]).length, 0);
  console.log('Verified that whole-repository passes keep to the policy filter');

  // 32 Mbit/s is 4 MiB/s, so 16 MiB takes about 4 seconds and not a fraction of one.
  await source.call('/api/v1/peers/' + peer.id + '/network-profile',
    { method: 'PUT', body: { max_bandwidth_bps: 4 * MIB * 8 } });
  await delay(11000); // the worker reads the limit on its next tick
  const large = [randomBytes(16 * MIB)];
  const third = await pushImage(source, 'images', 'app', ['v3'], large);
  await until('the paced image on the replica', async () =>
    await tagDigest(replica, 'images', 'app', 'v3') === third, 120);
  const [paced] = sent(large[0]);
  assert.equal(paced.bytes, large[0].length, 'expected a complete paced layer');
  const seconds = (paced.ended - paced.started) / 1000;
  assert(seconds > 2.5 && seconds < 15, 'a 16 MiB layer at 4 MiB/s took ' + seconds + ' s');
  console.log('Verified the bandwidth limit: 16 MiB in', seconds.toFixed(1), 's');

  for (const role of roles) {
    const log = await readFile(join(work, role, 'arsenal.log'), 'utf8');
    assert(!log.includes('unsupported registry query'), role + ' ran a query IndentiaDB rejects');
  }
  passed = true;
  console.log('Verified peer replication between two Arsenals on IndentiaDB');
} finally {
  relay?.close();
  for (const child of children) {
    if (child.exitCode !== null || child.signalCode !== null) continue;
    const exited = once(child, 'exit');
    child.kill('SIGTERM');
    const timer = setTimeout(() => child.kill('SIGKILL'), 10000);
    await exited;
    clearTimeout(timer);
  }
  if (passed || !process.env.ARSENAL_TEST_KEEP_LOGS) await rm(work, { recursive: true, force: true });
  else console.log('Private test logs:', work);
}
