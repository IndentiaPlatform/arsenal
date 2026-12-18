// Snapshot replication for a dedicated model branch. Never check out remote files,
// run repo hooks, force-push or execute model code.
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, createWriteStream } from 'node:fs';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, isAbsolute } from 'node:path';
import { pipeline } from 'node:stream/promises';
import { check, sha } from './indentiadb.mjs';

const commit = /^[a-f0-9]{40}$/;
const pointer =
  /^version https:\/\/git-lfs\.github\.com\/spec\/v1\noid sha256:([a-f0-9]{64})\nsize (0|[1-9][0-9]*)\n$/;
const limit = 512 * 1024 ** 3;
const lfsPath = (dir, oid) => join(dir, '.git/lfs/objects', oid.slice(0, 2), oid.slice(2, 4), oid);
function diverged() {
  throw Object.assign(Error('Git and Arsenal diverged'), { code: 'DIVERGED' });
}
export function validateGit(s) {
  check(['both', 'pull', 'push'].includes(s.direction), 'Invalid direction');
  check(
    typeof s.branch === 'string' &&
      /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,200}$/.test(s.branch) &&
      !s.branch.includes('..') &&
      !s.branch.endsWith('.lock') &&
      !s.branch.endsWith('.'),
    'Invalid branch',
  );
  check(typeof s.git === 'string' && !/[\x00-\x20\\]/.test(s.git), 'Invalid Git path');
  if (!isAbsolute(s.git)) {
    const url = new URL(s.git);
    check(
      url.protocol === 'https:' && !url.username && !url.password && !url.search && !url.hash,
      'Use HTTPS without embedded credentials',
    );
  }
}
function safe(path) {
  check(
    path.length <= 2048 &&
      !/[\x00-\x1f\x7f%\\]/.test(path) &&
      path.split('/').every((p) => p && !['.', '..', '.git', '.lfsconfig'].includes(p.toLowerCase())),
    'Invalid model path',
  );
}
async function repository(dir, s, config, signal) {
  const env = {
    HOME: dir,
    PATH: process.env.PATH,
    TMPDIR: dir,
    LANG: 'C',
    GIT_TERMINAL_PROMPT: '0',
    GIT_CONFIG_NOSYSTEM: '1',
    GIT_CONFIG_GLOBAL: '/dev/null',
    GIT_ALLOW_PROTOCOL: isAbsolute(s.git) ? 'file' : 'https',
    GIT_LFS_SKIP_SMUDGE: '1',
    GIT_AUTHOR_NAME: 'Arsenal',
    GIT_AUTHOR_EMAIL: 'arsenal@localhost',
    GIT_COMMITTER_NAME: 'Arsenal',
    GIT_COMMITTER_EMAIL: 'arsenal@localhost',
  };
  if (!isAbsolute(s.git) && config['ARSENAL_MODEL_GIT_TOKEN_' + s.name]) {
    env.GIT_ASKPASS = join(dir, 'askpass');
    env.MODEL_TOKEN = config['ARSENAL_MODEL_GIT_TOKEN_' + s.name];
    env.MODEL_USER = config['ARSENAL_MODEL_GIT_USER_' + s.name] || 'oauth2';
    await writeFile(
      env.GIT_ASKPASS,
      '#!/bin/sh\ncase "$1" in *Username*) echo "$MODEL_USER";; *) echo "$MODEL_TOKEN";; esac\n',
      { mode: 0o700 },
    );
  }
  async function git(args, input) {
    const proc = spawn('git', ['-c', 'core.hooksPath=/dev/null', '-c', 'http.followRedirects=false', ...args], {
      env,
      cwd: dir,
      signal,
      stdio: ['pipe', 'pipe', 'ignore'],
    });
    const done = new Promise((resolve, reject) => {
      proc.on('error', reject);
      proc.on('close', (code) => (code === 0 ? resolve() : reject(Error('Git ' + args[0] + ' failed'))));
    });
    const parts = [];
    let n = 0;
    proc.stdout.on('data', (part) => {
      n += part.length;
      if (n > 16 * 1024 ** 2) proc.kill();
      else parts.push(part);
    });
    proc.stdin.on('error', () => {});
    proc.stdin.end(input);
    await done;
    check(n <= 16 * 1024 ** 2, 'Git response too large');
    return Buffer.concat(parts);
  }
  await git(['init', '-q', '--initial-branch=arsenal-staging']);
  await git(['remote', 'add', 'origin', s.git]);
  const ref = 'refs/heads/' + s.branch;
  const advertised = (await git(['ls-remote', '--heads', 'origin', ref])).toString().trim();
  let head;
  if (advertised) {
    head = advertised.split('\t')[0];
    check(commit.test(head), 'Expected SHA-1 Git remote');
  }
  async function fetchHead() {
    if (!head) return;
    await git(['fetch', '--no-tags', '--no-recurse-submodules', '--depth=1', 'origin', ref]);
    check((await git(['rev-parse', 'FETCH_HEAD'])).toString().trim() === head, 'Branch changed during fetch');
  }
  return { git, head, ref, dir, signal, fetchHead };
}
async function importGit(s, api, { git, head, dir, signal }, hub) {
  const listing = new TextDecoder('utf-8', { fatal: true })
    .decode(await git(['ls-tree', '-rlz', head]))
    .split('\0')
    .filter(Boolean);
  check(listing.length > 0 && listing.length <= 4096, 'Invalid Git model size');
  const lines = [{ key: 'header', value: { summary: 'Git import', arsenalGit: { name: s.name, commit: head } } }];
  const objects = new Map();
  let bytes = 0,
    total = 0;
  for (const row of listing) {
    const item = /^100644 blob ([0-9a-f]{40}) +([0-9]+)\t(.+)$/.exec(row);
    check(item && Number(item[2]) <= 1024 ** 2, 'Expected regular files up to 1 MiB or Git LFS pointers');
    const [, id, , path] = item;
    safe(path);
    const blob = await git(['cat-file', 'blob', id]);
    const match = pointer.exec(blob.toString('utf8'));
    if (!match) {
      check(
        !blob.toString('utf8', 0, 50).startsWith('version https://git-lfs.github.com/'),
        'Unsupported LFS pointer',
      );
      bytes += blob.length;
      lines.push({ key: 'file', value: { path, encoding: 'base64', content: blob.toString('base64') } });
      check(bytes <= 20 * 1024 ** 2, 'Inline tree too large');
      continue;
    }
    const oid = match[1],
      size = Number(match[2]);
    total += size;
    check(Number.isSafeInteger(size) && total <= limit, 'Oversized LFS tree');
    objects.set(oid, size);
    lines.push({ key: 'lfsFile', value: { path, algo: 'sha256', oid, size } });
  }
  check(bytes + total <= limit, 'Oversized model');
  if (objects.size) await git(['lfs', 'fetch', 'origin', head]);
  for (const [oid, size] of objects) {
    const batch = await api(hub + '/' + s.model + '.git/info/lfs/objects/batch', {
      operation: 'upload',
      objects: [{ oid, size }],
    });
    const url = new URL(batch.objects[0].actions.upload.href);
    check(url.origin === api.origin && url.pathname.startsWith(hub + '/arsenal-lfs/'), 'Unexpected LFS action');
    const res = await fetch(url, {
      method: 'PUT',
      body: createReadStream(lfsPath(dir, oid)),
      duplex: 'half',
      headers: { 'content-length': String(size) },
      redirect: 'error',
      signal,
    });
    check(res.ok, 'Git LFS content verification failed');
  }
  const result = await api(
    hub + '/api/models/' + s.model + '/commit/main',
    lines.map((l) => JSON.stringify(l)).join('\n'),
    { ndjson: true },
  );
  check(result.commitOid === head, 'Unexpected Git import revision');
  return result.snapshot;
}
async function exportGit(s, api, repo, hub, latest) {
  const { git, head, ref, dir, signal } = repo;
  const id = sha(s.repository + '/' + s.model + '/' + latest.sha);
  const route = '/api/v1/models/snapshots/' + id;
  const snapshot = await api(route);
  const { manifest } = snapshot;
  check(
    snapshot.state === 'released' && snapshot.sha256 === latest.arsenalManifest && manifest.commit === latest.sha,
    'Release changed',
  );
  const lfs = new Set(),
    rules = [];
  let attrs = '';
  async function index(path, data) {
    const oid = (await git(['hash-object', '-w', '--stdin'], data)).toString().trim();
    check(commit.test(oid), 'Invalid Git blob');
    await git(['update-index', '--add', '--cacheinfo', '100644', oid, path]);
  }
  for (const f of manifest.files) {
    safe(f.path);
    check(/^[0-9a-f]{64}$/.test(f.sha256), 'Invalid file digest');
    const path = f.path.split('/').map(encodeURIComponent).join('/');
    const res = await api(hub + '/' + s.model + '/resolve/' + manifest.commit + '/' + path, undefined, {
      stream: true,
    });
    check(
      res.headers.get('x-arsenal-manifest') === snapshot.sha256 &&
        Number(res.headers.get('content-length')) === f.size,
      'Unexpected model response',
    );
    if (f.lfs || f.size > 1024 ** 2) {
      check(/^[\w./-]+$/.test(f.path) && f.path !== '.gitattributes', 'Unsupported Git LFS path');
      const file = lfsPath(dir, f.sha256);
      await mkdir(join(file, '..'), { recursive: true });
      const h = createHash('sha256');
      let n = 0;
      await pipeline(
        res.body,
        async function* (source) {
          for await (const chunk of source) {
            h.update(chunk);
            n += chunk.length;
            yield chunk;
          }
        },
        createWriteStream(file),
        { signal },
      );
      check(h.digest('hex') === f.sha256 && n === f.size, 'Corrupt model object');
      lfs.add(f.sha256);
      await index(
        f.path,
        'version https://git-lfs.github.com/spec/v1\noid sha256:' + f.sha256 + '\nsize ' + f.size + '\n',
      );
      rules.push('/' + f.path + ' filter=lfs diff=lfs merge=lfs -text');
    } else {
      const bytes = Buffer.from(await res.arrayBuffer());
      check(sha(bytes) === f.sha256 && bytes.length === f.size, 'Corrupt model file');
      if (f.path === '.gitattributes') attrs = new TextDecoder('utf8', { fatal: true }).decode(bytes);
      else await index(f.path, bytes);
    }
  }
  const existing = new Set(attrs.split('\n'));
  const added = rules.filter((rule) => !existing.has(rule));
  if (added.length) attrs += (attrs && !attrs.endsWith('\n') ? '\n' : '') + added.join('\n') + '\n';
  if (attrs || manifest.files.some((f) => f.path === '.gitattributes')) await index('.gitattributes', attrs);
  const tree = (await git(['write-tree'])).toString().trim();
  const next = (
    await git(['commit-tree', tree, ...(head ? ['-p', head] : []), '-m', 'Arsenal release ' + snapshot.sha256])
  )
    .toString()
    .trim();
  const confirm = async () =>
    check((await api(hub + '/api/models/' + s.model)).arsenalManifest === snapshot.sha256, 'Release changed');
  await confirm();
  for (const oid of lfs) await git(['lfs', 'push', '--object-id', 'origin', oid]);
  await confirm();
  await git(['push', '--no-verify', 'origin', next + ':' + ref]);
  return next;
}

export async function replicate(s, api, cursor, env, signal) {
  const dir = await mkdtemp(join(tmpdir(), 'arsenal-git-'));
  try {
    const repo = await repository(dir, s, env, signal);
    const hub = '/huggingface/' + s.repository;
    const latest = await api(hub + '/api/models/' + s.model, undefined, { missing: true });
    const release = latest?.sha ?? null;
    const remote = repo.head ?? null;
    if (cursor.remote && !remote) diverged();
    if (cursor.pending) {
      const pending = await api('/api/v1/models/snapshots/' + cursor.pending);
      if (pending.state === 'review') return cursor;
      if (pending.state !== 'released' || release !== cursor.remote) diverged();
      cursor = { remote: cursor.remote, release };
    }
    if (remote && remote !== cursor.remote) {
      if (s.direction === 'push' || (s.direction === 'both' && cursor.remote && release !== cursor.release))
        diverged();
      await repo.fetchHead();
      const pending = await importGit(s, api, repo, hub);
      return { remote, release, pending };
    }
    if (s.direction !== 'pull' && latest && release !== cursor.release) {
      await repo.fetchHead();
      const updated = await exportGit(s, api, repo, hub, latest);
      return { remote: updated, release };
    }
    return cursor;
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}
