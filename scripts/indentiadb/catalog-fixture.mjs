// Seed the private, disposable full-API test using the normal ingestion path.
// The service owns the identifiers, checksums, storage keys and access rules.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

const repositories = [
  ['maven-releases', 'Maven Releases', 'maven', 'private'],
  ['npm-registry', 'NPM Registry', 'npm', 'public'],
  ['docker-images', 'Docker Images', 'docker', 'private'],
  ['pypi-packages', 'PyPI Packages', 'pypi', 'public'],
  ['generic-files', 'Generic Files', 'generic', 'private'],
];
const examples = [
  ['maven-releases', 'com/example/app/1.0.0/app-1.0.0.jar'],
  ['maven-releases', 'com/example/app/1.0.0/app-1.0.0.pom'],
  ['maven-releases', 'com/example/lib/2.1.0/lib-2.1.0.jar'],
  ['npm-registry', '@myorg/utils/1.2.3/utils-1.2.3.tgz'],
  ['npm-registry', 'lodash/4.17.21/lodash-4.17.21.tgz'],
  ['generic-files', 'docs/readme.pdf'],
];

async function sampleBytes(key, path, work) {
  if (key !== 'npm-registry') return Buffer.from('Arsenal catalog fixture ' + path);
  // npm checks the archive's package identity against its upload path.
  const parts = path.split('/');
  const name = parts.slice(0, -2).join('/');
  const version = parts.at(-2);
  const dir = join(work, 'package');
  await mkdir(dir, { recursive: true });
  await writeFile(join(dir, 'package.json'), JSON.stringify({ name, version }));
  return execFileSync('tar', ['-czf', '-', '-C', work, 'package']);
}

// Exercise the real asynchronous worker with a private test repository.
// Check the recorded outcome again from a fresh process after restart.
async function exerciseDeletion(request) {
  const key = 'catalog-disposable';
  const repo = '/api/v1/repositories/' + key;
  await request('/api/v1/repositories', 'POST',
    { key, name: key, format: 'generic', visibility: 'private', repo_type: 'local' }, [200, 201]);
  const bytes = Buffer.from('disposable worker test');
  await request(repo + '/artifacts/job.bin', 'PUT', bytes, [200, 201]);
  const accepted = await request(repo, 'DELETE', undefined, [202]);
  const job = await accepted.json();
  assert.equal(job.job_type, 'repository_delete');
  assert.equal(job.repository_key, key);
  assert.equal(job.status_url, '/api/v1/repository-deletions/' + job.id);
  assert.equal(accepted.headers.get('location'), job.status_url);
  const read = async () => (await request(job.status_url)).json();
  let result = await read();
  for (let i = 0; i < 100 && ['pending', 'running'].includes(result.status); i++) {
    await delay(250);
    result = await read();
  }
  assert.equal(result.status, 'completed');
  assert.equal(result.completed_items, 1);
  assert.equal(result.failed_items, 0);
  assert.equal(result.transferred_bytes, bytes.length);
  assert(result.finished_at);
  return async () => {
    const restored = await read();
    assert.equal(restored.id, job.id);
    assert.equal(restored.finished_at, result.finished_at);
    assert.equal(restored.status, 'completed');
    await request(repo, 'GET', undefined, [404]);
    console.log('Verified background deletion, progress and persisted completion after restart');
  };
}

export async function seedCatalog(request, work) {
  for (const [key, name, format, visibility] of repositories) {
    await request('/api/v1/repositories', 'POST',
      { key, name, format, visibility, repo_type: 'local' }, [200, 201]);
  }
  const saved = [];
  for (const [key, path] of examples) {
    const bytes = await sampleBytes(key, path, work);
    const repo = '/api/v1/repositories/' + key;
    await request(repo + '/artifacts/' + path, 'PUT', bytes, [200, 201]);
    const sha = createHash('sha256').update(bytes).digest('hex');
    const lookup = '/api/v1/search/checksum?checksum=' + sha;
    const { artifacts } = await (await request(lookup)).json();
    assert.deepEqual(artifacts.map(hit => hit.path), [path]);
    saved.push({ repo, path, bytes, lookup, id: artifacts[0].id });
  }
  const verifyJob = await exerciseDeletion(request);
  return async () => {
    await verifyJob();
    for (const { repo, path, bytes, lookup, id } of saved) {
      const { artifacts } = await (await request(lookup)).json();
      assert.deepEqual(artifacts.map(hit => hit.id), [id]);
      const response = await request(repo + '/download/' + path);
      assert.deepEqual(Buffer.from(await response.arrayBuffer()), bytes);
    }
    console.log('Verified six catalog fixture files across a cold restart');
  };
}
