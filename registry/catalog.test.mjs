import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { randomUUID } from 'node:crypto';
import { IndentiaDB, sha } from './indentiadb.mjs';
import { migrate, lookup } from './catalog.mjs';
import { retrieve } from './objects.mjs';
import { search } from './search.mjs';

async function setup(t) {
  const dir = await mkdtemp(join(tmpdir(), 'arsenal-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, 'catalog.jsonl');
  const storage = join(dir, 'store');
  const output = join(dir, 'download');
  const content = 'test payload';
  const row = {
    repository: 'libs',
    path: 'example/module-1.jar',
    key: sha(content),
    backend: 'filesystem',
    size: content.length,
    sha256: sha(content),
    visibility: 'private',
    quarantine: 'released',
  };
  const path = join(dir, row.repository, row.key.slice(0, 2));
  await mkdir(path, { recursive: true });
  await writeFile(join(path, row.key), content);
  const manifest = (...rows) =>
    writeFile(
      file,
      [{ type: 'header', count: rows.length }, ...rows, { type: 'complete', count: rows.length }]
        .map((r) => JSON.stringify(r))
        .join('\n'),
    );
  return { dir, file, storage, output, content, row, manifest };
}

test('migration rejects broken checksums, escapes, duplicate paths and truncated input', async (t) => {
  const { dir, file, storage, row, manifest } = await setup(t);
  const db = { tenant: 'demo' };
  const run = () => migrate(db, file, dir, storage);
  await manifest({ ...row, sha256: '0'.repeat(64) });
  await assert.rejects(run, /checksum/);
  await manifest({ ...row, key: '../escape' });
  await assert.rejects(run, /Unsafe/);
  await symlink(file, join(dir, 'libs', 'escape'));
  await manifest({ ...row, key: 'escape/file' });
  await assert.rejects(run);
  await manifest(row, row);
  await assert.rejects(run, /Duplicate/);
  await writeFile(file, '{"type":"header","count":1}\n' + JSON.stringify(row));
  await assert.rejects(run, /footer/);
});

if (process.env.ARSENAL_TEST_DB) {
  test('real IndentiaDB catalog migration, reimport, lookup and verified download', async (t) => {
    const { dir, file, storage, row, output, content, manifest } = await setup(t);
    const endpoint = process.env.ARSENAL_TEST_DB;
    assert.equal(new URL(endpoint).hostname, '127.0.0.1');
    const db = new IndentiaDB({ INDENTIADB_URL: endpoint, ARSENAL_TENANT: 'test-' + randomUUID() });
    await manifest(row, { ...row, path: 'other.jar', quarantine: 'rejected' });
    const { revision } = await migrate(db, file, dir, storage);
    assert.equal((await migrate(db, file, dir, storage)).revision, revision);
    assert.deepEqual(await lookup(db, revision, 'libs', 'MODULE'), [row]);
    assert.equal((await lookup(db, revision, 'libs', row.sha256)).length, 2);
    assert.deepEqual(await lookup(db, revision, 'other', row.sha256), []);
    await assert.rejects(retrieve(db, revision, 'libs', 'other.jar', output, storage), /not released/);
    await retrieve(db, revision, 'libs', row.path, output, storage);
    assert.equal(await readFile(output, 'utf8'), content);
    await assert.rejects(retrieve(db, revision, 'libs', row.path, output, storage), /EEXIST/);
  });
}

if (process.env.ARSENAL_TEST_DB) {
  test('real IndentiaDB: deletion and replacement never resurrect the catalog digest', async (t) => {
    const { Readable } = await import('node:stream');
    const { decide, resolve, upload } = await import('./objects.mjs');
    const { dir, file, storage, row, manifest } = await setup(t);
    const endpoint = process.env.ARSENAL_TEST_DB;
    assert.equal(new URL(endpoint).hostname, '127.0.0.1');
    const db = new IndentiaDB({ INDENTIADB_URL: endpoint, ARSENAL_TENANT: 'test-' + randomUUID() });
    await manifest(row);
    const { revision: catalog } = await migrate(db, file, dir, storage);
    const ctx = { db, storage, catalog };
    const { path, repository, sha256 } = row;
    const find = (term) => search(ctx, repository, term);
    assert.equal((await find(sha256)).length, 1);
    await decide(ctx, repository, path, sha256, 'deleted');
    assert.deepEqual(await find(sha256), []);
    assert.equal((await resolve(ctx, repository, path)).row.quarantine, 'deleted');
    await assert.rejects(
      retrieve(db, catalog, repository, path, join(dir, 'tombstoned'), storage),
      /not released/,
    );
    const changed = Buffer.from('updated');
    await upload(
      ctx,
      repository,
      path,
      Readable.from([changed]),
      sha(changed),
      changed.length,
      async () => true,
    );
    await decide(ctx, repository, path, sha(changed), 'released');
    assert.deepEqual(await find(sha256), []);
    assert.equal((await find('module'))[0].sha256, sha(changed));
  });
}
