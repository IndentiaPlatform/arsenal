import { check, literal, sha } from './indentiadb.mjs';
import { permits } from './state.mjs';
import { metadata, validRepository, visible } from './objects.mjs';
import { validPath } from './catalog.mjs';

// Match file names, not directory components. Use a single backtrack point
// for the last '*' so user-supplied glob syntax never becomes a JS regexp.
export function matchName(pattern, name) {
  const p = Array.from(pattern.toLowerCase()),
    s = Array.from(name.toLowerCase());
  let token = 0,
    pos = 0,
    star = -1,
    restart = 0;
  while (pos < s.length) {
    if (p[token] === '*') {
      star = token++;
      restart = pos;
    } else if (p[token] === '?' || p[token] === s[pos]) {
      token++;
      pos++;
    } else if (star >= 0) {
      token = star + 1;
      pos = ++restart;
    } else return false;
  }
  while (p[token] === '*') token++;
  return token === p.length;
}

// One insertion, deletion or substitution for complete words of 4+ characters.
// Never approximate a digest or a path.
function near(a, b) {
  if (Math.abs(a.length - b.length) > 1) return false;
  if (a.length > b.length) return near(b, a);
  let i = 0;
  while (i < a.length && a[i] === b[i]) i++;
  return a.slice(i + Number(a.length === b.length)) === b.slice(i + 1);
}

function plan(term, web) {
  const lower = term.toLowerCase();
  const fuzzy = !web && /^[a-z0-9]{4,32}$/.test(lower);
  const mid = Math.floor(lower.length / 2);
  // One of the two halves must be present in a one-edit match. Restrict
  // candidates in IndentiaDB before applying the exact match in the API.
  const parts = web
    ? [lower.split(/[*?]/).sort((a, b) => b.length - a.length)[0]]
    : fuzzy
      ? [lower.slice(0, mid), lower.slice(mid)]
      : [lower];
  const filter = parts.map((p) => 'CONTAINS(LCASE(?path), ' + literal(p) + ')');
  if (!web) filter.push('?sha = ' + literal(lower));
  const score = (row) => {
    const path = row.path.toLowerCase();
    const name = path.split('/').pop();
    if (web) return matchName(lower, name) ? 0 : -1;
    if (name === lower || row.sha256 === lower) return 0;
    if (path.includes(lower)) return 1;
    return fuzzy && name.split(/[^a-z0-9]+/).some((word) => near(lower, word)) ? 2 : -1;
  };
  return { filter: filter.join(' || '), score };
}

async function candidates({ db, catalog }, repos, filter) {
  if (repos?.length === 0) return [];
  const scope = repos ? '?repo IN (' + repos.map(literal).join(',') + ') && ' : '';
  const objects = '<' + db.ns + 'objects>';
  const fields = '?s a:repository ?repo ; a:path ?path ; a:sha256 ?sha ; ';
  const where = 'FILTER (' + scope + '(' + filter + '))';
  const live = '{ GRAPH ' + objects + ' { ' + fields + 'a:value ?v . ' + where + ' } }';
  let source = live;
  if (catalog) {
    check(/^[0-9a-f]{64}$/.test(catalog), 'Invalid revision');
    const g = '<' + db.ns + 'catalog/' + catalog + '>';
    const marks = await db.select(
      'SELECT ?n WHERE { GRAPH <' + db.ns + 'catalogs> { ' + g + ' a:count ?n } }',
    );
    check(marks.length === 1, 'Catalog unavailable');
    // A replacement may have a different digest or be a tombstone. Suppress
    // the baseline by coordinates, independently of the search predicate.
    source +=
      ' UNION { GRAPH ' +
      g +
      ' { ' +
      fields +
      'a:record ?record . ' +
      where +
      ' } FILTER NOT EXISTS { GRAPH ' +
      objects +
      ' { ?other a:repository ?repo ; a:path ?path } } }';
  }
  const rows = await db.select('SELECT ?repo ?path ?sha ?v ?record WHERE { ' + source + ' } LIMIT 4097');
  check(rows.length <= 4096, 'Narrow the search');
  return rows.map(({ repo, path, sha: digest, v, record }) => {
    const entry = v ? JSON.parse(v) : null;
    const row = entry ? entry.data : JSON.parse(record);
    check(
      validRepository(repo) &&
        validPath(path) &&
        row.repository === repo &&
        row.path === path &&
        row.sha256 === digest &&
        (!entry || entry.key === repo + '/' + path),
      'Search identity mismatch',
    );
    return row;
  });
}

function quickHit(row) {
  const id = sha(row.repository + '/' + row.path);
  return {
    id:
      row.id ??
      [
        id.slice(0, 8),
        id.slice(8, 12),
        '8' + id.slice(13, 16),
        'a' + id.slice(17, 20),
        id.slice(20, 32),
      ].join('-'),
    type: 'artifact',
    name: row.name ?? row.path.split('/').pop(),
    path: row.path,
    repository_key: row.repository,
    format: row.format ?? 'generic',
    version: row.version ?? undefined,
    size_bytes: row.size,
    created_at: row.createdAt,
    quarantine_status: row.quarantine,
  };
}

function webHit(row, info) {
  const path = [row.repository, ...row.path.split('/')].map(encodeURIComponent).join('/');
  const uri = '/artifactory/api/storage/' + path;
  return info
    ? {
        uri,
        repo: row.repository,
        path: '/' + row.path,
        size: String(row.size),
        created: row.createdAt,
        lastModified: row.updatedAt ?? row.createdAt,
        downloadUri: '/artifactory/' + path,
      }
    : { uri };
}

export async function searchRequest(ctx, identity, params, web, info) {
  const key = web ? 'repos' : 'repository';
  const requested = params.get(key);
  const repos = requested === null ? null : web ? requested.split(',') : [requested];
  if (params.getAll(key).length > 1 || repos?.some((r) => !validRepository(r))) return [400];
  if (repos?.some((r) => !permits(identity, r, 'read'))) return [403];
  const allowed =
    repos ??
    (identity.admin
      ? null
      : [...new Set(identity.grants.filter((g) => g.actions.includes('read')).map((g) => g.repository))]);
  const term = params.get(web ? 'name' : 'q') ?? '';
  const limit = params.get('limit') ?? '10';
  if (
    !/^-?\d+$/.test(limit) ||
    (web && (!term || term.includes('/'))) ||
    (term && (!validPath(term) || term.length > 512))
  )
    return [400];
  const scoped = !web && !!repos;
  if (!term || (!web && !scoped && Number(limit) === 0))
    return [200, scoped ? { items: [] } : { results: [] }];
  const { filter, score } = plan(term, web);
  const rows = await candidates(ctx, allowed, filter);
  const matches = [];
  for (const row of rows) {
    if (!permits(identity, row.repository, 'read') || (repos && !repos.includes(row.repository))) continue;
    // The source administrator can inspect held records. This never grants a
    // download, and the scoped registry API only returns downloadable files.
    if (!visible(row) && !(identity.admin && !scoped && row.quarantine === 'rejected')) continue;
    const rank = score(row);
    if (rank >= 0) matches.push({ row, rank });
  }
  matches.sort(
    (a, b) =>
      a.rank - b.rank ||
      a.row.repository.localeCompare(b.row.repository) ||
      a.row.path.localeCompare(b.row.path),
  );
  if (scoped) {
    check(matches.length <= 100, 'Narrow the search');
    return [200, { items: matches.map((m) => metadata(m.row)) }];
  }
  if (web) return [200, { results: matches.map((m) => webHit(m.row, info)) }];
  const count = Math.min(50, Math.max(1, Number(limit)));
  return [200, { results: matches.slice(0, count).map((m) => quickHit(m.row)) }];
}

// Operator CLI uses the same visibility rules as the scoped HTTP endpoint.
export async function search(ctx, repository, term) {
  const [status, data] = await searchRequest(
    ctx,
    { admin: true },
    new URLSearchParams({ repository, q: term }),
    false,
    false,
  );
  check(status === 200, 'Invalid query');
  return data.items;
}
