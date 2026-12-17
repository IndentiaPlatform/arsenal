import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { dirname } from 'node:path';
import { blob, lookup, verifiedCopy, validPath } from './catalog.mjs';
import { read, replace } from './state.mjs';
import { check } from './indentiadb.mjs';

export function validRepository(repository) {
  return typeof repository === 'string' && /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,254}$/.test(repository);
}

function coordinates(repository, path) {
  check(validRepository(repository) && validPath(path), 'Invalid coordinates');
  return repository + '/' + path;
}

export function visible(row) {
  return (
    row &&
    (['clean', 'released'].includes(row.quarantine) ||
      (row.quarantine === 'not_quarantined' &&
        row.sourceUnheld === true &&
        row.verifiedDownload === row.sha256))
  );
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

export async function upload(context, repository, path, body, sha256, size, authorize) {
  const { db, storage } = context;
  const { current, row } = await resolve(context, repository, path);
  if (row && row.quarantine !== 'deleted') return null;
  const file = blob(storage, db.tenant, sha256);
  await mkdir(dirname(file), { recursive: true, mode: 0o700 });
  await verifiedCopy(body, file, sha256, size, true);
  // A grant can be revoked while the upload is streaming.
  if (!(await authorize())) return null;
  const data = {
    id: randomUUID(),
    createdAt: new Date().toISOString(),
    repository,
    path,
    size,
    sha256,
    quarantine: 'unscanned',
  };
  return (await replace(db, 'objects', coordinates(repository, path), current, data))?.data;
}

export async function decide(context, repository, path, sha256, quarantine) {
  check(['released', 'rejected', 'deleted'].includes(quarantine), 'Invalid decision');
  const { current, row } = await resolve(context, repository, path);
  if (!row || row.quarantine === 'deleted' || row.sha256 !== sha256) return null;
  const data = { ...row, quarantine };
  return (await replace(context.db, 'objects', coordinates(repository, path), current, data))
    ? metadata(data)
    : null;
}

export async function retrieve(db, catalog, repository, path, destination, storage) {
  const context = { db, catalog };
  const { row } = await resolve(context, repository, path);
  check(visible(row), 'Artifact not released');
  await verifiedCopy(blob(storage, db.tenant, row.sha256), destination, row.sha256, row.size, false);
  return { destination, sha256: row.sha256, size: row.size };
}
