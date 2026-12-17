import test from 'node:test';
import { seaweed, damage } from './testdata/seaweed.mjs';
import assert from 'node:assert/strict';
import { spawn, execFile } from 'node:child_process';
import { createInterface } from 'node:readline';
import { promisify } from 'node:util';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { createServer } from 'node:http';
import { mkdtemp, rm, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { account } from './state.mjs';
import { IndentiaDB, sha } from './indentiadb.mjs';

const bin = process.env.ARSENAL_NATIVE_BIN,
  endpoint = process.env.ARSENAL_TEST_DB;
const real = process.env.ARSENAL_TEST_MATRIXHUB;
const git = (data) =>
  createHash('sha1')
    .update('blob ' + data.length + '\0')
    .update(data)
    .digest('hex');
const model = 'test-user/tiny';
const tensor = Buffer.from('{"weight":{"dtype":"F32","shape":[2],"data_offsets":[0,8]}}');
const weights = Buffer.concat([Buffer.alloc(8), tensor, Buffer.alloc(8)]);
weights.writeBigUInt64LE(BigInt(tensor.length));
const commit = 'a'.repeat(40);
const secret = () => randomBytes(32).toString('base64url');

async function mock(t, token) {
  const paths = new Map([
    ['config.json', Buffer.from('{"model_type":"mini"}')],
    ['docs/README.md', Buffer.from('# Demo')],
    ['weights.safetensors', weights],
  ]);
  let fault = '';
  const server = createServer((req, res) => {
    const path = new URL(req.url, 'http://localhost').pathname;
    if (req.headers.authorization !== 'Bearer ' + token) {
      res.writeHead(401).end();
      return;
    }
    if (path.endsWith('/revision/main')) {
      res.end(
        JSON.stringify({
          id: model,
          sha: commit,
          siblings: [...paths.keys()].map((rfilename) => ({ rfilename })),
        }),
      );
      return;
    }
    if (path.endsWith('/tree/' + commit)) {
      const rows = [...paths].map(([path, data]) => ({
        path,
        type: 'file',
        oid: git(data),
        size: data.length,
        ...(path.startsWith('weights') ? { lfs: { size: data.length, oid: sha(data), pointerSize: 124 } } : {}),
      }));
      if (fault === 'missing') rows.pop();
      if (fault === 'duplicate') rows.push(rows[0]);
      res.end(JSON.stringify(rows));
      return;
    }
    const key = path.split('/resolve/' + commit + '/')[1];
    if (!paths.has(key)) {
      res.writeHead(404).end();
      return;
    }
    if (fault === 'redirect') {
      res.writeHead(307, { Location: 'http://127.0.0.1:1/leak' }).end();
      return;
    }
    if (fault === 'pause') {
      setTimeout(() => res.end(), 500);
      return;
    }
    res.setHeader('X-Repo-Commit', fault === 'moved' ? 'b'.repeat(40) : commit);
    res.end(fault === 'bad-lfs' && key.startsWith('weights') ? Buffer.alloc(weights.length) : paths.get(key));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => server.close());
  return {
    url: 'http://127.0.0.1:' + server.address().port,
    fail(mode) {
      fault = mode;
    },
  };
}

for (const live of real ? [false, true] : [false]) {
  test(
    'model sync, review, HF download, optional reports and revocation ' + (live ? 'MatrixHub' : 'fixture'),
    { skip: !bin || !endpoint, timeout: 60000 },
    async (t) => {
      assert.equal(new URL(endpoint).hostname, '127.0.0.1');
      const root = await mkdtemp(join(tmpdir(), 'arsenal-model-'));
      const tenant = 'models-' + randomUUID();
      const db = new IndentiaDB({ ARSENAL_TENANT: tenant, INDENTIADB_URL: endpoint });
      const admin = secret(),
        reader = secret(),
        upstream = secret();
      await account(db, 'admin', { action: 'admin' }, admin);
      await account(db, 'reader', { action: 'create' }, reader);
      const permissions = (actions) =>
        account(db, 'reader', { action: 'permissions', grants: [{ repository: 'models', actions }] });
      const fixture = await mock(t, upstream);
      const url = live ? real : fixture.url;
      assert.equal(new URL(url).hostname, '127.0.0.1');
      const storage = live && process.env.ARSENAL_TEST_WEED ? await seaweed(t, root) : null;
      if (storage) t.diagnostic('MatrixHub to SeaweedFS');
      const env = {
        ...storage,
        ARSENAL_RUNTIME: 'indentiadb',
        ARSENAL_TENANT: tenant,
        INDENTIADB_URL: endpoint,
        ARSENAL_PORT: '0',
        ARSENAL_BLOB_ROOT: root,
        ARSENAL_MODEL_SOURCES: JSON.stringify([{ name: 'MATRIX', endpoint: url, authenticated: !live }]),
        ARSENAL_MODEL_TOKEN_MATRIX: upstream,
      };
      let proc;
      async function boot() {
        proc = spawn(bin, [], { env });
        for await (const line of createInterface({ input: proc.stderr })) {
          if (line.includes('listening on')) return line.split(' ').pop();
        }
        throw Error('API did not start');
      }
      t.after(async () => {
        proc?.kill();
        await rm(root, { force: true, recursive: true });
      });
      let base = await boot();
      const readerToken = 'reader:' + reader;
      const api = (path, body, user = 'admin:' + admin, method = body ? 'POST' : 'GET', headers = {}) =>
        fetch(base + path, {
          method,
          headers: { authorization: 'Bearer ' + user, 'content-type': 'application/json', ...headers },
          body: body ? JSON.stringify(body) : undefined,
        });
      const hub = '/huggingface/models',
        sync = '/api/v1/models/sync',
        catalog = '/api/v1/models/catalog/models';
      const request = { repository: 'models', source: 'MATRIX', model, revision: 'main' };
      const start = async () => {
        const r = await api(sync, request);
        assert.equal(r.status, 202);
        return (await r.json()).id;
      };
      async function wait(id) {
        for (let i = 0; i < 180; i++) {
          const r = await api(sync + '/' + id);
          assert.equal(r.status, 200);
          const job = await r.json();
          assert(!JSON.stringify(job).includes(upstream));
          if (!['running', 'publishing'].includes(job.state)) return job;
          await sleep(50);
        }
        throw Error('sync did not finish');
      }
      assert.equal((await api(sync, { ...request, source: 'unconfigured' })).status, 400);
      assert.equal((await api(sync, { ...request, model: 'org/../name' })).status, 400);
      assert.equal((await api(sync, request, readerToken)).status, 403);
      const sources = await (await api('/api/v1/models/sources')).json();
      assert.deepEqual(sources, [{ name: 'MATRIX', endpoint: url, authenticated: !live }]);
      if (!live) {
        for (const mode of ['missing', 'duplicate', 'redirect', 'moved', 'bad-lfs']) {
          fixture.fail(mode);
          const failed = await wait(await start());
          assert.equal(failed.state, 'failed', mode);
          assert.deepEqual(await (await api(catalog)).json(), []);
        }
        fixture.fail('pause');
        const id = await start();
        assert.equal((await api(sync + '/' + id, null, undefined, 'DELETE')).status, 204);
        assert.equal((await wait(id)).state, 'cancelled');
        fixture.fail('');
      }
      const done = await wait(await start());
      assert.equal(done.state, 'completed', JSON.stringify(done));
      assert.equal(done.completed, live ? 4 : 3);
      const detail = '/api/v1/models/snapshots/' + done.snapshot;
      const s = await (await api(detail)).json();
      assert.equal(s.state, 'review');
      assert.equal(s.imported_by, 'admin');
      assert.deepEqual(await (await api(hub + '/api/models')).json(), []);
      assert.equal(s.metadata.architecture, 'mini');
      assert.equal(s.metadata.tensorElements, 2);
      assert.equal((await api(hub + '/api/models/' + model)).status, 404);
      const change = (state, hash = s.sha256) =>
        api(detail + '/decision', { state, sha256: hash, expected_decisions: state === 'revoked' ? 1 : 0 });
      assert.equal((await change('released', sha('no'))).status, 409);
      assert.equal((await change('released')).status, 200);
      assert.equal((await api(detail, null, readerToken)).status, 404);
      await permissions(['read']);
      const rev = s.manifest.commit;
      const listed = await (await api(hub + '/api/models?search=tiny', null, readerToken)).json();
      assert.equal(listed[0].sha, rev);
      const refs = await (await api(hub + '/api/models/' + model + '/refs', null, readerToken)).json();
      assert.equal(refs.branches[0].targetCommit, rev);
      const file = hub + '/' + model + '/resolve/' + rev + '/docs/README.md';
      const get = (method = 'GET', headers = {}) => api(file, null, readerToken, method, headers);
      const head = await get('HEAD');
      assert.equal(head.status, 200);
      assert.equal(head.headers.get('x-repo-commit'), rev);
      assert.equal(head.headers.get('etag'), '"' + sha('# Demo') + '"');
      assert.equal(head.headers.get('content-length'), '6');
      const range = await get('GET', { range: 'bytes=2-4' });
      assert.equal(range.status, 206);
      assert.equal(range.headers.get('content-range'), 'bytes 2-4/6');
      assert.equal(await range.text(), 'Dem');
      assert.equal((await get('GET', { range: 'bytes=6-' })).status, 416);
      const report = { profile: 'code-review', sha256: s.sha256, report_sha256: sha('report') };
      assert.equal((await api(detail + '/evidence', report, readerToken)).status, 403);
      await permissions(['read', 'write']);
      assert.equal(
        (
          await api(
            detail + '/decision',
            { sha256: s.sha256, state: 'revoked', expected_decisions: 1 },
            readerToken,
          )
        ).status,
        403,
      );
      assert.equal(
        (await api(detail + '/evidence', { ...report, sha256: sha('wrong') }, readerToken)).status,
        409,
      );
      for (let i = 0; i < 2; i++) assert.equal((await api(detail + '/evidence', report, readerToken)).status, 204);
      const repeat = await wait(await start());
      assert.equal(repeat.snapshot, done.snapshot);
      assert.equal(repeat.reused, done.completed);
      const raw = await api(detail + '/manifest', null, readerToken);
      assert.equal(raw.headers.get('x-checksum-sha256'), s.sha256);
      assert.equal(sha(await raw.text()), s.sha256);
      proc.kill();
      base = await boot();
      const again = await (await api(detail, null, readerToken)).json();
      assert.equal(again.evidence.length, 1);
      assert.equal(again.state, 'released');
      assert.equal((await (await api(catalog, null, readerToken)).json()).length, 1);
      if (process.env.ARSENAL_TEST_HF_PYTHON) {
        const dest = join(root, 'client');
        await promisify(execFile)(
          process.env.ARSENAL_TEST_HF_PYTHON,
          [
            '-c',
            'from dotenv import load_dotenv; load_dotenv(); import sys; from huggingface_hub import snapshot_download; snapshot_download(sys.argv[1],local_dir=sys.argv[2])',
            model,
            dest,
          ],
          {
            cwd: root,
            env: {
              HOME: root,
              PATH: process.env.PATH,
              HF_TOKEN: readerToken,
              HF_ENDPOINT: base + hub,
              HF_HUB_DISABLE_TELEMETRY: '1',
            },
            timeout: 20000,
          },
        );
        assert.equal(await readFile(join(dest, 'docs/README.md'), 'utf8'), '# Demo');
        const blob = await readFile(join(dest, 'weights.safetensors'));
        assert.equal(sha(blob), s.manifest.files.find((f) => f.path === 'weights.safetensors').lfs.oid);
      }
      const hash = sha('# Demo');
      if (!storage || process.env.ARSENAL_TEST_AWS) {
        if (storage) await damage(root, storage, tenant, { sha256: hash, size: 6 });
        else await writeFile(join(root, tenant, hash.slice(0, 2), hash), 'broken');
        assert.equal((await get()).status, 422);
      }
      assert.equal((await change('revoked')).status, 200);
      assert.equal((await change('released')).status, 409); // stale approval cannot undo revocation
      assert.equal((await get('HEAD')).status, 404);
      assert.equal((await api(hub + '/api/models/' + model)).status, 404);
      assert.deepEqual(await (await api(catalog, null, readerToken)).json(), []);
    },
  );
}
