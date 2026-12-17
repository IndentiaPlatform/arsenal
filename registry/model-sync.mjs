// Operator-owned schedules. A single conditional update claims each due run.
// The worker uses the same authenticated API as a manual import.
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { check, IndentiaDB, sha } from './indentiadb.mjs';
import { read, replace } from './state.mjs';
import { replicate, validateGit } from './model-git.mjs';

const table = 'modelSchedules';
const lease = 7 * 3600 * 1000;
const slug = (s) => typeof s === 'string' && /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,254}$/.test(s);
export function schedules(value) {
  const rows = JSON.parse(value);
  const names = new Set();
  check(Array.isArray(rows) && rows.length > 0, 'Expected model schedules');
  for (const s of rows) {
    check(
      typeof s.name === 'string' && /^[A-Z][A-Z0-9_]{0,62}$/.test(s.name) && !names.has(s.name),
      'Invalid or duplicate schedule name',
    );
    names.add(s.name);
    check(
      slug(s.repository) && s.model.split('/').length === 2 && s.model.split('/').every(slug),
      'Invalid model target',
    );
    check(
      Number.isSafeInteger(s.intervalSeconds) && s.intervalSeconds >= 1 && s.intervalSeconds <= 31536000,
      'Invalid schedule interval',
    );
    const keys = ['name', 'repository', 'model', 'intervalSeconds'];
    if (s.git !== undefined) {
      keys.push('git', 'branch', 'direction');
      validateGit(s);
    } else {
      keys.push('source', 'revision');
      check(slug(s.source) && slug(s.revision), 'Expected source and revision');
    }
    check(
      Object.keys(s).every((k) => keys.includes(k)),
      'Unsupported model schedule option',
    );
  }
  return rows;
}
function client(origin, token, signal) {
  const base = new URL(origin);
  check(
    base.pathname === '/' &&
      !base.username &&
      !base.password &&
      !base.search &&
      !base.hash &&
      (base.protocol === 'https:' ||
        (base.protocol === 'http:' && ['127.0.0.1', '[::1]'].includes(base.hostname))),
    'Invalid Arsenal origin',
  );
  check(token && token.includes(':') && !token.startsWith('bws://'), 'Missing Arsenal service credential');
  const api = async (path, body, { missing = false, stream = false, ndjson = false } = {}) => {
    const url = new URL(path, base);
    check(url.origin === base.origin, 'Invalid API path');
    const response = await fetch(url, {
      headers: {
        authorization: 'Bearer ' + token,
        'content-type': ndjson ? 'application/x-ndjson' : 'application/json',
      },
      method: body ? 'POST' : 'GET',
      body: ndjson ? body : JSON.stringify(body),
      redirect: 'error',
      signal,
    });
    if (missing && response.status === 404) return null;
    check(response.ok, 'Arsenal HTTP ' + response.status);
    return stream ? response : response.json();
  };
  api.origin = base.origin;
  return api;
}
async function pull(api, s, signal) {
  const { source, repository, model, revision } = s;
  let job = await api('/api/v1/models/sync', { source, repository, model, revision });
  while (['running', 'publishing'].includes(job.state)) {
    await delay(500, undefined, { signal });
    job = await api('/api/v1/models/sync/' + job.id);
  }
  check(job.state === 'completed' && job.snapshot, 'Model import failed');
  return { job: job.id, snapshot: job.snapshot };
}
export async function tick(db, s, env = process.env, clock = Date.now) {
  const old = await read(db, table, s.name);
  const now = clock();
  const { intervalSeconds, ...target } = s;
  const binding = sha(JSON.stringify([env.ARSENAL_MODEL_API, Object.entries(target).sort()]));
  check(!old || old.data.binding === binding, 'Use a new name for a changed replication target');
  if (old && Math.max(old.data.leaseUntil, old.data.next) > now) return { name: s.name, state: 'skipped' };
  const claim = await replace(db, table, s.name, old, {
    binding,
    started: now,
    leaseUntil: now + lease,
    next: 0,
    state: 'running',
    cursor: old?.data.cursor ?? {},
  });
  if (!claim) return { name: s.name, state: 'skipped' };
  const result = { ...claim.data, leaseUntil: 0, state: 'completed' };
  try {
    const signal = AbortSignal.timeout(lease - 60000);
    const api = client(env.ARSENAL_MODEL_API, env.ARSENAL_MODEL_CREDENTIAL, signal);
    result.cursor = s.git ? await replicate(s, api, result.cursor, env, signal) : await pull(api, s, signal);
  } catch (e) {
    result.state = 'failed';
    // Never persist remote stderr, URLs, credentials or signed actions.
    result.reason = e.code === 'DIVERGED' ? 'diverged' : 'transfer';
  }
  result.finished = clock();
  result.next = result.finished + intervalSeconds * 1000;
  check(await replace(db, table, s.name, claim, result), 'Schedule lease lost');
  return { name: s.name, state: result.state, reason: result.reason, next: result.next, ...result.cursor };
}
async function main() {
  const db = new IndentiaDB();
  const configs = schedules(process.env.ARSENAL_MODEL_SCHEDULES);
  const mode = process.argv[2] ?? 'once';
  check(['once', 'watch'].includes(mode), 'Expected once or watch');
  let stop = false;
  for (const signal of ['SIGINT', 'SIGTERM'])
    process.once(signal, () => {
      stop = true;
    });
  do {
    for (const s of configs) {
      if (stop) break;
      try {
        const result = await tick(db, s);
        if (result.state !== 'skipped' || mode === 'once') console.log(JSON.stringify(result));
        if (mode === 'once' && result.state === 'failed') process.exitCode = 1;
      } catch {
        console.error(s.name + ' schedule unavailable');
        if (mode === 'once') process.exitCode = 1;
      }
    }
    if (mode === 'watch' && !stop) await delay(1000);
  } while (mode === 'watch' && !stop);
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  main().catch(() => {
    console.error('Check model schedule and IndentiaDB configuration');
    process.exitCode = 1;
  });
