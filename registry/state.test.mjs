import test from 'node:test';
import assert from 'node:assert/strict';
import { randomBytes, randomUUID } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { once } from 'node:events';
import { IndentiaDB, sha } from './indentiadb.mjs';
import { stageAccounts } from './accounts.mjs';
import { claim, enqueue, finish, work } from './jobs.mjs';
import { account, authenticate, read, validateGrants } from './state.mjs';
import { publish } from './graph.mjs';
import { decide } from './objects.mjs';
import { server } from './server.mjs';

const key = () => randomBytes(32).toString('base64url');
const grant = { repository: 'libs', actions: ['read', 'write', 'delete'] };
const endpoint = process.env.ARSENAL_TEST_DB;
function connect() {
  assert.equal(new URL(endpoint).hostname, '127.0.0.1');
  return new IndentiaDB({ INDENTIADB_URL: endpoint, ARSENAL_TENANT: 'test-' + randomUUID() });
}
async function temp(t) {
  const dir = await mkdtemp(join(tmpdir(), 'arsenal-state-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

async function start(t, db, storage) {
  const http = server({ db, storage });
  http.listen(0, '127.0.0.1');
  await once(http, 'listening');
  t.after(() => new Promise((resolve) => http.close(resolve)));
  return (auth, path, options = {}) =>
    fetch('http://127.0.0.1:' + http.address().port + path, {
      ...options,
      headers: { ...(auth && { authorization: 'Bearer ' + auth }), ...options.headers },
    });
}

test('permission shape rejects wildcards, extra conditions and escalated roles', () => {
  for (const change of [
    { repository: '*' },
    { actions: ['admin'] },
    { actions: [] },
    { condition: 'locked' },
  ])
    assert.throws(() => validateGrants([{ ...grant, ...change }]));
});

test('missing credentials and backend failure both prevent access', async (t) => {
  const request = await start(
    t,
    {
      select: async () => {
        throw new Error('confidential');
      },
    },
    await temp(t),
  );
  assert.equal((await request(null, '/api/v1/me')).status, 401);
  const response = await request('alice:' + key(), '/api/v1/me');
  assert.equal(response.status, 503);
  assert.doesNotMatch(await response.text(), /confidential/);
});

if (endpoint) {
  test('real IndentiaDB: account import is inactive, idempotent and does not restore revoked grants', async (t) => {
    const db = connect(),
      file = join(await temp(t), 'users.jsonl'),
      token = key();
    const records = [
      { type: 'header', count: 1 },
      { name: '_robot', wasAdmin: true, sourceId: randomUUID(), grants: [grant] },
      { type: 'complete', count: 1 },
    ];
    const write = () => writeFile(file, records.map((r) => JSON.stringify(r)).join('\n'));
    await write();
    assert.equal((await stageAccounts(db, file)).staged, 1);
    const auth = 'Bearer _robot:' + token;
    assert.equal(await authenticate(db, auth), null);
    await account(db, '_robot', { action: 'rotate' }, token);
    assert.deepEqual(await authenticate(db, auth), { name: '_robot', admin: false, grants: [grant] });
    assert.equal(await authenticate(connect(), auth), null);
    assert.equal(JSON.stringify(await read(db, 'accounts', '_robot')).includes(token), false);
    await account(db, '_robot', { action: 'permissions', grants: [] });
    assert.equal((await stageAccounts(db, file)).staged, 0);
    assert.deepEqual((await authenticate(db, auth)).grants, []);
    records[1].sourceId = randomUUID();
    await write();
    await assert.rejects(stageAccounts(db, file), /another identity/);
    await account(db, '_robot', { action: 'rotate' }, key());
    assert.equal(await authenticate(db, auth), null);
  });

  test('real IndentiaDB: one winner under contention, expired workers cannot finish and retries are bounded', async () => {
    const db = connect();
    const id = await enqueue(db, { kind: 'rejected', revision: 'a'.repeat(64) });
    const winners = (await Promise.all(Array.from({ length: 8 }, () => claim(db, 100, 10)))).filter(Boolean);
    assert.equal(winners.length, 1);
    assert.equal(await claim(db, 109), null);
    const next = await claim(db, 110, 10);
    assert.equal(next.key, id);
    assert.equal(next.data.attempts, 2);
    assert.equal(await finish(db, winners[0], { rows: [] }, 108), false);
    assert.equal(await finish(db, next, { rows: [] }, 120), false);
    assert.equal(await finish(db, await claim(db, 121, 10), null, 122), true);
    assert.equal((await read(db, 'jobs', id)).data.state, 'failed');
    assert.equal(await claim(db, 134), null);
  });

  test('real IndentiaDB: HTTP release, search, download, revocation and deletion', async (t) => {
    const db = connect(),
      storage = await temp(t),
      request = await start(t, db, storage);
    const token = key(),
      auth = 'alice:' + token;
    await account(db, 'alice', { action: 'create' }, token);
    const path = '/artifactory/libs/demo/module.jar',
      body = 'example payload',
      digest = sha(body);
    const headers = { 'x-checksum-sha256': digest };
    const get = (url = path) => request(auth, url);
    const put = () => request(auth, path, { method: 'PUT', body, headers });
    const search = () => get('/api/v1/search/quick?repository=libs&q=MODULE').then((r) => r.json());
    const grants = (grants) => account(db, 'alice', { action: 'permissions', grants });
    assert.equal((await put()).status, 403);
    await grants([grant]);
    assert.equal((await get('/artifactory/other/demo/module.jar')).status, 403);
    assert.equal((await request(auth, path, { method: 'PUT', headers, body: 'bad' })).status, 422);
    assert.equal((await put()).status, 201);
    assert.equal((await put()).status, 409);
    assert.equal((await get()).status, 404);
    assert.deepEqual(await search(), { items: [] });
    assert.equal(await decide({ db }, 'libs', 'demo/module.jar', sha('other'), 'released'), null);
    await decide({ db }, 'libs', 'demo/module.jar', digest, 'released');
    assert.equal(await (await get()).text(), body);
    assert.equal((await search()).items[0].sha256, digest);
    await grants([]);
    assert.equal((await get()).status, 403);
    await grants([grant]);
    assert.equal((await request(auth, path, { method: 'DELETE', headers })).status, 200);
    assert.equal((await get()).status, 404);
    assert.deepEqual(await search(), { items: [] });
    await account(db, 'alice', { action: 'disable' });
    assert.equal((await get()).status, 401);
  });

  test('real IndentiaDB: queued graph answers survive API restart and require administrator access', async (t) => {
    const db = connect(),
      storage = await temp(t),
      request = await start(t, db, storage);
    const fixture = JSON.parse(await readFile(new URL('example.json', import.meta.url), 'utf8'));
    const { revision } = await publish(db, fixture);
    const token = key(),
      other = key(),
      auth = 'operator:' + token,
      user = 'user:' + other;
    await account(db, 'operator', { action: 'admin' }, token);
    await account(db, 'user', { action: 'create' }, other);
    const task = { revision, kind: 'applications', issue: 'CVE-2021-44228' };
    const url = '/api/v1/supply-chain/' + revision + '/applications?issue=' + task.issue;
    const post = (who) => request(who, '/api/v1/jobs', { method: 'POST', body: JSON.stringify(task) });
    assert.equal((await request(user, url)).status, 403);
    assert.equal((await post(user)).status, 403);
    const response = await post(auth);
    assert.equal(response.status, 202);
    const { id } = await response.json();
    const worker = new IndentiaDB({ INDENTIADB_URL: endpoint, ARSENAL_TENANT: db.tenant });
    assert.deepEqual(await work(worker), { key: id, completed: true });
    const fresh = await start(t, worker, storage);
    const job = '/api/v1/jobs/' + id;
    assert.equal((await fresh(user, job)).status, 403);
    const result = await (await fresh(auth, job)).json();
    assert.equal(result.state, 'completed');
    assert.equal(result.result.rows[0].application, 'Checkout');
    assert.deepEqual(result.result, await (await fresh(auth, url)).json());
    assert.equal(await work(worker), null);
  });
}

if (endpoint) {
  test('real IndentiaDB: publish the exact released inventory via a durable job and audit the bytes', async (t) => {
    const db = connect(),
      storage = await temp(t),
      request = await start(t, db, storage),
      token = key(),
      auth = 'admin:' + token;
    await account(db, 'admin', { action: 'admin' }, token);
    const body = await readFile(new URL('example.json', import.meta.url));
    const sha256 = sha(body),
      repository = 'inventory',
      path = 'shop.json';
    const headers = { 'x-checksum-sha256': sha256 };
    const post = (task) => request(auth, '/api/v1/jobs', { method: 'POST', body: JSON.stringify(task) });
    const task = { kind: 'publish', repository, path, sha256 };
    assert.equal((await post({ ...task, path: '../other.json' })).status, 400);
    assert.equal((await post({ ...task, url: 'https://example.invalid' })).status, 400);
    assert.equal(
      (await request(auth, '/artifactory/inventory/shop.json', { method: 'PUT', body, headers })).status,
      201,
    );
    const { id } = await (await post(task)).json();
    assert.equal((await work(db, { storage })).completed, false);
    await decide({ db }, repository, path, sha256, 'released');
    assert.equal((await work(db, { storage })).completed, true);
    const { result } = await (await request(auth, '/api/v1/jobs/' + id)).json();
    const response = await request(
      auth,
      '/api/v1/supply-chain/' + result.revision + '/applications?issue=CVE-2021-44228',
    );
    assert.deepEqual(
      (await response.json()).rows.map((row) => row.application),
      ['Checkout'],
    );
    const audit = async () => {
      const { id } = await (await post({ ...task, kind: 'integrity' })).json();
      assert.equal((await work(db, { storage })).completed, true);
      return (await read(db, 'jobs', id)).data.result.verified;
    };
    assert.equal(await audit(), true);
    await writeFile(join(storage, db.tenant, sha256.slice(0, 2), sha256), 'damaged');
    assert.equal(await audit(), false);
    assert.equal((await request(auth, '/artifactory/inventory/shop.json')).status, 422);
  });
}
