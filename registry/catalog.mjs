import { createHash, randomUUID } from 'node:crypto';
import { createReadStream, createWriteStream } from 'node:fs';
import { link, mkdir, realpath, unlink } from 'node:fs/promises';
import { join, sep } from 'node:path';
import { createInterface } from 'node:readline';
import { pipeline } from 'node:stream/promises';
import { check, literal, sha } from './indentiadb.mjs';

export function validPath(value) {
  return (
    typeof value === 'string' &&
    value.length <= 2048 &&
    value.isWellFormed() &&
    !/[\\\u0000-\u001f\u007f]/.test(value) &&
    value.split('/').every((s) => s && s !== '.' && s !== '..')
  );
}
function validate(row) {
  check(
    validPath(row.repository) && !row.repository.includes('/') && validPath(row.path),
    'Invalid artifact coordinates',
  );
  check(
    /^[0-9a-f]{64}$/.test(row.sha256) && Number.isSafeInteger(row.size) && row.size >= 0,
    'Invalid checksum or size',
  );
  check(['private', 'internal', 'public'].includes(row.visibility), 'Invalid repository visibility');
  check(
    ['clean', 'released', 'unscanned', 'flagged', 'rejected', 'quarantined', 'unknown'].includes(
      row.quarantine,
    ),
    'Invalid quarantine state',
  );
}

async function sourcePath(root, item) {
  check(item.backend === 'filesystem', 'Supply a filesystem export for this migration');
  check(validPath(item.key), 'Unsafe storage key');
  const shared = /^(proxy-cache|proxy-cache-staging)\//.test(item.key);
  const base = shared ? root : join(root, item.repository);
  const file = await realpath(join(base, item.key.includes('/') ? '' : item.key.slice(0, 2), item.key));
  check(file.startsWith(base + sep), 'Object outside repository');
  return file;
}

export async function verifiedCopy(source, dest, expected, size, reuse) {
  // Stage under a unique name, then link into place without replacing any
  // existing destination. No database entry is made for unverified bytes.
  const temp = dest + '.partial-' + randomUUID();
  const hash = createHash('sha256');
  let bytes = 0;
  try {
    await pipeline(
      typeof source === 'string' ? createReadStream(source) : source,
      async function* (stream) {
        for await (const chunk of stream) {
          bytes += chunk.length;
          check(bytes <= size, 'Object exceeds declared size');
          hash.update(chunk);
          yield chunk;
        }
      },
      createWriteStream(temp, { flags: 'wx', mode: 0o600 }),
    );
    check(bytes === size && hash.digest('hex') === expected, 'Artifact checksum or size mismatch');
    try {
      await link(temp, dest);
    } catch (error) {
      if (!reuse || error.code !== 'EEXIST') throw error;
      const existing = createHash('sha256');
      for await (const chunk of createReadStream(dest)) existing.update(chunk);
      check(existing.digest('hex') === expected, 'Corrupt destination object');
    }
  } finally {
    await unlink(temp).catch((error) => {
      if (error.code !== 'ENOENT') throw error;
    });
  }
}

export function blob(root, tenant, hash) {
  check(root && /^[a-f0-9]{64}$/.test(hash), 'Invalid blob storage configuration');
  return join(root, tenant, hash.slice(0, 2), hash);
}

// Catalog revisions are immutable. Index entries for a failed import cannot
// be queried until a matching completion marker has been read back.
export async function migrate(db, manifest, source, storage) {
  check(storage && source, 'Specify ARSENAL_BLOB_ROOT and source storage root');
  const root = await realpath(source);
  const records = [];
  const paths = new Set();
  let expected;
  let closed = false;
  const stream = createReadStream(manifest, { encoding: 'utf8' });
  for await (const line of createInterface({ input: stream, crlfDelay: Infinity })) {
    const row = JSON.parse(line);
    check(!closed, 'Unexpected records after footer');
    if (expected === undefined) {
      check(
        row.type === 'header' && Number.isSafeInteger(row.count) && row.count >= 0,
        'Expected export header',
      );
      expected = row.count;
    } else if (row.type === 'complete') {
      check(row.count === expected && expected === records.length, 'Incomplete catalog export');
      closed = true;
    } else {
      validate(row);
      const key = row.repository + '/' + row.path;
      check(!paths.has(key), 'Duplicate artifact coordinates');
      paths.add(key);
      const dest = blob(storage, db.tenant, row.sha256);
      await mkdir(join(dest, '..'), { recursive: true, mode: 0o700 });
      await verifiedCopy(await sourcePath(root, row), dest, row.sha256, row.size, true);
      records.push(row);
    }
  }
  check(closed, 'Missing export footer');
  const revision = sha(JSON.stringify(records));
  const graph = '<' + db.ns + 'catalog/' + revision + '>';
  for (let i = 0; i < records.length; i += 100) {
    const batch = records.slice(i, i + 100);
    const triples = batch.map((row) => {
      const node = '<' + db.ns + 'artifact/' + sha(row.repository + '/' + row.path) + '>';
      return (
        node +
        ' a:repository ' +
        literal(row.repository) +
        ' ; a:path ' +
        literal(row.path) +
        ' ; a:sha256 ' +
        literal(row.sha256) +
        ' ; a:record ' +
        literal(JSON.stringify(row)) +
        ' .'
      );
    });
    await db.update('INSERT DATA { GRAPH ' + graph + ' { ' + triples.join('\n') + ' } }');
    const ids = batch
      .map((row) => '<' + db.ns + 'artifact/' + sha(row.repository + '/' + row.path) + '>')
      .join(' ');
    const actual = await db.select(
      'SELECT ?record WHERE { VALUES ?node { ' + ids + ' } GRAPH ' + graph + ' { ?node a:record ?record } }',
    );
    check(
      JSON.stringify(actual.map((r) => r.record).sort()) ===
        JSON.stringify(batch.map((r) => JSON.stringify(r)).sort()),
      'Catalog readback mismatch',
    );
  }
  await db.update(
    'INSERT DATA { GRAPH <' + db.ns + 'catalogs> { ' + graph + ' a:count "' + expected + '" . } }',
  );
  return { revision, artifacts: expected };
}

export async function lookup(db, revision, repository, term, exact = false) {
  check(
    /^[a-f0-9]{64}$/.test(revision) && validPath(repository) && !repository.includes('/'),
    'Invalid catalog or repository',
  );
  check(
    typeof term === 'string' && term.length > 0 && term.length <= 2048 && !/[\u0000-\u001f]/.test(term),
    'Invalid search term',
  );
  const graph = '<' + db.ns + 'catalog/' + revision + '>';
  const marker = await db.select(
    'SELECT ?n WHERE { GRAPH <' + db.ns + 'catalogs> { ' + graph + ' a:count ?n } }',
  );
  check(marker.length === 1, 'Catalog unavailable');
  const filter = exact
    ? '?path = ' + literal(term)
    : 'CONTAINS(LCASE(?path), LCASE(' + literal(term) + ')) || ?sha = ' + literal(term);
  const rows = await db.select(
    'SELECT ?record WHERE { GRAPH ' +
      graph +
      ' { ?node a:repository ' +
      literal(repository) +
      ' ; a:path ?path ; a:sha256 ?sha ; a:record ?record . FILTER (' +
      filter +
      ') } } ORDER BY ?path LIMIT 101',
  );
  check(rows.length <= 100, 'More than 100 matches, narrow your query');
  return rows.map(({ record }) => {
    const row = JSON.parse(record);
    validate(row);
    check(row.repository === repository && (!exact || row.path === term), 'Artifact identity mismatch');
    return row;
  });
}

export async function retrieve(db, revision, repository, path, destination, storage) {
  const rows = await lookup(db, revision, repository, path, true);
  check(rows.length === 1, 'Expected exactly one artifact');
  const row = rows[0];
  check(['released', 'clean'].includes(row.quarantine), 'Artifact not released');
  await verifiedCopy(blob(storage, db.tenant, row.sha256), destination, row.sha256, row.size, false);
  return { destination, sha256: row.sha256, size: row.size };
}
