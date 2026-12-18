import test from 'node:test';
import assert from 'node:assert/strict';
import { randomBytes, randomUUID } from 'node:crypto';
import { execFile, spawn } from 'node:child_process';
import { promisify } from 'node:util';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';

const run = promisify(execFile);

async function extract(t) {
  const cwd = await mkdtemp(join(tmpdir(), 'arsenal-package-'));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  const archive = await run('sh', [fileURLToPath(new URL('package.sh', import.meta.url))], {
    encoding: 'buffer',
  });
  const extract = spawn('tar', ['-xzf', '-'], { cwd });
  extract.stdin.end(archive.stdout);
  const [code] = await once(extract, 'exit');
  assert.equal(code, 0);
  return cwd;
}

test('standalone archive loads outside the checkout with no installed packages', async (t) => {
  const cwd = await extract(t);
  await run(process.execPath, ['--input-type=module', '-e', "await import('./registry/server.mjs')"], {
    cwd,
    env: {},
  });
});

if (process.env.ARSENAL_TEST_DB) {
  test(
    'real IndentiaDB: extracted CLI, API and separate worker share accounts, graph and jobs',
    { timeout: 30000 },
    async (t) => {
      const cwd = await extract(t);
      const endpoint = process.env.ARSENAL_TEST_DB;
      assert.equal(new URL(endpoint).hostname, '127.0.0.1');
      const env = {
        INDENTIADB_URL: endpoint,
        ARSENAL_TENANT: 'package-' + randomUUID(),
        ARSENAL_PORT: '0',
        ARSENAL_BLOB_ROOT: join(cwd, 'blobs'),
      };
      const token = randomBytes(32).toString('base64url');
      const cli = async (args, extra = {}) => {
        const { stdout } = await run(process.execPath, ['registry/cli.mjs', ...args], {
          cwd,
          env: { ...env, ...extra },
        });
        assert.equal(stdout.includes(token), false);
        return JSON.parse(stdout);
      };
      await cli(['account', 'admin', 'operator'], { ARSENAL_ACCOUNT_KEY: token });
      const { revision } = await cli(['publish', 'registry/example.json']);
      const proc = spawn(process.execPath, ['registry/cli.mjs', 'serve'], { cwd, env });
      t.after(() => {
        proc.kill();
      });
      const [ready] = await once(proc.stderr, 'data');
      const url = ready.toString().match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
      assert.ok(url);
      const call = (path, options = {}) =>
        fetch(url + path, { ...options, headers: { authorization: 'Bearer operator:' + token } });
      const submit = await call('/api/v1/jobs', {
        method: 'POST',
        body: JSON.stringify({ revision, kind: 'applications', issue: 'CVE-2021-44228' }),
      });
      assert.equal(submit.status, 202);
      const { id } = await submit.json();
      assert.deepEqual(await cli(['work']), { key: id, completed: true });
      const job = await (await call('/api/v1/jobs/' + id)).json();
      assert.equal(job.result.rows[0].application, 'Checkout');
      for (const kind of ['licenses', 'rejected', 'rebuilds', 'suppliers']) {
        const response = await call('/api/v1/supply-chain/' + revision + '/' + kind);
        assert.equal(response.status, 200);
        assert.ok((await response.json()).rows.length > 0);
      }
      await cli(['account', 'disable', 'operator']);
      assert.equal((await call('/api/v1/jobs/' + id)).status, 401);
    },
  );
}
