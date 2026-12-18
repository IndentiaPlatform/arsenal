import test from 'node:test';
import assert from 'node:assert/strict';
import { randomBytes, randomUUID } from 'node:crypto';
import { mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { migrate } from './catalog.mjs';
import { sha, IndentiaDB } from './indentiadb.mjs';
import { stageScans } from './scans.mjs';
import { stageAccounts } from './accounts.mjs';
import { work, claim } from './jobs.mjs';
import { read, account, authenticate, effectiveGrants } from './state.mjs';
import { visible, decide } from './objects.mjs';
import { matchName, searchRequest } from './search.mjs';

const key = () => randomBytes(32).toString('base64url');
const grant = { repository: 'libs', actions: ['read'] };
const groupId = randomUUID();
const sources = [
  { ...grant, groupId },
  { ...grant, groupId: null, actions: ['write'] },
];

test('group removal preserves independent direct grants and rejects unknown privileges', () => {
  assert.deepEqual(effectiveGrants(sources), [{ repository: 'libs', actions: ['read', 'write'] }]);
  assert.deepEqual(effectiveGrants(sources.slice(1)), [{ repository: 'libs', actions: ['write'] }]);
  assert.throws(() => effectiveGrants([{ ...grant, groupId, actions: ['admin'] }]));
});

test('unknown or unverified legacy states never enable a download', () => {
  const row = { quarantine: 'not_quarantined', sha256: sha('foo'), sourceUnheld: true };
  assert.equal(visible(row), false);
  assert.equal(visible({ ...row, verifiedDownload: sha('bar') }), false);
  assert.equal(visible({ ...row, verifiedDownload: row.sha256, sourceUnheld: false }), false);
  assert.equal(visible({ ...row, verifiedDownload: row.sha256 }), true);
  assert.equal(visible({ ...row, verifiedDownload: row.sha256, quarantine: 'unknown' }), false);
});

test('artifact globs match a whole file name and treat regexp operators literally', () => {
  for (const [pattern, name, expected] of [
    ['*Log4?*.jar', 'log4j-core.jar', true],
    ['a?.jar', 'a🦊.jar', true],
    ['a[bc]*', 'ab', false],
    ['*.jar', 'a.jar.bak', false],
    ['*a*b', 'aaaab', true],
    ['foo.jar', 'fooXjar', false],
    ['*.*', 'filename', false],
  ])
    assert.equal(matchName(pattern, name), expected);
});

const endpoint = process.env.ARSENAL_TEST_DB;
async function setup(t) {
  assert.equal(new URL(endpoint).hostname, '127.0.0.1');
  const db = new IndentiaDB({ ARSENAL_TENANT: 'migration-' + randomUUID(), INDENTIADB_URL: endpoint });
  const dir = await mkdtemp(join(tmpdir(), 'arsenal-migration-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const storage = join(dir, 'storage');
  const file = join(dir, 'manifest');
  const manifest = (...rows) =>
    writeFile(
      file,
      [{ type: 'header', count: rows.length }, ...rows, { type: 'complete', count: rows.length }]
        .map((r) => JSON.stringify(r))
        .join('\n'),
    );
  const bytes = JSON.stringify({
    name: 'fixture',
    version: '1.0.0',
    lockfileVersion: 3,
    packages: {
      'node_modules/lodash': { version: '4.17.10', resolved: 'https://example.invalid/lodash-4.17.10.tgz' },
    },
  });
  const hash = sha(bytes),
    id = randomUUID();
  const base = {
    id,
    backend: 'filesystem',
    repository: 'libs',
    visibility: 'private',
    path: 'package-lock.json',
    key: hash,
    size: Buffer.byteLength(bytes),
    sha256: hash,
    quarantine: 'released',
  };
  await mkdir(join(dir, 'libs', hash.slice(0, 2)), { recursive: true });
  await writeFile(join(dir, 'libs', hash.slice(0, 2), hash), bytes);
  await manifest(
    base,
    { ...base, id: randomUUID(), path: 'log4j-core-2.14.jar' },
    { ...base, id: randomUUID(), path: 'log4j-blocked.jar', quarantine: 'rejected' },
  );
  const { revision: catalog } = await migrate(db, file, dir, storage);
  return { ctx: { db, storage, catalog }, base, manifest, file };
}

if (endpoint) {
  test('real IndentiaDB: import provenance, revoke inherited read and require explicit admin activation', async (t) => {
    const {
      ctx: { db },
      manifest,
      file,
    } = await setup(t);
    const row = {
      sourceId: randomUUID(),
      name: 'member',
      grants: effectiveGrants(sources),
      sources,
      wasActive: true,
      wasAdmin: false,
    };
    await manifest(row, { ...row, sourceId: randomUUID(), name: 'operator', wasAdmin: true });
    await stageAccounts(db, file);
    const token = key();
    await assert.rejects(account(db, 'member', { action: 'restore-admin' }, token));
    assert.equal((await account(db, 'operator', { action: 'restore-admin' }, key())).admin, true);
    await account(db, 'member', { action: 'rotate' }, token);
    await account(db, 'member', { action: 'revoke-group', groupId });
    await stageAccounts(db, file);
    assert.deepEqual((await authenticate(db, 'Bearer member:' + token)).grants, [
      { repository: 'libs', actions: ['write'] },
    ]);
  });
  test('real IndentiaDB: web and quick search honor tombstones, hidden results and exact repository scope', async (t) => {
    const { ctx, base } = await setup(t);
    const user = { name: 'member', admin: false, grants: [grant] };
    const get = async (query, web = false, admin = false) =>
      searchRequest(ctx, { ...user, admin }, new URLSearchParams(query), web, true);
    assert.equal((await get('repos=secret&name=*', true))[0], 403);
    assert.equal((await get('q=log4k'))[1].results.length, 1);
    assert.equal((await get('q=log4k', false, true))[1].results.length, 2);
    assert.equal((await get('q=log4k&limit=0'))[1].results.length, 0);
    assert.equal((await get('name=log4?-*.jar', true))[1].results.length, 1);
    await decide(ctx, 'libs', 'log4j-core-2.14.jar', base.sha256, 'deleted');
    assert.equal((await get('q=log4j'))[1].results.length, 0);
    assert.equal((await get('name=*.jar', true))[1].results.length, 0);
    assert.equal((await get('q=' + base.sha256))[1].results.length, 1);
  });
  test('real IndentiaDB: preserve pending jobs, failed scans and unsupported kinds without replay or early claim', async (t) => {
    const { ctx, base, manifest, file } = await setup(t);
    const future = Date.now() + 3600000;
    const pending = {
      id: randomUUID(),
      kind: 'hosted_upload',
      repository: base.repository,
      path: base.path,
      artifactId: base.id,
      digest: base.sha256,
      state: 'pending',
      attempts: 1,
      maxAttempts: 4,
      priority: 10,
      createdAt: Date.now(),
      nextAttemptAt: future,
    };
    await manifest({ ...pending, state: 'running' });
    await assert.rejects(stageScans(ctx, file), /running/);
    await manifest(
      pending,
      { ...pending, id: randomUUID(), kind: 'hosted_image' },
      { ...pending, id: randomUUID(), state: 'failed' },
    );
    assert.deepEqual(await stageScans(ctx, file), { pending: 1, review: 1, failed: 1, alreadyPresent: 0 });
    assert.equal(await claim(ctx.db), null);
    const job = await claim(ctx.db, future + 1);
    assert.equal(job.key, pending.id);
    assert.equal(job.data.attempts, 2);
    assert.equal((await stageScans(ctx, file)).alreadyPresent, 3);
    assert.equal((await read(ctx.db, 'jobs', job.key)).data.state, 'running');
    await manifest({ ...pending, priority: 1 });
    await assert.rejects(stageScans(ctx, file), /Conflicting/);
  });
  if (process.env.ARSENAL_TRIVY_CACHE && process.env.ARSENAL_TRIVY_BIN) {
    test('real IndentiaDB and offline Trivy: execute an imported hosted upload scan exactly once', async (t) => {
      const { ctx, base, manifest, file } = await setup(t);
      const id = randomUUID();
      await manifest({
        id,
        kind: 'hosted_upload',
        repository: base.repository,
        path: base.path,
        artifactId: base.id,
        digest: base.sha256,
        state: 'pending',
        attempts: 0,
        maxAttempts: 3,
        priority: 10,
        createdAt: Date.now(),
        nextAttemptAt: Date.now(),
      });
      assert.equal((await stageScans(ctx, file)).pending, 1);
      assert.deepEqual(await work(ctx.db, ctx), { key: id, completed: true });
      const { result } = (await read(ctx.db, 'jobs', id)).data;
      assert.equal(result.sha256, base.sha256);
      assert.ok(result.packages > 0);
      assert.ok(result.findings.some((f) => f.package === 'lodash'));
      assert.equal((await stageScans(ctx, file)).alreadyPresent, 1);
      assert.equal(await work(ctx.db, ctx), null);
    });
  }
}

if (endpoint) {
  test('real IndentiaDB: historical job receipts cannot execute or carry credentials', async (t) => {
    const {
      ctx: { db },
      manifest,
      file,
    } = await setup(t);
    const { stageHistory } = await import('./scans.mjs');
    const pending = { queue: 'backup_jobs', id: randomUUID(), createdAt: Date.now(), state: 'pending' };
    const done = { ...pending, id: 'compat-1', queue: 'compat_migration_jobs', state: 'COMPLETED' };
    await manifest({ ...pending, storage_destination: 'omitted', task: { kind: 'publish' } }, done);
    const result = await stageHistory(db, file);
    assert.equal(result.archived, 1);
    assert.equal(result.review, 1);
    assert.equal(result.remapped.length, 1);
    assert.equal((await stageHistory(db, file)).alreadyPresent, 2);
    assert.equal((await read(db, 'jobs', result.remapped[0].id)).data.state, 'archived');
    const entry = await read(db, 'jobs', pending.id);
    assert.deepEqual(entry.data.source, pending);
    assert.equal(entry.data.task, undefined);
    assert.equal(await claim(db), null);
    await manifest({ ...pending, state: 'completed' });
    await assert.rejects(stageHistory(db, file), /Conflicting/);
  });
}
