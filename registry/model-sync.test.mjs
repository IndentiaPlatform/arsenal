import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn, execFile } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import { mkdtemp, readFile, writeFile, rm } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { createInterface } from 'node:readline';
import { once } from 'node:events';
import { account, read } from './state.mjs';
import { IndentiaDB, sha } from './indentiadb.mjs';
import { schedules, tick } from './model-sync.mjs';

const bin = process.env.ARSENAL_NATIVE_BIN,
  endpoint = process.env.ARSENAL_TEST_DB;
const config = {
  name: 'GIT',
  repository: 'models',
  model: 'team/demo',
  intervalSeconds: 30,
  git: '/tmp/demo.git',
  branch: 'main',
  direction: 'both',
};
test('only operator-configured Git targets and non-overlapping schedule names', () => {
  const parse = (...rows) => schedules(JSON.stringify(rows));
  assert.deepEqual(parse(config), [config]);
  for (const change of [
    { git: 'ext::exit' },
    { git: 'https://test:secret@host/path' },
    { branch: '-opt' },
    { intervalSeconds: 0 },
    { extra: true },
    { direction: 'force' },
  ])
    assert.throws(() => parse({ ...config, ...change }));
  assert.throws(() => parse(config, config));
});

test(
  'Git LFS round trip, concurrent workers, review, restart and conflicting updates',
  { skip: !bin || !endpoint, timeout: 120000 },
  async (t) => {
    assert.equal(new URL(endpoint).hostname, '127.0.0.1');
    const root = await mkdtemp(join(tmpdir(), 'git-arsenal-'));
    const remote = join(root, 'upstream.git'),
      source = join(root, 'src');
    const env = {
      PATH: process.env.PATH,
      HOME: root,
      TMPDIR: root,
      GIT_CONFIG_GLOBAL: '/dev/null',
      GIT_CONFIG_NOSYSTEM: '1',
      GIT_AUTHOR_NAME: 'Test',
      GIT_AUTHOR_EMAIL: 'test@localhost',
      GIT_COMMITTER_NAME: 'Test',
      GIT_COMMITTER_EMAIL: 'test@localhost',
    };
    const git = async (cwd, ...args) => (await promisify(execFile)('git', args, { cwd, env })).stdout.trim();
    const local = (...args) => git(source, ...args);
    const apiEnv = {
      ARSENAL_TENANT: 'git-' + randomUUID(),
      INDENTIADB_URL: endpoint,
      ARSENAL_RUNTIME: 'indentiadb',
      ARSENAL_PORT: '0',
      ARSENAL_BLOB_ROOT: join(root, 'stage'),
    };
    const db = new IndentiaDB(apiEnv);
    const secret = randomBytes(32).toString('base64url');
    await account(db, 'admin', { action: 'admin' }, secret);
    let proc;
    async function close() {
      if (proc?.exitCode === null && !proc.signalCode) {
        const exit = once(proc, 'exit');
        proc.kill();
        await exit;
      }
    }
    t.after(async () => {
      await close();
      await rm(root, { recursive: true, force: true });
    });
    async function boot() {
      proc = spawn(bin, [], { env: apiEnv });
      for await (const line of createInterface({ input: proc.stderr })) {
        if (line.includes('listening on')) return line.split(' ').pop();
      }
      throw Error('API unavailable');
    }
    const base = await boot();
    await close();
    apiEnv.ARSENAL_PORT = new URL(base).port;
    apiEnv.ARSENAL_MODEL_PUBLIC_URL = base;
    apiEnv.ARSENAL_MODEL_SOURCES = JSON.stringify([
      { name: 'SOURCE', endpoint: base + '/huggingface/models', authenticated: true },
    ]);
    apiEnv.ARSENAL_MODEL_TOKEN_SOURCE = 'admin:' + secret;
    await boot();
    await git(root, 'init', '--bare', '--initial-branch=main', remote);
    await git(root, 'init', '--initial-branch=main', source);
    await local('remote', 'add', 'origin', remote);
    await local('lfs', 'install', '--local');
    await local('lfs', 'track', '*.model');
    const weight = randomBytes(1024 ** 2 + 1);
    await writeFile(join(source, 'data.model'), weight);
    async function push(note) {
      await writeFile(join(source, 'README.md'), note);
      await local('add', '.');
      await local('commit', '-m', note);
      await local('push', 'origin', 'main');
      return local('rev-parse', 'HEAD');
    }
    const first = await push('first');
    const worker = { ARSENAL_MODEL_API: base, ARSENAL_MODEL_CREDENTIAL: 'admin:' + secret };
    const schedule = { ...config, git: remote };
    let now = Date.now();
    const run = () => tick(db, schedule, worker, () => now);
    const api = async (path, body) => {
      const response = await fetch(base + path, {
        method: body ? 'POST' : 'GET',
        headers: { authorization: 'Bearer admin:' + secret, 'content-type': 'application/json' },
        body: typeof body === 'string' ? body : JSON.stringify(body),
      });
      assert(response.ok, path + ' ' + response.status);
      return response.json();
    };
    const release = async (id) => {
      const path = '/api/v1/models/snapshots/' + id;
      const record = await api(path);
      assert.equal(record.state, 'review');
      await api(path + '/decision', { state: 'released', expected_decisions: 0, sha256: record.sha256 });
      return record;
    };
    const next = () => {
      now += 30001;
      return run();
    };
    const pair = await Promise.all([run(), run()]);
    assert.deepEqual(pair.map((p) => p.state).sort(), ['completed', 'skipped'], JSON.stringify(pair));
    const initial = pair.find((p) => p.state === 'completed');
    assert.equal(initial.remote, first);
    assert.equal((await next()).pending, initial.pending);
    const original = await release(initial.pending);
    assert.equal(original.manifest.commit, first);
    assert.equal(original.manifest.files.find((f) => f.path === 'data.model').sha256, sha(weight));
    await close();
    await boot();
    assert.equal((await run()).state, 'skipped');
    assert.equal((await next()).release, first);
    const scheduled = {
      name: 'MATRIX',
      repository: 'mirror',
      model: config.model,
      source: 'SOURCE',
      revision: 'main',
      intervalSeconds: 30,
    };
    const sync = await tick(db, scheduled, worker, () => now);
    assert.equal(sync.state, 'completed');
    assert.equal((await api('/api/v1/models/snapshots/' + sync.snapshot)).state, 'review');
    assert.equal((await tick(db, scheduled, worker, () => now)).state, 'skipped');
    const watch = spawn(process.execPath, [fileURLToPath(new URL('./model-sync.mjs', import.meta.url)), 'watch'], {
      env: {
        ...env,
        ...worker,
        ARSENAL_TENANT: db.tenant,
        INDENTIADB_URL: endpoint,
        ARSENAL_MODEL_SCHEDULES: JSON.stringify([{ ...scheduled, name: 'WATCH', intervalSeconds: 1 }]),
      },
    });
    const runs = [];
    try {
      for await (const line of createInterface({ input: watch.stdout, signal: AbortSignal.timeout(20000) })) {
        runs.push(JSON.parse(line));
        if (runs.length === 2) break;
      }
    } finally {
      if (watch.exitCode === null) {
        const exited = once(watch, 'exit');
        watch.kill();
        await exited;
      }
    }
    assert.equal(runs.length, 2);
    assert(runs.every((r) => r.state === 'completed' && r.snapshot === sync.snapshot));
    assert.notEqual(runs[0].job, runs[1].job);
    assert(runs[1].next - runs[0].next >= 1000);
    const outgoing = randomBytes(1024 ** 2 + 27);
    const object = { oid: sha(outgoing), size: outgoing.length };
    const batch = await api('/huggingface/models/team/demo.git/info/lfs/objects/batch', {
      operation: 'upload',
      objects: [object],
    });
    const action = batch.objects[0].actions.upload.href;
    assert.equal(new URL(action).origin, base);
    assert.equal((await fetch(action, { method: 'PUT', body: outgoing })).status, 200);
    const update = async (note, changeWeight = false) => {
      const body = [
        { key: 'header', value: { summary: note } },
        { key: 'file', value: { path: 'README.md', content: note, encoding: 'utf-8' } },
        ...(changeWeight ? [{ key: 'lfsFile', value: { ...object, path: 'data.model', algo: 'sha256' } }] : []),
      ]
        .map((v) => JSON.stringify(v))
        .join('\n');
      return api('/huggingface/models/api/models/team/demo/commit/main', body);
    };
    const submitted = await update('Arsenal update', true);
    assert.equal((await next()).remote, first);
    await release(submitted.snapshot);
    const outbound = await next();
    assert.equal(outbound.state, 'completed', JSON.stringify(outbound));
    assert.notEqual(outbound.remote, first);
    assert.equal((await next()).remote, outbound.remote);
    assert.equal(await git(remote, 'rev-parse', 'main^'), first);
    await local('pull', '--ff-only', 'origin', 'main');
    assert.equal(await readFile(join(source, 'README.md'), 'utf8'), 'Arsenal update');
    assert.equal(sha(await readFile(join(source, 'data.model'))), sha(outgoing));
    const again = await push('incoming');
    const inbound = await next();
    assert.equal(inbound.remote, again, JSON.stringify(inbound));
    await release(inbound.pending);
    await next();
    const changed = await update('new local release');
    await release(changed.snapshot);
    const external = await push('external edit');
    assert.equal((await next()).reason, 'diverged');
    assert.equal(await git(remote, 'rev-parse', 'main'), external);
    assert.equal(JSON.stringify(await read(db, 'modelSchedules', 'GIT')).includes(secret), false);
  },
);
