// The same compatibility suite runs against either Rust entry point. Keep the
// source database, index listener and any personal service tokens out of env.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { once } from 'node:events';
import { randomBytes, randomUUID } from 'node:crypto';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { account } from './state.mjs';
import { IndentiaDB, sha } from './indentiadb.mjs';
import { decide } from './objects.mjs';
import { work } from './jobs.mjs';

const bin = process.env.ARSENAL_NATIVE_BIN;
const endpoint = process.env.ARSENAL_TEST_DB;
if (bin && endpoint) {
  test(
    'Rust with only IndentiaDB: browser login, live grants, typo and web search, replace, revoke, jobs',
    { timeout: 30000 },
    async (t) => {
      assert.equal(new URL(endpoint).hostname, '127.0.0.1');
      const root = await mkdtemp(join(tmpdir(), 'arsenal-native-'));
      const tenant = 'native-' + randomUUID();
      const db = new IndentiaDB({ ARSENAL_TENANT: tenant, INDENTIADB_URL: endpoint });
      const key = () => randomBytes(32).toString('base64url');
      const secret = key(),
        admin = key();
      await account(db, 'reader', { action: 'create' }, secret);
      await account(db, 'operator', { action: 'admin' }, admin);
      const env = {
        ARSENAL_RUNTIME: 'indentiadb',
        ARSENAL_TENANT: tenant,
        INDENTIADB_URL: endpoint,
        ARSENAL_PORT: '0',
        ARSENAL_BLOB_ROOT: root,
      };
      const app = spawn(bin, [], { env });
      t.after(async () => {
        if (app.exitCode === null && app.signalCode === null) {
          const exit = once(app, 'exit');
          app.kill();
          await exit;
        }
        await rm(root, { recursive: true, force: true });
      });
      // stderr can split a line between chunks or include a startup warning.
      let url;
      for await (const line of createInterface({ input: app.stderr })) {
        url = line.match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
        if (url) break;
      }
      assert.ok(url);
      const post = (route, body, headers = {}) =>
        fetch(url + route, {
          method: 'POST',
          headers: { 'content-type': 'application/json', ...headers },
          body: JSON.stringify(body),
        });
      const login = () => post('/api/v1/auth/login', { username: 'reader', password: secret });
      const get = (route, cookie) => fetch(url + route, { headers: { cookie } });
      const session = (r) => r.headers.get('set-cookie').split(';')[0];
      assert.equal((await post('/api/v1/auth/login', { username: 'reader', password: key() })).status, 401);
      const initial = session(await login());
      assert.equal((await get('/api/v1/auth/me', initial)).status, 200);
      const web = '/artifactory/api/search/artifact?name=log4?*&repos=libs';
      assert.equal((await get(web, initial)).status, 403);
      await account(db, 'reader', {
        action: 'permissions',
        grants: [{ repository: 'libs', actions: ['read'] }],
      });
      assert.equal((await get(web, initial)).status, 401);
      const response = await login();
      assert.equal(response.status, 200);
      for (const flag of ['HttpOnly', 'Secure', 'SameSite=Strict'])
        assert.ok(response.headers.get('set-cookie').includes(flag));
      const first = session(response);
      const cookie = session(await post('/api/v1/auth/refresh', {}, { cookie: first }));
      assert.equal((await get(web, first)).status, 401);
      const auth = { authorization: 'Bearer operator:' + admin };
      const path = 'my folder/log4j-2.14.jar';
      const endpointPath = '/artifactory/libs/' + encodeURI(path);
      const put = (bytes) =>
        fetch(url + endpointPath, {
          method: 'PUT',
          body: bytes,
          headers: { ...auth, 'x-checksum-sha256': sha(bytes) },
        });
      const hits = async () => (await (await get(web, cookie)).json()).results;
      for (const bytes of ['fixture one', 'fixture two']) {
        const digest = sha(bytes);
        assert.equal((await put(bytes)).status, 201);
        assert.deepEqual(await hits(), []);
        await decide({ db }, 'libs', path, digest, 'released');
        assert.equal((await hits())[0].uri, '/artifactory/api/storage/libs/my%20folder/log4j-2.14.jar');
        const info = await (await fetch(url + web, { headers: { cookie, 'X-Result-Detail': 'info' } })).json();
        assert.equal(info.results[0].sha256, digest);
        assert.equal(info.results[0].downloadable, true);
        const quick = await get('/api/v1/search/quick?q=log4k', cookie);
        assert.equal((await quick.json()).results[0].path, path);
        assert.equal(await (await get(endpointPath, cookie)).text(), bytes);
        const task = { kind: 'integrity', repository: 'libs', path, sha256: digest };
        assert.equal((await post('/api/v1/jobs', task, { cookie })).status, 403);
        const { id } = await (await post('/api/v1/jobs', task, auth)).json();
        assert.deepEqual(await work(db, { storage: root }), { key: id, completed: true });
        const job = await (await fetch(url + '/api/v1/jobs/' + id, { headers: auth })).json();
        assert.equal(job.result.verified, true);
        for (const route of ['/api/v1/jobs', '/api/v1/supply-chain']) {
          assert.equal((await get(route, cookie)).status, 403);
          const index = await (await fetch(url + route, { headers: auth })).json();
          assert.equal(index.more, false);
          if (route.endsWith('jobs')) assert.equal(index.items.find(i => i.id === id).state, 'completed');
          else assert.deepEqual(index.items, []);
        }
        const del = await fetch(url + endpointPath, {
          method: 'DELETE',
          headers: { ...auth, 'x-checksum-sha256': digest },
        });
        assert.equal(del.status, 200);
        assert.equal((await get(endpointPath, cookie)).status, 404);
        assert.deepEqual(await hits(), []);
      }
      assert.equal((await post('/api/v1/auth/logout', {}, { cookie })).status, 200);
      assert.equal((await get(web, cookie)).status, 401);
    },
  );
}
