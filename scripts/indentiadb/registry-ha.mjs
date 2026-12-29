#!/usr/bin/env node
// Two real Arsenal processes sharing an isolated graph on a disposable, local
// IndentiaDB CE. Never use an existing Arsenal endpoint or inherit its secrets.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { access, constants, mkdtemp, open, rm } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { IndentiaDB } from '../../registry/indentiadb.mjs';
import { account } from '../../registry/state.mjs';
import { claim, enqueue } from '../../registry/jobs.mjs';

const db = process.env.INDENTIADB_URL;
assert(/^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}$/.test(db) && new URL(db).port,
  'Set INDENTIADB_URL to the disposable test engine at http://127.0.0.1:<port>');
const bin = resolve(process.env.ARSENAL_TEST_BIN || 'target/debug/arsenal');
await access(bin, constants.X_OK);
const work = await mkdtemp(join(tmpdir(), 'arsenal-ha-'));
const local = '127.0.0.1';
const env = {
  RUNNER_TRACKING_ID: process.env.RUNNER_TRACKING_ID,
  HOME: work, TMPDIR: work, PATH: process.env.PATH, AK_ENV_FILE: '/dev/null',
  ENVIRONMENT: 'development', DISABLE_TELEMETRY: 'true', RUST_LOG: 'warn',
  ARSENAL_RUNTIME: 'full', ARSENAL_MULTI_NODE: 'true',
  INDENTIADB_URL: db, ARSENAL_TENANT: 'arsenal-ha-' + randomUUID(),
  ADMIN_PASSWORD: 'Local7!' + randomBytes(32).toString('base64url'),
  JWT_SECRET: randomBytes(64).toString('base64url'),
  STORAGE_PATH: join(work, 'storage'), BACKUP_PATH: join(work, 'backup'),
  GRPC_BIND_IP: local, GRPC_PORT: '0', METRICS_BIND_IP: local, METRICS_PORT: '0',
};
const children = new Set();
async function start(name, native = false) {
  const socket = createServer().listen(0, local);
  await once(socket, 'listening');
  const port = String(socket.address().port);
  const bind = local + ':' + port;
  await new Promise(done => socket.close(done));
  const log = await open(join(work, name + '.log'), 'a', 0o600);
  const settings = native ? {
    ARSENAL_RUNTIME: 'indentiadb', ARSENAL_MULTI_NODE: 'false',
    ARSENAL_PORT: port, ARSENAL_BLOB_ROOT: join(work, 'native-objects'),
  } : { BIND_ADDRESS: bind };
  const child = spawn(bin, [], {
    cwd: work, env: { ...env, ...settings }, stdio: ['ignore', log.fd, log.fd],
  });
  try { await once(child, 'spawn'); } finally { await log.close(); }
  children.add(child);
  child.once('exit', () => children.delete(child));
  const origin = 'http://' + bind;
  const deadline = Date.now() + 90000;
  while (Date.now() < deadline) {
    assert(children.has(child), name + ' exited with ' + child.exitCode);
    try {
      const ready = await fetch(origin + '/readyz', { signal: AbortSignal.timeout(2000), redirect: 'error' });
      await ready.body?.cancel();
      if (ready.ok) return { child, name, origin, native };
    } catch { /* Listener not bound yet. */ }
    await delay(250);
  }
  throw Error(name + ' did not become ready');
}
async function stop(child) {
  if (!children.has(child)) return;
  const exited = once(child, 'exit');
  child.kill('SIGTERM');
  const kill = setTimeout(() => child.kill('SIGKILL'), 10000);
  try { await exited; } finally { clearTimeout(kill); }
}
for (const signal of ['SIGINT', 'SIGTERM']) {
  process.once(signal, async () => {
    await Promise.all([...children].map(stop));
    await rm(work, { recursive: true, force: true });
    process.exit(1);
  });
}

let token;
async function request(node, path, method = 'GET', body, expected = [200]) {
  const headers = {};
  if (token) headers.authorization = 'Bearer ' + token;
  if (Buffer.isBuffer(body)) {
    headers['content-type'] = 'application/octet-stream';
    headers['x-checksum-sha256'] = createHash('sha256').update(body).digest('hex');
  } else if (body) {
    headers['content-type'] = 'application/json';
    body = JSON.stringify(body);
  }
  const response = await fetch(node.origin + path, {
    method, headers, body, redirect: 'error', signal: AbortSignal.timeout(90000),
  });
  console.log(node.name, method, path, response.status);
  assert(expected.includes(response.status), path + ' returned ' + response.status);
  return response;
}
async function login(node) {
  token = undefined;
  const auth = await request(node, '/api/v1/auth/login', 'POST',
    { username: 'admin', password: env.ADMIN_PASSWORD });
  token = (await auth.json()).access_token;
  assert(token);
}
async function mode(node, read_only, method = 'GET') {
  const status = await request(node, '/api/v1/admin/registry-mode', method,
    method === 'PUT' ? { read_only } : undefined);
  assert.deepEqual(await status.json(), { read_only, multi_node: !node.native });
}
const repo = '/api/v1/repositories/libs/';
const fixture = file => Buffer.from(env.ARSENAL_TENANT + '/' + file);
const publish = (node, file) => request(node, repo + 'artifacts/' + file, 'PUT', fixture(file), [200, 201]);
async function verify(node, file) {
  const result = await request(node, repo + 'download/' + file);
  assert.deepEqual(Buffer.from(await result.arrayBuffer()), fixture(file));
}

async function fullRegistry(abrupt) {
  const a = await start('node-a');
  const b = await start('node-b');
  await login(a);
  await mode(b, false);
  await request(a, '/api/v1/repositories', 'POST', {
    key: 'libs', name: 'Private libraries', format: 'generic', repo_type: 'local', visibility: 'private',
  }, [200, 201]);
  await Promise.all([publish(a, 'a.bin'), publish(b, 'b.bin')]);
  await Promise.all([verify(b, 'a.bin'), verify(a, 'b.bin')]);
  await mode(a, true, 'PUT');
  await mode(b, true);
  await login(b);
  for (const node of [a, b]) {
    const frozen = await request(node, repo + 'artifacts/rejected.bin', 'PUT', fixture('rejected'), [403]);
    assert.equal((await frozen.json()).code, 'REGISTRY_READ_ONLY');
    await request(node, '/artifactory/libs/a.bin', 'DELETE', undefined, [403]);
    const denied = await request(node, '/v2/libs/test/blobs/uploads/', 'POST', undefined, [403]);
    assert.equal((await denied.json()).errors[0].code, 'DENIED');
    await verify(node, 'a.bin');
  }
  if (abrupt) {
    // Drop a node without running its shutdown hooks. This targets only a
    // process created by this fixture, after both publishes have completed.
    const exited = once(a.child, 'exit');
    assert(a.child.kill('SIGKILL'));
    assert.equal((await exited)[1], 'SIGKILL');
  } else {
    await stop(a.child);
  }
  await mode(b, true);
  await verify(b, 'a.bin');
  if (abrupt) {
    // An unclean shutdown can leave a writer lease for up to 60 seconds.
    // Retry only this idempotent mode change. Report every 503 and bound
    // total recovery so a stuck lease cannot pass the test.
    const since = Date.now();
    let retries = 0;
    for (;;) {
      const result = await request(b, '/api/v1/admin/registry-mode', 'PUT', { read_only: false }, [200, 503]);
      assert(Date.now() - since < 90000, 'writer recovery exceeded 90s');
      if (result.ok) {
        assert.deepEqual(await result.json(), { read_only: false, multi_node: true });
        break;
      }
      await result.body?.cancel();
      ++retries;
      await delay(2000);
    }
    console.log('Write recovery (ms):', Date.now() - since, 'HTTP 503 responses:', retries);
    await mode(b, false);
  } else {
    await mode(b, false, 'PUT');
  }
  await publish(b, 'survivor.bin');
  const restarted = await start('node-a-restarted');
  await mode(restarted, false);
  await verify(restarted, 'survivor.bin');
  await verify(restarted, 'a.bin');
  await verify(restarted, 'b.bin');
  await request(restarted, repo + 'download/rejected.bin', 'GET', undefined, [404]);
  console.log('Passed concurrent writes, cross-node reads, maintenance, failover and restart.', abrupt ? '(SIGKILL)' : '(SIGTERM)');
}

async function checkNativeBrowserSession(node, password) {
  const session = '__Host-arsenal-session';
  const browser = (path, method, cookie, body) => fetch(node.origin + '/api/v1/auth/' + path, {
    method,
    headers: {
      'sec-fetch-site': 'same-origin',
      ...(cookie && { cookie }),
      ...(body && { 'content-type': 'application/json' }),
    },
    body: body && JSON.stringify(body),
    signal: AbortSignal.timeout(10000),
  });
  const cookies = async (res, active) => {
    assert.equal(res.status, 200);
    const { expires_in: ttl } = await res.json();
    assert(active ? ttl > 0 : ttl === 0);
    const headers = res.headers.getSetCookie();
    const hint = `ak_session=${active ? '1' : ''}`;
    assert(headers.includes(`${hint}; Max-Age=${ttl}; Path=/; Secure; SameSite=Strict`));
    const credential = headers.find(value => value.startsWith(session + '='));
    assert(credential?.endsWith(`; Max-Age=${ttl}; Path=/; Secure; HttpOnly; SameSite=Strict`));
    const pair = credential.split(';')[0];
    assert(active ? pair.length > session.length + 1 : pair === session + '=');
    return `${pair}; ${hint}`;
  };
  const issued = await cookies(await browser('login', 'POST', undefined, { username: 'admin', password }), true);
  const me = await browser('me', 'GET', issued);
  assert.equal(me.status, 200);
  assert.equal((await me.json()).username, 'admin');
  const renewed = await cookies(await browser('refresh', 'POST', issued), true);
  assert(issued !== renewed);
  await cookies(await browser('logout', 'POST', renewed), false);
  assert.equal((await browser('me', 'GET', renewed)).status, 401);
  console.log('Passed native browser sign-in, session refresh and logout.');
}

async function nativeRegistry() {
  const graph = new IndentiaDB(env);
  const key = randomBytes(32).toString('base64url');
  await account(graph, 'admin', { action: 'admin' }, key);
  await account(graph, 'user', { action: 'create' }, key);
  const job = await enqueue(graph, {
    kind: 'integrity', repository: 'libs', path: 'example.bin', sha256: 'a'.repeat(64),
  });
  const node = await start('native', true);
  await checkNativeBrowserSession(node, key);
  token = 'user:' + key;
  await request(node, '/api/v1/admin/registry-mode', 'PUT', { read_only: true }, [403]);
  token = 'admin:' + key;
  await mode(node, false);
  await mode(node, true, 'PUT');
  await mode(node, true);
  await request(node, '/artifactory/libs/example.bin', 'PUT', fixture('blocked'), [403]);
  assert.equal(await claim(graph), null);
  await mode(node, false, 'PUT');
  await mode(node, false);
  assert.equal((await claim(graph)).key, job);
  console.log('Passed native admin authorization, maintenance and worker pause/resume.');
}

let passed = false;
try {
  if (process.argv[2] === '--native') await nativeRegistry();
  else if (process.argv[2] === '--ui') {
    const { checkRegistryUI } = await import('../../web/scripts/registry-ui.mjs');
    const source = await start('registry-ui');
    await login(source);
    await request(source, '/api/v1/repositories', 'POST', {
      key: 'docker-hosted', name: 'Image proof', format: 'docker', repo_type: 'local', visibility: 'private',
    }, [200, 201]);
    await checkRegistryUI(source.origin, env.ADMIN_PASSWORD);
    await mode(source, false);
    const policy = await request(source, '/artifactory/api/repositories/docker-hosted/registry-policy');
    assert.deepEqual((await policy.json()).immutableTags, ['v*']);
  }
  else if (process.argv[2] === '--oci') {
    const { checkRegistry } = await import('./registry-oci.mjs');
    const source = await start('registry');
    await login(source);
    await checkRegistry(source, request, token);
  }
  else {
    assert(!process.argv[2] || process.argv[2] === '--crash', 'Expected no arguments, --crash, --native, --ui or --oci');
    await fullRegistry(process.argv[2] === '--crash');
  }
  passed = true;
} finally {
  await Promise.all([...children].map(stop));
  if (passed) await rm(work, { recursive: true, force: true });
  else console.error('Inspect private node logs and remove the temporary directory after diagnosis:', work);
}
