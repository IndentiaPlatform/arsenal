import { execFile } from 'node:child_process';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { basename, isAbsolute, join } from 'node:path';
import { promisify } from 'node:util';
import { blob, lookup, validPath, verifiedCopy } from './catalog.mjs';
import { check, sha } from './indentiadb.mjs';
import { resolve, validRepository } from './objects.mjs';
import { read, replace } from './state.mjs';

const kinds = ['hosted_artifact', 'hosted_upload', 'hosted_image', 'proxy_file', 'rescan'];
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const run = promisify(execFile);

// Never deserialize a legacy command, worker lease or arbitrary prepared
// payload. The supported task is an offline scan of a pinned local object.
async function target(ctx, row) {
  if (
    !['hosted_upload', 'proxy_file'].includes(row.kind) ||
    row.prepared ||
    row.requeue ||
    row.ecosystem ||
    row.name ||
    row.version ||
    !row.repository
  )
    return null;
  const digest = row.digest?.replace(/^sha256:/, '');
  if (!/^[a-f0-9]{64}$/.test(digest ?? '')) return null;
  const hits = await lookup(ctx.db, ctx.catalog, row.repository, row.path || digest, !!row.path);
  const match = hits.find(
    (r) =>
      r.sha256 === digest &&
      (!row.artifactId || r.id === row.artifactId) &&
      (row.size == null || r.size === row.size),
  );
  if (!match) return null;
  return { kind: 'scan', repository: match.repository, path: match.path, sha256: digest };
}

export async function stageScans(ctx, file) {
  check(/^[0-9a-f]{64}$/.test(ctx.catalog ?? ''), 'Specify ARSENAL_CATALOG');
  const rows = (await readFile(file, 'utf8'))
    .trim()
    .split('\n')
    .map((line) => JSON.parse(line));
  const head = rows.shift(),
    tail = rows.pop();
  check(
    head?.type === 'header' &&
      tail?.type === 'complete' &&
      head.count === rows.length &&
      tail.count === rows.length,
    'Incomplete scan queue export',
  );
  const keys = new Set();
  for (const row of rows) {
    check(
      uuid.test(row.id) &&
        !keys.has(row.id) &&
        kinds.includes(row.kind) &&
        ['failed', 'pending'].includes(row.state) &&
        (!row.repository || validRepository(row.repository)) &&
        (!row.path || validPath(row.path)) &&
        [row.createdAt, row.nextAttemptAt, row.priority, row.attempts, row.maxAttempts].every(
          Number.isSafeInteger,
        ) &&
        row.attempts >= 0 &&
        row.maxAttempts > 0,
      'Invalid, duplicate or running source scan',
    );
    keys.add(row.id);
  }
  const summary = { pending: 0, review: 0, failed: 0, alreadyPresent: 0 };
  for (const row of rows) {
    const fingerprint = sha(JSON.stringify([ctx.catalog, row]));
    const previous = await read(ctx.db, 'jobs', row.id);
    if (previous) {
      check(previous.data.fingerprint === fingerprint, 'Conflicting scan identity');
      summary.alreadyPresent++;
      continue;
    }
    const task = await target(ctx, row);
    const state = row.state === 'failed' ? 'failed' : task ? 'pending' : 'review';
    const { attempts, maxAttempts, createdAt, nextAttemptAt, priority } = row;
    const saved = await replace(ctx.db, 'jobs', row.id, null, {
      state,
      attempts,
      maxAttempts,
      createdAt,
      nextAttemptAt,
      priority,
      task,
      source: row,
      fingerprint,
      catalog: ctx.catalog,
    });
    check(saved, 'Concurrent scan import');
    summary[state]++;
  }
  return summary;
}

export async function scan(ctx, job) {
  const { repository, path, sha256 } = job.data.task;
  check(
    job.data.catalog === ctx.catalog &&
      job.data.fingerprint &&
      validRepository(repository) &&
      validPath(path),
    'Scan outside imported catalog',
  );
  const { row } = await resolve(ctx, repository, path);
  check(row && row.quarantine !== 'deleted' && row.sha256 === sha256, 'Scan target changed');
  const tool = process.env.ARSENAL_TRIVY_BIN;
  const cache = process.env.ARSENAL_TRIVY_CACHE;
  check(isAbsolute(tool ?? '') && isAbsolute(cache ?? ''), 'Scanner configuration missing');
  const cwd = await mkdtemp(join(ctx.storage, '.scan-'));
  try {
    const input = join(cwd, basename(path));
    await verifiedCopy(blob(ctx.storage, ctx.db.tenant, sha256), input, sha256, row.size, false);
    const { stdout } = await run(
      tool,
      [
        'fs',
        '--format',
        'json',
        '--scanners',
        'vuln',
        '--list-all-pkgs',
        '--cache-dir',
        cache,
        '--offline-scan',
        '--skip-db-update',
        '--skip-java-db-update',
        '--skip-version-check',
        '--disable-telemetry',
        '--skip-check-update',
        '--skip-vex-repo-update',
        '--no-progress',
        '--config',
        '/dev/null',
        input,
      ],
      { cwd, env: { HOME: cwd, TMPDIR: cwd }, timeout: 90000, maxBuffer: 16 * 1024 * 1024 },
    );
    const result = JSON.parse(stdout);
    const reports = result.Results ?? [];
    const packages = reports.reduce((n, r) => n + (r.Packages?.length ?? 0), 0);
    const findings = reports.flatMap((r) =>
      (r.Vulnerabilities ?? []).map((v) => ({
        id: v.VulnerabilityID,
        package: v.PkgName,
        version: v.InstalledVersion,
        severity: v.Severity,
      })),
    );
    const latest = (await resolve(ctx, repository, path)).row;
    check(latest?.sha256 === sha256 && latest.quarantine !== 'deleted', 'Scan target changed');
    // No packages means no evidence. Never convert that outcome to a clean
    // policy decision. A scan result itself cannot modify quarantine state.
    return { scanner: 'trivy', sha256, packages, findings, requiresReview: packages === 0 };
  } finally {
    await rm(cwd, { recursive: true, force: true });
  }
}

// These are historical references only. The worker must never claim a
// destructive or external task just because its source state was pending.
const historyQueues = new Set([
  'sync_tasks',
  'backup_jobs',
  'restore_jobs',
  'migration_jobs',
  'bundle_jobs',
  'repository_delete_jobs',
  'mcp_resolve_jobs',
  'mcp_introspection_jobs',
  'proxy_cache_seed_jobs',
  'mcp_remote_seed_jobs',
  'nexus_tasks',
  'compat_migration_jobs',
  'distribution_jobs',
]);

export async function stageHistory(db, file) {
  const rows = (await readFile(file, 'utf8'))
    .trim()
    .split('\n')
    .map((line) => JSON.parse(line));
  const head = rows.shift(),
    tail = rows.pop();
  check(
    head?.type === 'header' &&
      tail?.type === 'complete' &&
      head.count === rows.length &&
      tail.count === rows.length,
    'Incomplete job history',
  );
  const keys = new Set();
  const records = rows.map(({ queue, id, state, createdAt }) => {
    check(
      historyQueues.has(queue) &&
        typeof id === 'string' &&
        /^[a-zA-Z0-9._-]{1,256}$/.test(id) &&
        typeof state === 'string' &&
        /^[A-Za-z0-9_-]{1,64}$/.test(state) &&
        Number.isSafeInteger(createdAt),
      'Invalid historical job',
    );
    const hash = sha(JSON.stringify([queue, id]));
    const key = uuid.test(id)
      ? id
      : [
          hash.slice(0, 8),
          hash.slice(8, 12),
          '8' + hash.slice(13, 16),
          'a' + hash.slice(17, 20),
          hash.slice(20, 32),
        ].join('-');
    check(!keys.has(key), 'Duplicate job identity');
    keys.add(key);
    const source = { queue, id, state, createdAt };
    const archived = [
      'completed',
      'failed',
      'cancelled',
      'canceled',
      'success',
      'succeeded',
      'dryrun_completed',
    ].includes(state.toLowerCase());
    return {
      key,
      data: {
        source,
        createdAt,
        state: archived ? 'archived' : 'review',
        fingerprint: sha(JSON.stringify(source)),
      },
    };
  });
  const result = { archived: 0, review: 0, alreadyPresent: 0, remapped: [] };
  for (const { key, data } of records) {
    const previous = await read(db, 'jobs', key);
    if (previous) {
      check(previous.data.fingerprint === data.fingerprint, 'Conflicting historical job');
      result.alreadyPresent++;
    } else {
      check(await replace(db, 'jobs', key, null, data), 'Concurrent history import');
      result[data.state]++;
    }
    if (key !== data.source.id)
      result.remapped.push({ queue: data.source.queue, sourceId: data.source.id, id: key });
  }
  return result;
}
