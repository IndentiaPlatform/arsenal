import { mkdir } from 'node:fs/promises';
import { dirname } from 'node:path';
import { blob, lookup, verifiedCopy, validPath } from './catalog.mjs';
import { read, replace } from './state.mjs';
import { literal, check } from './indentiadb.mjs';

export function validRepository(repository) {
  return typeof repository === 'string' && /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,254}$/.test(repository);
}

function coordinates(repository, path) {
  check(validRepository(repository) && validPath(path), 'Invalid coordinates');
  return repository + '/' + path;
}

export function visible(row) {
  return row && ['clean', 'released'].includes(row.quarantine);
}

// The immutable import is the baseline. A live decision or tombstone always
// takes precedence, including when a catalog is subsequently reimported.
export async function resolve({ db, catalog }, repository, path) {
  const key = coordinates(repository, path);
  const current = await read(db, 'objects', key);
  if (current) return { current, row: current.data };
  const rows = catalog ? await lookup(db, catalog, repository, path, true) : [];
  return { current: null, row: rows[0] };
}

export function metadata({ repository, path, size, sha256, quarantine }) {
  return { repository, path, size, sha256, quarantine };
}

export async function search({ db, catalog }, repository, term) {
  check(validRepository(repository) && validPath(term), 'Invalid query');

  // Exclude overridden baseline paths even when a replacement no longer
  // matches the original hash. Fetch matches and overrides in one query.
  const baseline = catalog ? await lookup(db, catalog, repository, term) : [];
  const matches = new Map(baseline.map((row) => [row.path, row]));
  const overrides = baseline.length
    ? ' || ?path IN (' + baseline.map((row) => literal(row.path)).join(',') + ')'
    : '';
  const live = await db.select(
    'SELECT ?v WHERE { GRAPH <' +
      db.ns +
      'objects> { ?s a:repository ' +
      literal(repository) +
      ' ; a:path ?path ; a:sha256 ?sha ; a:value ?v . FILTER (CONTAINS(LCASE(?path), LCASE(' +
      literal(term) +
      ')) || ?sha = ' +
      literal(term) +
      overrides +
      ') } } LIMIT 201',
  );
  check(live.length <= 200, 'Narrow the search');
  for (const item of live) {
    const { key, data } = JSON.parse(item.v);
    check(
      data.repository === repository && key === coordinates(repository, data.path),
      'Artifact identity mismatch',
    );
    matches.delete(data.path);
    if (data.path.toLowerCase().includes(term.toLowerCase()) || data.sha256 === term)
      matches.set(data.path, data);
  }
  const results = [...matches.values()].filter(visible).map(metadata);
  check(results.length <= 100, 'Narrow the search');
  return results.sort((a, b) => a.path.localeCompare(b.path));
}

export async function upload(context, repository, path, body, sha256, size, authorize) {
  const { db, storage } = context;
  const { current, row } = await resolve(context, repository, path);
  if (row && row.quarantine !== 'deleted') return null;
  const file = blob(storage, db.tenant, sha256);
  await mkdir(dirname(file), { recursive: true, mode: 0o700 });
  await verifiedCopy(body, file, sha256, size, true);
  // A grant can be revoked while the upload is streaming.
  if (!(await authorize())) return null;
  const data = { repository, path, size, sha256, quarantine: 'unscanned' };
  return (await replace(db, 'objects', coordinates(repository, path), current, data))?.data;
}

export async function decide(context, repository, path, sha256, quarantine) {
  check(['released', 'rejected', 'deleted'].includes(quarantine), 'Invalid decision');
  const { current, row } = await resolve(context, repository, path);
  if (!row || row.quarantine === 'deleted' || row.sha256 !== sha256) return null;
  const data = { ...metadata(row), quarantine };
  return (await replace(context.db, 'objects', coordinates(repository, path), current, data))?.data;
}
