// Check production statement literals and the main composed registry queries.
// This is a compilation test. Data-dependent paths also need endpoint tests.
const { spawnSync } = require('node:child_process');
const { join, resolve } = require('node:path');
const { tmpdir } = require('node:os');
const fs = require('node:fs');

process.chdir(resolve(__dirname, '../..'));
const directory = 'backend/src';
const rows = [];
const source = new Map();
const constants = new Map();

function decode(raw, quoted) {
  if (raw !== undefined) return raw;
  try {
    return JSON.parse(quoted.replace(/\\\n\s*/g, ''));
  } catch {
    // Rust escape sequences that are not JSON escapes need a runtime test.
    return undefined;
  }
}
function record(location, sql) {
  if (sql && /^\s*(select|insert|delete|update|with|set|refresh)\s/i.test(sql)) {
    rows.push([location, sql]);
  }
}
function constant(file, key) {
  const value = constants.get(file + ':' + key);
  if (!value) throw Error('Missing SQL constant ' + file + ':' + key);
  return value;
}
function template(file, match, substitutions) {
  const input = source.get(file).match(match)?.[1];
  if (!input) throw Error('Missing SQL template in ' + file);
  return input.replace(/\{(\w+)\}/g, (_, key) => {
    if (!Object.hasOwn(substitutions, key)) throw Error('Missing ' + key + ' in ' + file);
    return substitutions[key];
  });
}
for (const file of fs.readdirSync(directory, { recursive: true }).sort()) {
  if (!file.endsWith('.rs') || /(?:^|\/)(?:tests?|test_[^/]+)(?:\.rs|\/)|_tests\.rs$/.test(file)) continue;
  const text = fs.readFileSync(join(directory, file), 'utf8')
    .split(/#\[cfg\(test\)\]\s*(?:pub\(crate\) )?mod tests/)[0];
  source.set(file, text);
  for (const m of text.matchAll(/arsenal_store::query(?:_as|_scalar)?(?:\s*::\s*<[^;]{1,140}?>)?!?\(\s*(?:[A-Za-z0-9_:]+\s*,\s*)?(?:r(#*)"([\s\S]*?)"\1|("(?:[^"\\]|\\[\s\S])*"))/g)) {
    record(file + ':' + text.slice(0, m.index).split('\n').length, decode(m[2], m[3]));
  }
  for (const m of text.matchAll(/\bconst\s+(\w+)\s*:\s*&(?:'static\s+)?str\s*=\s*(?:r(#*)"([\s\S]*?)"\2|("(?:[^"\\]|\\[\s\S])*"))\s*;/g)) {
    const sql = decode(m[3], m[4]);
    const key = file + ':' + m[1];
    constants.set(key, sql);
    // The version mutation is a fragment. Prepare both consumers below.
    if (m[1] !== 'VERSION_UPSERT_CTE' && !/\{\w+\}/.test(sql)) record(key, sql);
  }
}

const open = 'services/open_findings.rs';
const sbom = 'services/sbom_service.rs';
const key = constant(open, 'ADVISORY_KEY_SQL');
for (const filter of ['', 'AND a.repository_id = $1']) {
  const cte = template(open, /r#"(WITH latest_scans[\s\S]*?)"#,/, {
    filter, key, rank: constant(open, 'SEVERITY_RANK_SQL')
  });
  const n = filter ? 1 : 0;
  record(sbom + ':cve_drilldown_sql', template(sbom, /fn cve_drilldown_sql[\s\S]*?r#"([\s\S]*?)"#,/, {
    cte, key, rank:n + 1, ack:n + 2, limit:n + 3, offset:n + 4
  }));
}
const stats = 'services/storage_stats_service.rs';
record(stats + ':recompute_path_stats', template(stats, /r#"\s*(WITH RECURSIVE path_ref[\s\S]*?)"#/, {
  union: constant(stats, 'PATH_REF_UNION_SQL'), max_depth:16
}));
const gc = 'services/storage_gc_service.rs';
record(gc + ':record_oci_gc_candidates', template(gc,
  /fn record_oci_gc_candidates[\s\S]*?r#"\s*(INSERT INTO oci_gc_candidates[\s\S]*?)"#/,
  { manifest: 'oci-manifests/', blob: 'oci-blobs/' }));
record(gc + ':orphan', 'SELECT a.id FROM artifacts a JOIN repositories r ON a.repository_id = r.id WHERE ' +
  constant(gc, 'ORPHAN_PREDICATE_SQL'));
const repos = 'api/handlers/repositories.rs';
const tagPage = quoted(repos, /fn fetch_docker_tag_rows[\s\S]*?(" ORDER BY t\.name, t\.tag LIMIT [^"]+")/)
  .replace('{}', '2').replace('{}', '3');
for (const variant of ['', '_SINGLE']) {
  record(repos + ':docker_tags' + variant.toLowerCase(), template(repos,
    /fn fetch_docker_tag_rows[\s\S]*?r#"(SELECT[\s\S]*?)"#/, {
      from_sql: constant(repos, `DOCKER_TAG_ROWS${variant}_FROM_SQL`),
      where_sql: constant(repos, `DOCKER_TAG_ROWS${variant}_WHERE_SQL`)
    }) + tagPage);
}
const packages = 'services/package_service.rs';
const writes = [...source.get(packages).matchAll(/r#"(\s*\{VERSION_UPSERT_CTE\}[\s\S]*?)"#/g)];
if (writes.length !== 2) throw Error('Check package version upsert consumers');
for (const m of writes) {
  record(packages + ':version', m[1].replace('{VERSION_UPSERT_CTE}', () => constant(packages, 'VERSION_UPSERT_CTE')));
}

// Include composed queries whose SQL is not a single argument at the call site.
function quoted(file, pattern) {
  const found = source.get(file).match(pattern);
  const sql = found && decode(undefined, found[1]);
  if (!sql) throw Error('Missing composed query in ' + file);
  return sql;
}
const mcp = 'services/mcp_introspection.rs';
const deletion = 'api/handlers/repositories/delete_job.rs';
const purgeable = quoted(repos, /fn purgeable_key_sql[\s\S]*?("(?:[^"\\]|\\[\s\S])*")/)
  .replaceAll('{manifest}', constant('storage/keys.rs', 'OCI_MANIFEST_STORAGE_PREFIX'));
const batch = quoted(deletion, /async fn delete_batch[\s\S]*?("WITH batch AS [^"]+")/);
for (const table of ['artifacts', 'artifact_versions']) {
  record(deletion + ':' + table, batch.replaceAll('{table}', table)
    .replace('{purgeable}', purgeable.replaceAll('{col}', 'b.storage_key')));
}
record(deletion + ':purge', quoted(deletion, /async fn purge\([\s\S]*?("SELECT id, storage_key [^"]+")/)
  .replace('{purgeable}', purgeable.replaceAll('{col}', 'storage_key')));
const claim = quoted(mcp, /("WITH busy AS \([\s\S]*?RETURNING \{\}")/);
const authorization = quoted(mcp, /fn repo_authorized[\s\S]*?("[(][^"]+")/)
  .replaceAll('{j}', 'p').replaceAll('{n}', '5');
const columns = constant(mcp, 'JOB_COLUMNS').split(', ').map(c => 'j.' + c).join(', ');
record(mcp + ':claim', claim.replace('{}', () => authorization).replace('{}', () => columns));

const permissions = 'services/permission_service.rs';
const cidrs = quoted(permissions, /fn cidr_condition_expr[\s\S]*?("[(][^"]+")/)
  .replaceAll('{alias}', 'p').replaceAll('{ip_ref}', '$4');
record(permissions + ':query_actions', template(permissions,
  /async fn query_actions[\s\S]*?r#"\s*(WITH candidate_rules[\s\S]*?)"#,/, {
    condition_columns: "(p.conditions ? 'allowed_cidrs') AS conditioned, " +
      "(NOT (p.conditions ? 'mcp_namespaces') AND " + cidrs + ") AS ip_ok",
    tally: constant(permissions, 'CONDITION_TALLY_SQL')
  }));
const findings = 'compat/scan/findings.rs';
const advisory = quoted(findings, /macro_rules! apply_sql[\s\S]*?("UPDATE compat_xr_issues[^"]+")/);
const tail = quoted(findings, /stringify!\(\$stamp\),\s*(" = now\(\)[^"]+")/);
for (const feed of ['osv_at', 'nvd_at']) record(findings + ':' + feed, advisory + feed + tail);

if (!rows.length) throw Error('No registry queries found');
const folder = fs.mkdtempSync(join(tmpdir(), 'arsenal-queries-'));
try {
  const input = join(folder, 'input.json');
  const report = join(folder, 'failed.json');
  fs.writeFileSync(input, JSON.stringify(rows));
  const run = spawnSync('cargo', ['test', '--locked', '-p', 'arsenal-store', '--lib', 'prepare_inventory', '--', '--ignored', '--nocapture'], {
    stdio:'inherit',
    env:{ ...process.env, ARSENAL_QUERY_INVENTORY:input, ARSENAL_QUERY_REPORT:report }
  });
  if (run.error) throw run.error;
  if (fs.existsSync(report)) {
    for (const [file, message] of JSON.parse(fs.readFileSync(report, 'utf8'))) console.error(file, message);
  }
  process.exitCode = run.status ?? 1;
} finally {
  fs.rmSync(folder, { recursive:true, force:true });
}
