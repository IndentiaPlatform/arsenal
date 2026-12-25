import { createHash, randomUUID } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { check } from './indentiadb.mjs';
import { scan } from './scans.mjs';
import { graph, read, replace } from './state.mjs';
import { resolve, validRepository } from './objects.mjs';
import { blob, validPath } from './catalog.mjs';
import { publish, report, reports } from './graph.mjs';

export function validReport(kind, revision, issue) {
  return (
    reports.includes(kind) &&
    typeof revision === 'string' &&
    /^[a-f0-9]{64}$/.test(revision) &&
    (issue === undefined ||
      (['applications', 'suppliers', 'rebuilds'].includes(kind) &&
        typeof issue === 'string' &&
        issue.trim() === issue &&
        issue.length > 0 &&
        issue.length <= 256 &&
        !/[\u0000-\u001f\u007f]/.test(issue) &&
        issue.isWellFormed()))
  );
}

export function validTask(task) {
  if (!task || typeof task !== 'object' || Array.isArray(task)) return false;
  const fields = (...allowed) => Object.keys(task).every((k) => allowed.includes(k));
  if (task.kind === 'integrity' || task.kind === 'publish') {
    return (
      fields('kind', 'repository', 'path', 'sha256') &&
      validRepository(task.repository) &&
      validPath(task.path) &&
      typeof task.sha256 === 'string' &&
      /^[a-f0-9]{64}$/.test(task.sha256)
    );
  }
  return fields('kind', 'revision', 'issue') && validReport(task.kind, task.revision, task.issue);
}

export async function enqueue(db, task) {
  check(validTask(task), 'Invalid task');
  const key = randomUUID();
  const job = await replace(db, 'jobs', key, null, {
    state: 'pending',
    attempts: 0,
    createdAt: Date.now(),
    task,
  });
  check(job, 'Job creation conflict');
  return key;
}

export async function claim(db, now = Date.now(), leaseMs = 120000) {
  const mode = await read(db, 'registrySettings', 'registry-mode');
  if (mode && mode.data?.read_only !== false) return null;
  const queued = await db.select(
    `SELECT ?v WHERE { GRAPH ${graph(db, 'jobs')} { ?job a:queued "yes" ; a:value ?v } }`,
  );
  const candidates = queued
    .map((r) => JSON.parse(r.v))
    .filter(
      ({ data }) =>
        (data.state === 'pending' && (data.nextAttemptAt ?? 0) <= now) ||
        (data.state === 'running' && data.until <= now),
    )
    .sort((a, b) => (b.data.priority ?? 0) - (a.data.priority ?? 0) || a.data.createdAt - b.data.createdAt);
  for (const prev of candidates) {
    const next = { ...prev.data, attempts: prev.data.attempts + 1, state: 'running', until: now + leaseMs };
    if (next.attempts > (next.maxAttempts ?? 3)) {
      await replace(db, 'jobs', prev.key, prev, { ...prev.data, state: 'failed' });
      continue;
    }
    const job = await replace(db, 'jobs', prev.key, prev, next);
    if (job) return job;
  }
  return null;
}

export async function finish(db, job, success, now = Date.now()) {
  if (job.data.state !== 'running' || now >= job.data.until) return false;
  const { until, ...data } = job.data;
  data.state = success
    ? success.requiresReview
      ? 'review'
      : 'completed'
    : data.attempts >= (data.maxAttempts ?? 3)
      ? 'failed'
      : 'pending';
  if (!success && data.source) data.nextAttemptAt = now + 60000;
  data.updatedAt = now;
  if (success) data.result = success;
  return Boolean(await replace(db, 'jobs', job.key, job, data));
}

// Jobs may reference an exact registry object, never a caller-provided
// filesystem location or network URL. Only a released inventory can publish.
async function processObject(ctx, task) {
  const { repository, path, sha256, kind } = task;
  const { row } = await resolve(ctx, repository, path);
  check(row && row.quarantine !== 'deleted' && row.sha256 === sha256, 'Object changed');
  const inventory = kind === 'publish';
  if (inventory)
    check(
      ['released', 'clean'].includes(row.quarantine) && row.size <= 16 * 1024 ** 2,
      'Inventory unavailable',
    );
  const bytes = [],
    hash = createHash('sha256');
  let size = 0;
  for await (const chunk of createReadStream(blob(ctx.storage, ctx.db.tenant, sha256))) {
    size += chunk.length;
    check(size <= row.size, 'Oversized object');
    hash.update(chunk);
    if (inventory) bytes.push(chunk);
  }
  const verified = hash.digest('hex') === sha256 && row.size === size;
  if (!inventory) return { repository, path, sha256, size, verified };
  const latest = await resolve(ctx, repository, path);
  check(
    verified && ['released', 'clean'].includes(latest.row?.quarantine) && latest.row.sha256 === sha256,
    'Inventory changed',
  );
  return publish(ctx.db, JSON.parse(Buffer.concat(bytes).toString('utf8')));
}

// Read-only checks and content-addressed publication can be retried after
// losing a worker. Only the current lease may commit the result.
export async function work(db, { storage, catalog } = {}) {
  const job = await claim(db);
  if (!job) return null;
  let result;
  try {
    const task = job.data.task;
    if (task?.kind === 'scan' && job.data.source) result = await scan({ db, storage, catalog }, job);
    else {
      check(validTask(task), 'Unknown job');
      result = reports.includes(task.kind)
        ? await report(db, task.revision, task.kind, task.issue)
        : await processObject({ db, storage, catalog }, task);
    }
    check(Buffer.byteLength(JSON.stringify(result)) <= 256 * 1024, 'Result too large for queue');
  } catch {
    return { key: job.key, completed: false, recorded: await finish(db, job, null) };
  }
  const saved = await finish(db, job, result);
  if (result.requiresReview) return { key: job.key, completed: false, review: saved };
  return { key: job.key, completed: saved };
}
