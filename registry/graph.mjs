import { workloadInventory } from './workloads.mjs';
import { readFile } from 'node:fs/promises';
import { fromBom } from './cyclonedx.mjs';
import { check, literal, namespace, sha, vocab } from './indentiadb.mjs';

export function label(value, field) {
  check(
    typeof value === 'string' &&
      value.length > 0 &&
      value.length <= 2048 &&
      value.trim() === value &&
      !/[\u0000-\u001f\u007f\ud800-\udfff]/u.test(value),
    'Invalid ' + field,
  );
  return value;
}

function array(values, field) {
  check(Array.isArray(values), 'Expected array ' + field);
  return values;
}

function keyed(values, key) {
  const result = new Map();
  for (const item of array(values, key)) {
    const id = label(item[key], key);
    check(!result.has(id), 'Duplicate ' + key + ' ' + id);
    result.set(id, item);
  }
  return result;
}

function reference(items, key) {
  check(items.has(key), 'Unknown reference ' + key);
  return items.get(key);
}

// A component occurrence is local to one image. Identical packages may have
// different resolved dependencies, scan outcomes or suppliers in another build.
export function triples(tenant, input) {
  const ns = namespace(tenant);
  const rows = new Set();
  const id = (kind, ...parts) => '<' + ns + kind + '/' + sha(JSON.stringify(parts)) + '>';
  const edge = (s, p, o) => rows.add(s + ' <' + vocab + p + '> ' + o + ' .');
  const field = (s, p, v) => edge(s, p, literal(label(v, p)));
  const images = keyed(input.images, 'digest');
  const image = (digest) => {
    reference(images, digest);
    return id('image', digest);
  };
  const manifest = id('snapshot', 'current');
  field(manifest, 'capturedAt', input.capturedAt);
  check(
    /^\d{4}-\d\d-\d\dT.*Z$/.test(input.capturedAt) && Number.isFinite(Date.parse(input.capturedAt)),
    'Expected UTC capturedAt',
  );
  for (const license of array(input.forbiddenLicenses, 'forbiddenLicenses'))
    field(manifest, 'forbids', license);
  for (const [digest, raw] of images) {
    const record = 'bom' in raw ? fromBom(raw) : raw;
    check(/^sha256:[0-9a-f]{64}$/.test(digest), 'Expected an immutable image digest');
    const subject = image(digest);
    field(subject, 'digest', digest);
    field(subject, 'image', record.name);
    check(['approved', 'rejected', 'unknown'].includes(record.status), 'Invalid image status');
    field(subject, 'status', record.status);
    for (const issue of array(record.findings, 'image findings')) field(subject, 'affectedBy', issue);
    for (const base of array(record.bases, 'bases')) edge(subject, 'basedOn', image(base));
    const components = keyed(record.components, 'ref');
    const component = (ref) => {
      reference(components, ref);
      return id('component', digest, ref);
    };
    for (const root of array(record.direct, 'direct')) edge(subject, 'dependsOn', component(root));
    // A disconnected component would silently disappear from impact reports.
    const reachable = new Set(record.direct);
    for (const ref of reachable) {
      for (const child of array(reference(components, ref).dependsOn, 'dependsOn')) reachable.add(child);
    }
    check(reachable.size === components.size, 'Orphaned component');
    for (const [ref, c] of components) {
      const node = component(ref);
      field(node, 'package', c.purl);
      check(/^pkg:[^\s]+@[^\s]+$/.test(c.purl), 'Expected a versioned package URL');
      field(node, 'supplier', c.supplier);
      for (const license of array(c.licenses, 'licenses')) field(node, 'license', license);
      for (const issue of array(c.findings, 'findings')) field(node, 'affectedBy', issue);
      for (const other of array(c.dependsOn, 'dependsOn')) edge(node, 'dependsOn', component(other));
    }
  }
  // A base cannot be a descendant of itself. Bound traversal even for
  // duplicate paths in multi-stage builds.
  const descendants = new Map();
  const remaining = new Map();
  for (const [digest, image] of images) {
    remaining.set(digest, image.bases.length);
    for (const base of image.bases) {
      if (!descendants.has(base)) descendants.set(base, []);
      descendants.get(base).push(digest);
    }
  }
  const ready = [...remaining.keys()].filter((key) => remaining.get(key) === 0);
  for (const base of ready) {
    for (const child of descendants.get(base) ?? []) {
      remaining.set(child, remaining.get(child) - 1);
      if (remaining.get(child) === 0) ready.push(child);
    }
  }
  check(ready.length === images.size, 'Cyclic image ancestry');
  for (const [key, w] of keyed(workloadInventory(input), 'id')) {
    check(typeof w.running === 'boolean', 'Missing running state');
    const node = id('workload', key);
    field(node, 'workload', key);
    field(node, 'application', w.application);
    field(node, 'environment', w.environment);
    field(node, 'state', w.running ? 'running' : 'stopped');
    edge(node, 'uses', image(w.digest));
  }
  for (const [key, b] of keyed(input.builds, 'id')) {
    field(id('build', key), 'build', key);
    edge(id('build', key), 'produced', image(b.digest));
  }
  return [...rows].sort();
}

function graphName(db, revision) {
  check(typeof revision === 'string' && /^[0-9a-f]{64}$/.test(revision), 'Invalid snapshot revision');
  return '<' + db.ns + 'graph/' + revision + '>';
}

// Stage immutable, tenant-scoped triples in bounded batches. Publish only after
// reading the complete content back. Retries reuse identical RDF statements.
export async function publish(db, snapshot) {
  const rows = triples(db.tenant, snapshot);
  const revision = sha(rows.join('\n'));
  const graph = graphName(db, revision);
  for (let i = 0; i < rows.length; i += 250) {
    await db.update('INSERT DATA { GRAPH ' + graph + ' {\n' + rows.slice(i, i + 250).join('\n') + '\n} }');
  }
  const stored = await db.select('SELECT ?s ?p ?o WHERE { GRAPH ' + graph + ' { ?s ?p ?o } }');
  const actual = stored
    .map(({ s, p, o }) => {
      const relation = ['dependsOn', 'basedOn', 'uses', 'produced'].includes(p.slice(vocab.length));
      return '<' + s + '> <' + p + '> ' + (relation ? '<' + o + '>' : literal(o)) + ' .';
    })
    .sort();
  check(sha(actual.join('\n')) === revision, 'Incomplete or inconsistent graph readback');
  await db.update(
    'INSERT DATA { GRAPH <' + db.ns + 'snapshots> { ' + graph + ' a:revision "' + revision + '" . } }',
  );
  return { revision, triples: rows.length, capturedAt: snapshot.capturedAt };
}

export const reports = ['applications', 'licenses', 'rejected', 'rebuilds', 'suppliers'];

export async function report(db, revision, kind, issue) {
  check(reports.includes(kind), 'Expected applications, licenses, rejected, rebuilds or suppliers');
  const graph = graphName(db, revision);
  const [stamp] = await db.select(`SELECT ?time WHERE {
    GRAPH <${db.ns}snapshots> { ${graph} a:revision "${revision}" }
    GRAPH ${graph} { ?snapshot a:capturedAt ?time }
  }`);
  check(stamp?.time, 'Snapshot not published for this tenant');
  const source = new URL('../backend/src/api/handlers/supply_chain/' + kind + '.rq', import.meta.url);
  let filter = '';
  if (issue !== undefined) {
    check(['applications', 'rebuilds', 'suppliers'].includes(kind), 'This report has no issue filter');
    filter = ' FILTER (?issue = ' + literal(label(issue, 'issue')) + ')';
  }
  const query = (await readFile(source, 'utf8')).replace('$graph', graph).replace('$filter', () => filter);
  const rows = await db.select(query);
  rows.sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b)));
  if (kind !== 'suppliers') return { capturedAt: stamp.time, revision, rows };
  const groups = new Map();
  for (const { supplier, ...evidence } of rows) {
    if (!groups.has(supplier)) groups.set(supplier, []);
    groups.get(supplier).push(evidence);
  }
  const ranked = [...groups]
    .map(([supplier, evidence]) => ({ supplier, risks: evidence.length, evidence }))
    .sort((a, b) => b.risks - a.risks || a.supplier.localeCompare(b.supplier));
  return { capturedAt: stamp.time, revision, rows: ranked };
}
