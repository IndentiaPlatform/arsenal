import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn, execFile } from 'node:child_process';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { mkdtemp, mkdir, writeFile, readdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { port, stop, ready, seaweed, damage } from './testdata/seaweed.mjs';
import { promisify } from 'node:util';
import { account } from './state.mjs';
import { IndentiaDB, sha } from './indentiadb.mjs';

const bin = process.env.ARSENAL_NATIVE_BIN,
  dbURL = process.env.ARSENAL_TEST_DB;
const python = process.env.ARSENAL_TEST_HF_PYTHON,
  weed = process.env.ARSENAL_TEST_WEED;
const large = process.env.ARSENAL_TEST_MODEL_DIR;
const secret = () => randomBytes(32).toString('base64url');
const hub = '/huggingface/models',
  model = 'team/model';
async function hash(stream) {
  const h = createHash('sha256');
  let n = 0;
  for await (const part of stream) {
    n += part.length;
    h.update(part);
  }
  return [h.digest('hex'), n];
}
test(
  'HF upload, review and verified downloads via ' + (weed ? 'SeaweedFS' : 'filesystem'),
  { skip: !bin || !dbURL, timeout: 1800000 },
  async (t) => {
    assert.equal(new URL(dbURL).hostname, '127.0.0.1');
    if (large) assert(weed && python, 'Large model checks require SeaweedFS and Python HF');
    const root = await mkdtemp(join(tmpdir(), 'arsenal-hf-')),
      tenant = 'upload-' + randomUUID();
    let server;
    const db = new IndentiaDB({ ARSENAL_TENANT: tenant, INDENTIADB_URL: dbURL });
    const admin = secret(),
      uploader = secret();
    await account(db, 'admin', { action: 'admin' }, admin);
    await account(db, 'contributor', { action: 'create' }, uploader);
    const writer = 'contributor:' + uploader;
    const p = await port(),
      url = 'http://127.0.0.1:' + p,
      stage = join(root, 'scratch');
    const storage = weed ? await seaweed(t, root) : {};
    t.after(async () => {
      await stop(server);
      await rm(root, { force: true, recursive: true });
    });
    async function boot() {
      server = spawn(bin, [], {
        env: {
          ARSENAL_TENANT: tenant,
          INDENTIADB_URL: dbURL,
          ARSENAL_RUNTIME: 'indentiadb',
          ARSENAL_PORT: String(p),
          ARSENAL_BLOB_ROOT: stage,
          ARSENAL_MODEL_PUBLIC_URL: url,
          ...storage,
        },
        stdio: 'ignore',
      });
      await ready(server, url + '/readyz', (r) => r.ok);
    }
    await boot();
    const api = (path, body, user = 'admin:' + admin) =>
      fetch(url + path, {
        method: body ? 'POST' : 'GET',
        headers: { authorization: 'Bearer ' + user, 'content-type': 'application/json' },
        body: !body ? undefined : typeof body === 'string' ? body : JSON.stringify(body),
      });
    const batch = hub + '/' + model + '.git/info/lfs/objects/batch';
    const request = { operation: 'upload', objects: [{ size: 5, oid: sha('valid') }] };
    assert.equal((await api(batch, request, writer)).status, 403);
    await account(db, 'contributor', {
      action: 'permissions',
      grants: [{ repository: 'models', actions: ['read', 'write'] }],
    });
    const r = await api(batch, request, writer);
    assert.equal(r.status, 200);
    const href = (await r.json()).objects[0].actions.upload.href;
    const put = (body) => fetch(href, { method: 'PUT', body });
    assert.equal((await put('wrong')).status, 422);
    assert.equal((await put('valid')).status, 200);
    assert.equal((await put('valid')).status, 403);
    const duplicate = await api(batch, { ...request, objects: [...request.objects, ...request.objects] }, writer);
    const duplicateLinks = (await duplicate.json()).objects;
    const copies = await Promise.all(
      duplicateLinks.map((item) => fetch(item.actions.upload.href, { method: 'PUT', body: 'valid' })),
    );
    assert.deepEqual(
      copies.map((r) => r.status),
      [200, 200],
    );
    const extra = await (await api(batch, request, writer)).json();
    await account(db, 'contributor', {
      action: 'permissions',
      grants: [{ repository: 'models', actions: ['read'] }],
    });
    assert.equal(
      (await fetch(extra.objects[0].actions.upload.href, { method: 'PUT', body: 'valid' })).status,
      403,
    );
    await account(db, 'contributor', {
      action: 'permissions',
      grants: [{ repository: 'models', actions: ['read', 'write'] }],
    });
    const newLink = (await (await api(batch, request, writer)).json()).objects[0].actions.upload.href;
    assert.equal((await fetch(newLink, { method: 'PUT', body: 'valid' })).status, 200);
    const commit = (where, op, who = writer, extra = {}) =>
      api(
        hub + '/api/models/' + where + '/commit/main',
        [{ key: 'header', value: { summary: 'update', ...extra } }, op].map((v) => JSON.stringify(v)).join('\n'),
        who,
      );
    const addition = { key: 'lfsFile', value: { path: 'proof.txt', algo: 'sha256', ...request.objects[0] } };
    assert.equal((await commit('team/another', addition)).status, 404);
    assert.equal((await commit(model, addition, 'admin:' + admin)).status, 404);
    assert.equal(
      (await commit(model, addition, writer, { arsenalGit: { commit: 'a'.repeat(40), name: 'UPSTREAM' } })).status,
      403,
    );
    assert.equal((await commit(model, { key: 'file', value: { path: '../bad.txt' } })).status, 400);
    assert.equal((await commit(model, addition, writer, { parentCommit: 'a'.repeat(40) })).status, 409);
    const files = large || join(root, 'source');
    if (!large) {
      await mkdir(files);
      const header = Buffer.from('{"w":{"dtype":"F32","shape":[2],"data_offsets":[0,8]}}');
      const weight = Buffer.concat([Buffer.alloc(8), header, Buffer.alloc(8)]);
      weight.writeBigUInt64LE(BigInt(header.length));
      await writeFile(join(files, 'model.safetensors'), weight);
      await writeFile(join(files, 'config.json'), '{"model_type":"demo"}');
      await writeFile(join(files, 'README.md'), '# Model');
    }
    const sdk = async (code) =>
      promisify(execFile)(
        python,
        [
          '-c',
          'from dotenv import load_dotenv; load_dotenv(); import sys; from huggingface_hub import HfApi; api=HfApi(); ' +
            code,
          model,
          files,
        ],
        {
          cwd: root,
          env: {
            PATH: process.env.PATH,
            HOME: root,
            TMPDIR: root,
            HF_ENDPOINT: url + hub,
            HF_TOKEN: writer,
            HF_HUB_DISABLE_TELEMETRY: '1',
            HF_HUB_DISABLE_XET: '1',
            HF_HUB_UPLOAD_TIMEOUT: '600',
          },
        },
      );
    if (python) {
      await sdk(
        'api.create_repo(sys.argv[1],private=True,exist_ok=True); ' +
          (large
            ? "from huggingface_hub import CommitOperationAdd; from pathlib import Path; api.create_commit(repo_id=sys.argv[1],commit_message='Production weights',operations=[CommitOperationAdd(f.name,str(f)) for f in Path(sys.argv[2]).iterdir()],num_threads=1)"
            : 'api.upload_folder(repo_id=sys.argv[1],folder_path=sys.argv[2])'),
      );
    } else {
      assert.equal((await commit(model, addition)).status, 200);
    }
    const [s] = await (await api('/api/v1/models/catalog/models')).json();
    assert.equal(s.state, 'review');
    const path = '/api/v1/models/snapshots/' + s.id;
    assert.equal((await api(hub + '/api/models/' + model)).status, 404);
    const decision = { state: 'released', sha256: s.sha256, expected_decisions: 0 };
    assert.equal((await api(path + '/decision', decision, writer)).status, 403);
    assert.equal((await api(path + '/decision', decision)).status, 200);
    await stop(server);
    if (weed) assert.deepEqual(await readdir(stage), []);
    await boot();
    const { manifest } = await (await api(path)).json();
    if (python)
      assert.deepEqual(
        manifest.files.map((f) => f.path),
        (await readdir(files, { recursive: true, withFileTypes: true }))
          .filter((f) => !f.isDirectory())
          .map((f) => join(f.parentPath, f.name).slice(files.length + 1))
          .sort(),
      );
    for (const f of manifest.files) {
      const expected = python ? await hash(createReadStream(join(files, f.path))) : [sha('valid'), 5];
      const res = await api(hub + '/' + model + '/resolve/' + manifest.commit + '/' + f.path, null, writer);
      assert.equal(res.status, 200, f.path);
      assert.deepEqual([f.sha256, f.size], expected);
      assert.deepEqual(await hash(res.body), expected, f.path);
    }
    t.diagnostic(JSON.stringify({ files: s.files, bytes: s.bytes, metadata: s.metadata, manifest: s.sha256 }));
    if (large) {
      assert(s.bytes > 900000000 && s.metadata.tensorElements > 0);
    } else if (python) {
      await sdk("api.upload_file(repo_id=sys.argv[1],path_or_fileobj=b'Update',path_in_repo='README.md')");
      const [next] = await (await api('/api/v1/models/catalog/models')).json();
      assert.equal(next.state, 'review');
      assert.equal(next.files, s.files);
      assert.equal(next.metadata.parent, s.commit);
    }
    if (weed && !large && process.env.ARSENAL_TEST_AWS) {
      // Only mutate the disposable loopback bucket owned by this test.
      const f = manifest.files[0];
      await damage(root, storage, tenant, f);
      const res = await api(hub + '/' + model + '/resolve/' + manifest.commit + '/' + f.path, null, writer);
      assert.equal(res.status, 422);
      t.diagnostic('A same-size corrupt object was rejected before download');
    }
  },
);
