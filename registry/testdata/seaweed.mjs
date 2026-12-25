import { randomBytes } from 'node:crypto';
import { spawn, execFile } from 'node:child_process';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createServer } from 'node:net';
import { once } from 'node:events';
import { promisify } from 'node:util';
import { setTimeout as sleep } from 'node:timers/promises';
const weed = process.env.ARSENAL_TEST_WEED;
const secret = () => randomBytes(32).toString('base64url');
export async function port() {
  const s = createServer().listen(0, '127.0.0.1');
  await once(s, 'listening');
  const p = s.address().port;
  s.close();
  await once(s, 'close');
  return p;
}
export async function stop(proc) {
  if (!proc || proc.exitCode !== null || proc.signalCode) return;
  const exit = once(proc, 'exit');
  proc.kill();
  const timer = setTimeout(() => proc.kill('SIGKILL'), 3000);
  await exit;
  clearTimeout(timer);
}
export async function ready(proc, url, ok) {
  for (let i = 0; i < 250 && proc.exitCode === null; i++) {
    try {
      if (ok(await fetch(url))) return;
    } catch {}
    await sleep(100);
  }
  throw Error('Service did not start at ' + url);
}
export async function seaweed(t, root) {
  const key = secret(),
    token = secret(),
    p = await port(),
    url = 'http://127.0.0.1:' + p;
  const proc = spawn(
    weed,
    [
      'mini',
      '-dir=' + join(root, 'sea'),
      '-ip=127.0.0.1',
      '-ip.bind=127.0.0.1',
      '-s3.port=' + p,
      '-bucket=arsenal-test',
      '-admin.ui=false',
      '-webdav=false',
      '-master.telemetry=false',
      '-master.volumeSizeLimitMB=512',
      '-volume.max=64',
    ],
    {
      cwd: root,
      env: { HOME: root, TMPDIR: root, AWS_ACCESS_KEY_ID: key, AWS_SECRET_ACCESS_KEY: token },
      stdio: 'ignore',
    },
  );
  t.after(() => stop(proc));
  await ready(proc, url + '/arsenal-test', (r) => r.status === 403);
  return {
    ARSENAL_MODEL_STORAGE: 'seaweedfs',
    ARSENAL_SEAWEEDFS_BUCKET: 'arsenal-test',
    ARSENAL_SEAWEEDFS_ENDPOINT: url,
    ARSENAL_SEAWEEDFS_ACCESS_KEY: key,
    ARSENAL_SEAWEEDFS_SECRET_KEY: token,
  };
}
export async function damage(root, storage, tenant, f) {
  if (new URL(storage.ARSENAL_SEAWEEDFS_ENDPOINT).hostname !== '127.0.0.1') throw Error('Loopback only');
  const body = join(root, 'damaged');
  await writeFile(body, Buffer.alloc(f.size, 0xff));
  const key = 'tenants/' + tenant + '/models/sha256/' + f.sha256.slice(0, 2) + '/' + f.sha256;
  await promisify(execFile)(
    process.env.ARSENAL_TEST_AWS,
    [
      '--endpoint-url',
      storage.ARSENAL_SEAWEEDFS_ENDPOINT,
      's3api',
      'put-object',
      '--bucket',
      storage.ARSENAL_SEAWEEDFS_BUCKET,
      '--key',
      key,
      '--body',
      body,
    ],
    {
      cwd: root,
      env: {
        PATH: process.env.PATH,
        HOME: root,
        AWS_EC2_METADATA_DISABLED: 'true',
        AWS_DEFAULT_REGION: 'us-east-1',
        AWS_ACCESS_KEY_ID: storage.ARSENAL_SEAWEEDFS_ACCESS_KEY,
        AWS_SECRET_ACCESS_KEY: storage.ARSENAL_SEAWEEDFS_SECRET_KEY,
      },
    },
  );
}
