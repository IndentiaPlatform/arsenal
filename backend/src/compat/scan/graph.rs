//! Graph scans (plan task 5.1; REQ-SCAN-060/061/062, REQ-XRAY-DATA-070-073).
//!
//! A client (`jf audit`, the IDE plugins, `jf scan` later) sends a dependency
//! tree. Its components are not artifacts, so nothing native has scanned
//! them: [`run`] matches them against OSV through the fork's advisory client,
//! mints or reuses issues in the same `compat_xr_issues` registry the
//! artifact scans use (custom issues included), enriches them from the
//! feeds, and reads each component's licences from the components indexed
//! artifacts carry, else from the deps.dev package API (cached in
//! `compat_xr_component_licenses`). The [`Outcome`] is stored; the answer is
//! rendered from it and the live registry on every read ([`render`]), so
//! later enrichment and the current policies show up.
//!
//! Everything that shapes data is a pure function with unit tests.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use arsenal_store::StorePool;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::compat::scan::evaluate::{self, ArtifactRef, Input, Kind, Violation};
use crate::compat::scan::findings::{
    self, component_id, dedupe, raw_of_match, severity_rank, ComponentId, Hit, Package, Raw,
};
use crate::compat::scan::view::{fold, ComponentView, FindingRow, IssueView};
use crate::compat::scan::{cvss, state};
use crate::compat::xray::{cwe, licenses};
use crate::services::scanner_service::Dependency;

/// Graph scans are kept this long.
pub const RETENTION_DAYS: i64 = 7;
/// A pending scan not touched for this long is started again on read.
pub const STALE_SECS: i64 = 120;
/// At most this many impact paths are kept per component.
const MAX_PATHS: usize = 10;
/// The tree is not followed deeper than this.
const MAX_DEPTH: usize = 64;
/// At most this many components are scanned per request.
pub const MAX_COMPONENTS: usize = 5000;
/// Concurrent deps.dev licence lookups.
const LICENSE_FETCHES: usize = 8;

// ---------------------------------------------------------------------------
// Tree
// ---------------------------------------------------------------------------

/// The components of a dependency tree, each with up to [`MAX_PATHS`] paths
/// from the root (root first, the component last), in first-seen order.
/// The root is a component only when the tree has no nodes.
pub fn walk(root: &str, nodes: Option<&Value>) -> Vec<(String, Vec<Vec<String>>)> {
    let mut order: Vec<String> = Vec::new();
    let mut paths: HashMap<String, Vec<Vec<String>>> = HashMap::new();
    let mut stack: Vec<String> = vec![root.to_string()];
    visit(nodes, &mut stack, &mut order, &mut paths);
    if order.is_empty() && !root.is_empty() {
        return vec![(root.to_string(), vec![vec![root.to_string()]])];
    }
    order
        .into_iter()
        .map(|id| {
            let p = paths.remove(&id).unwrap_or_default();
            (id, p)
        })
        .collect()
}

fn visit(
    nodes: Option<&Value>,
    stack: &mut Vec<String>,
    order: &mut Vec<String>,
    paths: &mut HashMap<String, Vec<Vec<String>>>,
) {
    if stack.len() > MAX_DEPTH {
        return;
    }
    for n in nodes.and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = n
            .get("component_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        // A cycle back into the current path is not followed.
        if stack.iter().any(|s| s == id) {
            continue;
        }
        if order.len() >= MAX_COMPONENTS && !paths.contains_key(id) {
            continue;
        }
        stack.push(id.to_string());
        let list = paths.entry(id.to_string()).or_insert_with(|| {
            order.push(id.to_string());
            Vec::new()
        });
        let full = list.len() >= MAX_PATHS;
        if !full {
            list.push(stack.clone());
        }
        if !full {
            visit(n.get("nodes"), stack, order, paths);
        }
        stack.pop();
    }
}

/// A component id's scheme, package name and version
/// (`npm://lodash:4.17.15` → `npm`, `lodash`, `4.17.15`;
/// `gav://g:a:1` → `gav`, `g:a`, `1`).
pub fn parse_id(id: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = id.split_once("://")?;
    let (name, version) = rest.rsplit_once(':')?;
    (!scheme.is_empty() && !name.is_empty() && !version.is_empty())
        .then_some((scheme, name, version))
}

// ---------------------------------------------------------------------------
// OS packages
// ---------------------------------------------------------------------------

/// Alpine branches after the scanned one that are asked about, at most up to
/// `v3.<this>`; branches that do not exist answer nothing.
const ALPINE_LAST_MINOR: u32 = 30;

/// An OS package of an image (`alpine://3.10:busybox:1.30.1-r5`,
/// `debian://buster:libc6:2.28-10`): distro scheme, release, package name
/// and version (a Debian version may carry an epoch `1:2.3`).
pub fn os_package(id: &str) -> Option<(&str, &str, &str, &str)> {
    let (scheme, rest) = id.split_once("://")?;
    if !matches!(scheme, "alpine" | "debian" | "ubuntu") {
        return None;
    }
    let mut it = rest.splitn(3, ':');
    let (release, name, version) = (it.next()?, it.next()?, it.next()?);
    (!release.is_empty() && !name.is_empty() && !version.is_empty())
        .then_some((scheme, release, name, version))
}

/// The Alpine `major.minor` of a release (`3.10.9` → `3`, `10`).
fn alpine_release(release: &str) -> Option<(u32, u32)> {
    let mut it = release.trim_start_matches('v').split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.parse().ok()?;
    Some((major, minor))
}

/// The Debian release number of a codename (or of a number).
fn debian_release(release: &str) -> Option<&str> {
    Some(match release {
        "jessie" | "8" => "8",
        "stretch" | "9" => "9",
        "buster" | "10" => "10",
        "bullseye" | "11" => "11",
        "bookworm" | "12" => "12",
        "trixie" | "13" => "13",
        "forky" | "14" => "14",
        _ => return None,
    })
}

/// The OSV ecosystem of a distro release (`alpine`, `3.10` → `Alpine:v3.10`;
/// `debian`, `buster` → `Debian:10`). Ubuntu is not matched.
pub fn os_ecosystem(scheme: &str, release: &str) -> Option<String> {
    match scheme {
        "alpine" => alpine_release(release).map(|(a, b)| format!("Alpine:v{a}.{b}")),
        "debian" => debian_release(release).map(|n| format!("Debian:{n}")),
        _ => None,
    }
}

/// The Alpine branches after `release`, nearest first. Alpine's security
/// database of a branch stops when the branch reaches its end of life; an
/// advisory a later branch records and the own branch never mentions
/// (published after that) still applies when the version is below the later
/// branch's fix. See [`nearest_later`].
pub fn alpine_later(release: &str) -> Vec<String> {
    let Some((major, minor)) = alpine_release(release) else {
        return Vec::new();
    };
    (minor + 1..=ALPINE_LAST_MINOR.max(minor + 1))
        .map(|m| format!("Alpine:v{major}.{m}"))
        .collect()
}

/// The nearest later branch that records advisories the own branch does not
/// know at all (`known`: every advisory of the own branch, whatever its
/// version), with those advisories. An advisory the own branch records is
/// decided by the own branch alone (fixed there, or not affected).
pub fn nearest_later(
    known: &std::collections::HashSet<String>,
    later: &[(String, Vec<String>)],
) -> Option<(String, std::collections::BTreeSet<String>)> {
    later.iter().find_map(|(eco, ids)| {
        let new: std::collections::BTreeSet<String> = ids
            .iter()
            .filter(|i| !known.contains(*i))
            .cloned()
            .collect();
        (!new.is_empty()).then(|| (eco.clone(), new))
    })
}

/// The later-branch requests of the Alpine queries in `deps`: each one's
/// index, its own-branch query, and the later branches to ask.
pub fn later_requests(deps: &[(usize, Dependency)]) -> Vec<(usize, Dependency, Vec<String>)> {
    deps.iter()
        .filter_map(|(i, d)| {
            let release = d.ecosystem.strip_prefix("Alpine:")?;
            let later = alpine_later(release);
            (!later.is_empty()).then(|| (*i, d.clone(), later))
        })
        .collect()
}

/// The raw OSV batch of [`later_requests`]: per request the own branch
/// without a version, then each later branch at the version.
pub fn later_batch(reqs: &[(usize, Dependency, Vec<String>)]) -> Vec<Value> {
    let q = |eco: &str, name: &str, version: Option<&str>| {
        let mut m = json!({ "package": { "name": name, "ecosystem": eco } });
        if let Some(v) = version {
            m["version"] = json!(v);
        }
        m
    };
    reqs.iter()
        .flat_map(|(_, d, later)| {
            std::iter::once(q(&d.ecosystem, &d.name, None)).chain(
                later
                    .iter()
                    .map(|eco| q(eco, &d.name, d.version.as_deref())),
            )
        })
        .collect()
}

/// The later-branch queries that follow from the answers to [`later_batch`]
/// (the advisory ids of each query, in its order): per request, the nearest
/// later branch with advisories the own branch does not know, and those ids.
pub fn later_queries(
    reqs: &[(usize, Dependency, Vec<String>)],
    answers: &[Vec<String>],
) -> Vec<(usize, Dependency, std::collections::BTreeSet<String>)> {
    let mut at = 0usize;
    let mut out = Vec::new();
    for (i, d, later) in reqs {
        let n = later.len() + 1;
        let slice = answers.get(at..at + n).unwrap_or_default();
        at += n;
        let Some((own, rest)) = slice.split_first() else {
            continue;
        };
        let known: std::collections::HashSet<String> = own.iter().cloned().collect();
        let branches: Vec<(String, Vec<String>)> =
            later.iter().cloned().zip(rest.iter().cloned()).collect();
        if let Some((eco, ids)) = nearest_later(&known, &branches) {
            out.push((
                *i,
                Dependency {
                    ecosystem: eco,
                    ..d.clone()
                },
                ids,
            ));
        }
    }
    out
}

/// The advisory ids of each query of an OSV batch answer.
pub fn batch_ids(body: &Value) -> Option<Vec<Vec<String>>> {
    let results = body.get("results")?.as_array()?;
    Some(
        results
            .iter()
            .map(|r| {
                r.get("vulns")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.get("id").and_then(Value::as_str).map(String::from))
                    .collect()
            })
            .collect(),
    )
}

fn osv_batch_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        std::env::var("COMPAT_XR_OSV_BATCH_URL")
            .unwrap_or_else(|_| "https://api.osv.dev/v1/querybatch".to_string())
    })
}

/// Asks OSV which advisories the own and the later Alpine branches record
/// (ids only); a feed that does not answer adds no later-branch query.
async fn alpine_later_queries(
    deps: &[(usize, Dependency)],
) -> Vec<(usize, Dependency, std::collections::BTreeSet<String>)> {
    let reqs = later_requests(deps);
    if reqs.is_empty() || osv_batch_url().is_empty() {
        return Vec::new();
    }
    let batch = later_batch(&reqs);
    let http = &findings::shared_feeds().http;
    let mut answers: Vec<Vec<String>> = Vec::with_capacity(batch.len());
    for chunk in batch.chunks(1000) {
        let resp = http
            .post(osv_batch_url())
            .json(&json!({ "queries": chunk }))
            .send()
            .await;
        let ids = match resp {
            Ok(r) if r.status().is_success() => {
                r.json::<Value>().await.ok().as_ref().and_then(batch_ids)
            }
            _ => None,
        };
        match ids {
            Some(ids) if ids.len() == chunk.len() => answers.extend(ids),
            _ => return Vec::new(),
        }
    }
    later_queries(&reqs, &answers)
}

/// The repository package type of an Xray scheme.
pub fn format_of(scheme: &str) -> &str {
    match scheme {
        "gav" => "maven",
        "gem" => "rubygems",
        "deb" => "debian",
        other => other,
    }
}

/// The wire package type of an Xray scheme (`gav` → `maven`).
pub fn package_type(scheme: &str) -> String {
    format_of(scheme).to_string()
}

/// The [`ComponentId`] of a graph component, keeping the id as sent.
pub fn component(id: &str) -> Option<ComponentId> {
    if let Some((scheme, release, name, version)) = os_package(id) {
        let (purl_type, ns) = match scheme {
            "alpine" => ("apk", "alpine"),
            "debian" => ("deb", "debian"),
            _ => ("deb", "ubuntu"),
        };
        return Some(ComponentId {
            scheme: id.to_string(),
            short: id.split_once("://").map_or(id, |(_, s)| s).to_string(),
            purl: format!(
                "pkg:{purl_type}/{ns}/{}@{}?distro={release}",
                urlencoding::encode(name),
                urlencoding::encode(version)
            ),
        });
    }
    let (scheme, name, version) = parse_id(id)?;
    let format = format_of(scheme);
    let mut c = match (scheme, name.rsplit_once(['/', ':'])) {
        ("gav", Some((g, a))) => component_id(format, Some(g), a, version),
        ("npm", Some((scope, n))) if scope.starts_with('@') => {
            component_id(format, Some(scope), n, version)
        }
        _ => component_id(format, None, name, version),
    };
    c.scheme = id.to_string();
    Some(c)
}

// ---------------------------------------------------------------------------
// Outcome
// ---------------------------------------------------------------------------

/// One scanned component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comp {
    pub id: String,
    pub paths: Vec<Vec<String>>,
    #[serde(default)]
    pub licenses: Vec<String>,
}

/// One issue on one component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredHit {
    pub issue_id: String,
    pub component: String,
    pub severity: String,
    #[serde(default)]
    pub fixed_versions: Vec<String>,
}

/// What a finished scan found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub components: Vec<Comp>,
    pub hits: Vec<StoredHit>,
    /// The root's package type when the graph names one
    /// (`properties.package_type`: an `oci` image archive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_type: Option<String>,
}

/// The OSV query of each component that has an ecosystem, with its index.
pub fn dependencies(comps: &[(String, Vec<Vec<String>>)]) -> Vec<(usize, Dependency)> {
    comps
        .iter()
        .enumerate()
        .filter_map(|(i, (id, _))| {
            if let Some((scheme, release, name, version)) = os_package(id) {
                return Some((
                    i,
                    Dependency {
                        name: name.to_string(),
                        version: Some(version.to_string()),
                        ecosystem: os_ecosystem(scheme, release)?,
                    },
                ));
            }
            let (scheme, name, version) = parse_id(id)?;
            let eco = findings::osv_ecosystem(format_of(scheme))?;
            Some((
                i,
                Dependency {
                    name: name.to_string(),
                    version: Some(version.to_string()),
                    ecosystem: eco.to_string(),
                },
            ))
        })
        .collect()
}

/// The packages [`dedupe`] places findings on.
pub fn packages(comps: &[(String, Vec<Vec<String>>)]) -> Vec<Package> {
    comps
        .iter()
        .filter_map(|(id, _)| {
            let (name, version) = match os_package(id) {
                Some((_, _, name, version)) => (name, version),
                None => parse_id(id).map(|(_, n, v)| (n, v))?,
            };
            Some(Package {
                name: name.to_string(),
                version: Some(version.to_string()),
                id: component(id)?,
                licenses: Vec::new(),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// The registry fields a rendered issue needs beyond [`IssueView`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IssueExtra {
    pub references: Vec<String>,
    pub affected: Option<Value>,
}

/// Watch id → (watch name, policy id → policy name).
pub type WatchNames = HashMap<Uuid, (String, HashMap<Uuid, String>)>;

/// Violations grouped by (watch, kind, issue): policies, fail_build, the
/// worst violation.
type Grouped<'a> = BTreeMap<(String, &'static str, String), (Vec<Value>, bool, &'a Violation)>;

/// Everything [`render`] reads.
pub struct Rendering<'a> {
    pub scan_id: Uuid,
    pub root: &'a str,
    pub outcome: &'a Outcome,
    pub issues: &'a [IssueView],
    pub extra: &'a HashMap<String, IssueExtra>,
    pub include_vulnerabilities: bool,
    pub include_licenses: bool,
    /// `Some` in watch mode: the violations and the name of each watch.
    pub violations: Option<(&'a [Violation], &'a WatchNames)>,
}

/// A score in Xray's graph form (`7.4`), empty when unknown.
pub fn score_wire(score: Option<f64>) -> String {
    score.map(|s| format!("{s:.1}")).unwrap_or_default()
}

/// The `cwe_details` of a CWE list (only the catalogued ones); `None` when
/// none is catalogued.
pub fn cwe_details(ids: &[String]) -> Option<Value> {
    let mut m = Map::new();
    for id in ids {
        if let Some(w) = cwe::find(id) {
            m.insert(
                id.clone(),
                json!({ "name": w.name, "description": w.description }),
            );
        }
    }
    (!m.is_empty()).then_some(Value::Object(m))
}

/// The `cves[]` of an issue in the graph form: scores and vectors apart,
/// v2 keys always present (empty when unknown), v4 left out (no scorer).
pub fn cves_doc(issue: &IssueView) -> Vec<Value> {
    let v2 = issue.cvss_v2_vector.as_deref().map(cvss::v2_vector);
    let v2_bare = v2
        .as_deref()
        .map(|v| v.trim_start_matches("CVSS:2.0/").to_string())
        .unwrap_or_default();
    let v2_score = issue
        .cvss_v2_score
        .or_else(|| v2.as_deref().and_then(cvss::v2_score));
    let v3 = issue.cvss_v3_vector.clone().unwrap_or_default();
    let v3_score = issue.cvss_v3_score.or_else(|| cvss::v3_score(&v3));
    issue
        .cves()
        .into_iter()
        .map(|cve| {
            let mut m = Map::new();
            m.insert("cve".into(), json!(cve));
            m.insert("cvss_v2_score".into(), json!(score_wire(v2_score)));
            m.insert("cvss_v2_vector".into(), json!(v2_bare));
            m.insert("cvss_v3_score".into(), json!(score_wire(v3_score)));
            m.insert("cvss_v3_vector".into(), json!(v3));
            m.insert("cwe".into(), json!(issue.cwe));
            if let Some(d) = cwe_details(&issue.cwe) {
                m.insert("cwe_details".into(), d);
            }
            Value::Object(m)
        })
        .collect()
}

fn paths_doc(paths: &[Vec<String>]) -> Value {
    Value::Array(
        paths
            .iter()
            .map(|p| Value::Array(p.iter().map(|c| json!({ "component_id": c })).collect()))
            .collect(),
    )
}

/// One `components` entry: identity and impact paths, plus `extra` keys.
pub fn component_doc(comp: &Comp, extra: Map<String, Value>) -> Value {
    let (scheme, name, version) = match os_package(&comp.id) {
        Some((s, _, n, v)) => (s, n, v),
        None => parse_id(&comp.id).unwrap_or(("", &comp.id, "")),
    };
    let mut m = Map::new();
    m.insert("component_id".into(), json!(comp.id));
    m.insert("package_name".into(), json!(name));
    m.insert("package_version".into(), json!(version));
    m.insert("package_type".into(), json!(package_type(scheme)));
    m.extend(extra);
    m.insert("impact_paths".into(), paths_doc(&comp.paths));
    Value::Object(m)
}

/// The fixed versions of `issue_id` on `component`.
fn fixed_of(outcome: &Outcome, issue_id: &str, component: &str) -> Vec<String> {
    outcome
        .hits
        .iter()
        .find(|h| h.issue_id == issue_id && h.component == component)
        .map(|h| h.fixed_versions.clone())
        .unwrap_or_default()
}

/// The vulnerable ranges of an issue on a component (from its OSV record).
fn infected_of(extra: Option<&IssueExtra>, comp: &str) -> Vec<String> {
    let Some(affected) = extra.and_then(|e| e.affected.as_ref()) else {
        return Vec::new();
    };
    if let Some((scheme, release, name, _)) = os_package(comp) {
        let Some(eco) = os_ecosystem(scheme, release) else {
            return Vec::new();
        };
        return findings::vulnerable_ranges(affected, &eco, name);
    }
    let Some((scheme, name, _)) = parse_id(comp) else {
        return Vec::new();
    };
    let Some(eco) = findings::osv_ecosystem(format_of(scheme)) else {
        return Vec::new();
    };
    findings::vulnerable_ranges(affected, eco, name)
}

/// The `components` of an issue on the scanned components.
fn issue_components(r: &Rendering<'_>, issue: &IssueView, only: &[String]) -> Map<String, Value> {
    let mut out = Map::new();
    let extra = r.extra.get(&issue.issue_id);
    for c in &r.outcome.components {
        if !issue.components.contains(&c.id) || (!only.is_empty() && !only.contains(&c.id)) {
            continue;
        }
        let mut m = Map::new();
        m.insert(
            "fixed_versions".into(),
            json!(fixed_of(r.outcome, &issue.issue_id, &c.id)),
        );
        m.insert("infected_versions".into(), json!(infected_of(extra, &c.id)));
        out.insert(c.id.clone(), component_doc(c, m));
    }
    out
}

/// The fields every issue-based entry shares.
fn issue_fields(r: &Rendering<'_>, issue: &IssueView) -> Map<String, Value> {
    let summary = if issue.summary.is_empty() {
        issue.issue_key.clone()
    } else {
        issue.summary.clone()
    };
    let refs = r
        .extra
        .get(&issue.issue_id)
        .map(|e| e.references.clone())
        .unwrap_or_default();
    let mut m = Map::new();
    m.insert("issue_id".into(), json!(issue.issue_id));
    m.insert("summary".into(), json!(summary));
    m.insert("severity".into(), json!(issue.severity));
    m.insert("provider".into(), json!(issue.provider));
    m.insert("cves".into(), Value::Array(cves_doc(issue)));
    m.insert("references".into(), json!(refs));
    m.insert("is_high_profile".into(), json!(false));
    m
}

/// One `vulnerabilities[]` entry.
pub fn vulnerability_doc(r: &Rendering<'_>, issue: &IssueView) -> Value {
    vulnerability_with_research(r, issue, &super::research::CATALOG)
}

fn vulnerability_with_research(
    r: &Rendering<'_>,
    issue: &IssueView,
    catalog: &super::research::Catalog,
) -> Value {
    let mut m = issue_fields(r, issue);
    if let Some(entry) = catalog.get(issue) {
        m.insert("extended_information".into(), json!(entry));
    }
    m.insert(
        "components".into(),
        Value::Object(issue_components(r, issue, &[])),
    );
    Value::Object(m)
}

/// The `licenses[]`: one entry per known licence key with its components.
pub fn licenses_doc(outcome: &Outcome) -> Vec<Value> {
    let mut by_key: BTreeMap<&str, Vec<&Comp>> = BTreeMap::new();
    for c in &outcome.components {
        for l in &c.licenses {
            if l != findings::UNKNOWN_LICENSE {
                by_key.entry(l.as_str()).or_default().push(c);
            }
        }
    }
    by_key
        .into_iter()
        .map(|(key, comps)| {
            let components: Map<String, Value> = comps
                .iter()
                .map(|c| (c.id.clone(), component_doc(c, Map::new())))
                .collect();
            json!({
                "license_key": key,
                "license_name": crate::compat::xray::summary::license_full_name(key),
                "references": crate::compat::xray::summary::license_urls(key),
                "components": components,
            })
        })
        .collect()
}

/// The `violations[]` of watch mode: one entry per watch, kind and issue
/// (licence key, component), its policies merged; ignored ones left out.
pub fn violations_doc(r: &Rendering<'_>) -> Vec<Value> {
    let Some((violations, names)) = r.violations else {
        return Vec::new();
    };
    let issues: HashMap<&str, &IssueView> =
        r.issues.iter().map(|i| (i.issue_id.as_str(), i)).collect();
    let mut grouped: Grouped<'_> = BTreeMap::new();
    for v in violations.iter().filter(|v| v.ignore_rule_id.is_none()) {
        let Some((watch, policies)) = names.get(&v.watch_id) else {
            continue;
        };
        let e = grouped
            .entry((watch.clone(), v.kind.as_str(), v.issue_id.clone()))
            .or_insert_with(|| (Vec::new(), false, v));
        e.0.push(json!({
            "policy": policies.get(&v.policy_id).cloned().unwrap_or_default(),
            "rule": v.rule_name,
            "is_blocking": v.is_blocking,
        }));
        e.1 |= v.fail_build;
        if severity_rank(&v.severity) > severity_rank(&e.2.severity) {
            e.2 = v;
        }
    }
    grouped
        .into_iter()
        .map(|((watch, kind, issue_id), (policies, fail_build, v))| {
            let mut m = match (v.kind, issues.get(issue_id.as_str())) {
                (Kind::Security, Some(issue)) => {
                    let mut m = issue_fields(r, issue);
                    m.insert(
                        "components".into(),
                        Value::Object(issue_components(r, issue, &v.components)),
                    );
                    m
                }
                _ => {
                    let mut m = Map::new();
                    m.insert("issue_id".into(), json!(issue_id));
                    if v.kind == Kind::License {
                        m.insert("license_key".into(), json!(issue_id));
                        m.insert(
                            "license_name".into(),
                            json!(crate::compat::xray::summary::license_full_name(&issue_id)),
                        );
                        m.insert("summary".into(), json!(format!("License {issue_id}")));
                    }
                    let comps: Map<String, Value> = r
                        .outcome
                        .components
                        .iter()
                        .filter(|c| v.components.contains(&c.id))
                        .map(|c| (c.id.clone(), component_doc(c, Map::new())))
                        .collect();
                    m.insert("components".into(), Value::Object(comps));
                    m
                }
            };
            m.insert("severity".into(), json!(v.severity));
            m.insert("type".into(), json!(kind));
            m.insert("watch_name".into(), json!(watch));
            m.insert("policies".into(), Value::Array(policies));
            m.insert("fail_build".into(), json!(fail_build));
            Value::Object(m)
        })
        .collect()
}

/// The highest severity among `docs` (`None` without any).
pub fn top_severity(docs: &[Value]) -> Option<String> {
    docs.iter()
        .filter_map(|d| d.get("severity").and_then(Value::as_str))
        .max_by_key(|s| severity_rank(s))
        .filter(|s| severity_rank(s) > 0)
        .map(String::from)
}

/// The finished answer.
pub fn render(r: &Rendering<'_>) -> Value {
    let scheme = parse_id(r.root)
        .map(|(s, _, _)| s)
        .or_else(|| r.root.split_once("://").map(|(s, _)| s))
        .unwrap_or_default();
    let mut m = Map::new();
    m.insert("scan_id".into(), json!(r.scan_id.to_string()));
    let pt = r
        .outcome
        .package_type
        .clone()
        .unwrap_or_else(|| package_type(scheme));
    m.insert("package_type".into(), json!(pt));
    m.insert("component_id".into(), json!(r.root));
    m.insert("status".into(), json!("completed"));
    m.insert("progress_percentage".into(), json!(100));
    let mut top = None;
    if r.violations.is_some() {
        let v = violations_doc(r);
        top = top_severity(&v);
        m.insert("violations".into(), Value::Array(v));
    } else if r.include_vulnerabilities {
        let v: Vec<Value> = r.issues.iter().map(|i| vulnerability_doc(r, i)).collect();
        top = top_severity(&v);
        m.insert("vulnerabilities".into(), Value::Array(v));
    } else {
        let all: Vec<Value> = r
            .issues
            .iter()
            .map(|i| json!({"severity": i.severity}))
            .collect();
        top = top.or(top_severity(&all));
    }
    if let Some(t) = top {
        m.insert("top_vuln_severity".into(), json!(t));
    }
    if r.include_licenses {
        m.insert("licenses".into(), Value::Array(licenses_doc(r.outcome)));
    }
    Value::Object(m)
}

/// The severity of a finding: as the feed rated it, else (`Unknown`, as the
/// Alpine and Debian records leave it) the CVSS v3 band of the registry's
/// score, else the v2 band.
pub fn severity_of(found: &str, row: &IssueRow) -> String {
    if severity_rank(found) > 0 {
        return found.to_string();
    }
    let v3 = row
        .cvss_v3_score
        .or_else(|| row.cvss_v3_vector.as_deref().and_then(cvss::v3_score));
    let band = |s: f64, v2: bool| -> &'static str {
        match s {
            s if !v2 && s >= 9.0 => "Critical",
            s if s >= 7.0 => "High",
            s if s >= 4.0 => "Medium",
            s if s > 0.0 => "Low",
            _ => "Unknown",
        }
    };
    match (v3, row.cvss_v2_score) {
        (Some(s), _) => band(s, false),
        (None, Some(s)) => band(s, true),
        _ => "Unknown",
    }
    .to_string()
}

/// The issue views of an outcome, from its hits and the registry rows.
pub fn issue_views(outcome: &Outcome, rows: &[IssueRow]) -> Vec<IssueView> {
    let by_id: HashMap<&str, &IssueRow> = rows.iter().map(|r| (r.issue_id.as_str(), r)).collect();
    let finding_rows: Vec<FindingRow> = outcome
        .hits
        .iter()
        .filter_map(|h| {
            let i = by_id.get(h.issue_id.as_str())?;
            Some(FindingRow {
                issue_id: i.issue_id.clone(),
                issue_key: i.issue_key.clone(),
                aliases: i.aliases.clone(),
                provider: i.provider.clone(),
                issue_type: i.issue_type.clone(),
                finding_severity: severity_of(&h.severity, i),
                summary: i.summary.clone(),
                description: i.description.clone(),
                cvss_v2_vector: i.cvss_v2_vector.clone(),
                cvss_v2_score: i.cvss_v2_score,
                cvss_v3_vector: i.cvss_v3_vector.clone(),
                cvss_v3_score: i.cvss_v3_score,
                cvss_v4_vector: i.cvss_v4_vector.clone(),
                cwe: i.cwe.clone(),
                published: i.published,
                created_at: i.created_at,
                component_id: h.component.clone(),
                fixed_versions: h.fixed_versions.clone(),
            })
        })
        .collect();
    fold(finding_rows)
}

/// The scanned components as the evaluator sees them.
pub fn component_views(outcome: &Outcome, root: &str) -> Vec<ComponentView> {
    outcome
        .components
        .iter()
        .map(|c| ComponentView {
            component_id: c.id.clone(),
            short_id: c
                .id
                .split_once("://")
                .map_or(c.id.clone(), |(_, s)| s.to_string()),
            pkg_type: parse_id(&c.id)
                .map(|(s, _, _)| package_type(s))
                .unwrap_or_default(),
            licenses: findings::or_unknown(c.licenses.clone()),
            is_root: c.id == root,
            path: None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Licences
// ---------------------------------------------------------------------------

/// The deps.dev system and package name of a component.
pub fn depsdev_key(id: &str) -> Option<(&'static str, String, String)> {
    let (scheme, name, version) = parse_id(id)?;
    let system = match scheme {
        "npm" => "npm",
        "gav" => "maven",
        "pypi" => "pypi",
        "go" => "go",
        "cargo" => "cargo",
        "nuget" => "nuget",
        _ => return None,
    };
    Some((system, name.to_string(), version.to_string()))
}

/// The licence keys of a deps.dev version answer.
pub fn depsdev_licenses(body: &Value) -> Vec<String> {
    findings::license_keys(body.get("licenses").unwrap_or(&Value::Null))
}

fn depsdev_base() -> &'static str {
    static BASE: OnceLock<String> = OnceLock::new();
    BASE.get_or_init(|| {
        std::env::var("COMPAT_XR_DEPSDEV_URL")
            .unwrap_or_else(|_| "https://api.deps.dev".to_string())
            .trim_end_matches('/')
            .to_string()
    })
}

/// The licences of a component from deps.dev; `None` when the feed did not
/// answer (not cached, asked again next time).
async fn depsdev_fetch(http: &reqwest::Client, id: &str) -> Option<Vec<String>> {
    let base = depsdev_base();
    if base.is_empty() {
        return Some(Vec::new());
    }
    let Some((system, name, version)) = depsdev_key(id) else {
        return Some(Vec::new());
    };
    let url = format!(
        "{base}/v3/systems/{system}/packages/{}/versions/{}",
        urlencoding::encode(&name),
        urlencoding::encode(&version)
    );
    let resp = http.get(url).send().await.ok()?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Some(Vec::new());
    }
    if !resp.status().is_success() {
        return None;
    }
    let body: Value = resp.json().await.ok()?;
    Some(depsdev_licenses(&body))
}

/// The licences of `ids`: what indexed artifacts carry, else the cache,
/// else deps.dev; then the License Studio overrides.
pub(crate) async fn component_licenses(
    db: &StorePool,
    ids: &[String],
) -> arsenal_store::Result<HashMap<String, Vec<String>>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let known: Vec<(String, Vec<String>)> = arsenal_store::query_as(
        "SELECT DISTINCT ON (component_id) component_id, licenses FROM compat_xr_components \
         WHERE component_id = ANY($1) AND licenses <> ARRAY['Unknown']::text[] \
         AND cardinality(licenses) > 0 ORDER BY component_id",
    )
    .bind(ids)
    .fetch_all(db)
    .await?;
    out.extend(known);
    let missing: Vec<String> = ids
        .iter()
        .filter(|i| !out.contains_key(*i))
        .cloned()
        .collect();
    let cached: Vec<(String, Vec<String>)> = arsenal_store::query_as(
        "SELECT component_id, licenses FROM compat_xr_component_licenses \
         WHERE component_id = ANY($1)",
    )
    .bind(&missing)
    .fetch_all(db)
    .await?;
    out.extend(cached);
    let fetch: Vec<String> = missing
        .into_iter()
        .filter(|i| !out.contains_key(i))
        .collect();
    let http = &findings::shared_feeds().http;
    let fetched: Vec<(String, Option<Vec<String>>)> = futures::stream::iter(fetch)
        .map(|id| async move {
            let l = depsdev_fetch(http, &id).await;
            (id, l)
        })
        .buffer_unordered(LICENSE_FETCHES)
        .collect()
        .await;
    for (id, l) in fetched {
        let Some(l) = l else { continue };
        arsenal_store::query(
            "INSERT INTO compat_xr_component_licenses (component_id, licenses, fetched_at) \
             VALUES ($1, $2, now()) ON CONFLICT (component_id) DO UPDATE SET \
             licenses = EXCLUDED.licenses, fetched_at = now()",
        )
        .bind(&id)
        .bind(&l)
        .execute(db)
        .await?;
        out.insert(id, l);
    }
    let mut views: Vec<ComponentView> = ids
        .iter()
        .map(|id| ComponentView {
            component_id: id.clone(),
            short_id: String::new(),
            pkg_type: String::new(),
            licenses: out.get(id).cloned().unwrap_or_default(),
            is_root: false,
            path: None,
        })
        .collect();
    let ov = licenses::overrides(db, ids).await?;
    licenses::apply_overrides(&mut views, &ov);
    Ok(views
        .into_iter()
        .map(|v| (v.component_id, v.licenses))
        .collect())
}

// ---------------------------------------------------------------------------
// Store and job
// ---------------------------------------------------------------------------

/// A registry row a rendered issue reads.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct IssueRow {
    pub issue_id: String,
    pub issue_key: String,
    pub aliases: Vec<String>,
    pub provider: String,
    pub issue_type: String,
    pub summary: String,
    pub description: String,
    pub cvss_v2_vector: Option<String>,
    pub cvss_v2_score: Option<f64>,
    pub cvss_v3_vector: Option<String>,
    pub cvss_v3_score: Option<f64>,
    pub cvss_v4_vector: Option<String>,
    pub cwe: Vec<String>,
    pub published: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub refs: Value,
    pub osv_affected: Option<Value>,
}

/// The registry rows of `ids`.
pub async fn issue_rows(db: &StorePool, ids: &[String]) -> arsenal_store::Result<Vec<IssueRow>> {
    arsenal_store::query_as(
        "SELECT issue_id, issue_key, aliases, provider, issue_type, summary, description, \
         cvss_v2_vector, cvss_v2_score, cvss_v3_vector, cvss_v3_score, cvss_v4_vector, cwe, \
         published, created_at, refs, osv_affected FROM compat_xr_issues WHERE issue_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await
}

/// The references and OSV ranges of each row.
pub fn extras(rows: &[IssueRow]) -> HashMap<String, IssueExtra> {
    rows.iter()
        .map(|r| {
            let references = r
                .refs
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().or_else(|| v.get("url").and_then(Value::as_str)))
                .map(String::from)
                .collect();
            (
                r.issue_id.clone(),
                IssueExtra {
                    references,
                    affected: r.osv_affected.clone(),
                },
            )
        })
        .collect()
}

/// A stored graph scan.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct ScanRow {
    pub id: Uuid,
    pub root: String,
    pub request: Value,
    pub watches: Vec<String>,
    pub repo_path: Option<String>,
    pub status: String,
    pub outcome: Option<Value>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub stale: bool,
}

/// Stores a new scan and starts its job.
pub async fn create(
    db: &StorePool,
    request: &Value,
    watches: &[String],
    repo_path: Option<&str>,
    user: &str,
) -> arsenal_store::Result<Uuid> {
    arsenal_store::query(
        "DELETE FROM compat_xr_graph_scans WHERE created_at < now() - make_interval(days => $1)",
    )
    .bind(RETENTION_DAYS as i32)
    .execute(db)
    .await?;
    let id = Uuid::new_v4();
    let root = request
        .get("component_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    arsenal_store::query(
        "INSERT INTO compat_xr_graph_scans (id, root, request, watches, repo_path, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(root)
    .bind(request)
    .bind(watches)
    .bind(repo_path)
    .bind(user)
    .execute(db)
    .await?;
    spawn(db.clone(), id);
    Ok(id)
}

/// Runs the job of scan `id` in the background.
pub fn spawn(db: StorePool, id: Uuid) {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    tokio::spawn(async move {
        if let Err(e) = run(&db, id).await {
            tracing::warn!(scan = %id, error = %e, "compat xray graph scan failed");
            let _ = arsenal_store::query(
                "UPDATE compat_xr_graph_scans SET status = 'failed', error = $2, \
                 updated_at = now() WHERE id = $1",
            )
            .bind(id)
            .bind("failed to scan the graph")
            .execute(&db)
            .await;
        }
    });
}

/// Scan `id`, unless it is no longer pending.
pub async fn run(db: &StorePool, id: Uuid) -> arsenal_store::Result<()> {
    let Some((root, request)): Option<(String, Value)> = arsenal_store::query_as(
        "SELECT root, request FROM compat_xr_graph_scans WHERE id = $1 AND status = 'pending'",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    else {
        return Ok(());
    };
    let comps = walk(&root, request.get("nodes"));
    let mut deps = dependencies(&comps);
    // Per query, the advisories it may contribute (`None`: all of them).
    let mut allow: Vec<Option<std::collections::BTreeSet<String>>> = vec![None; deps.len()];
    for (i, d, ids) in alpine_later_queries(&deps).await {
        deps.push((i, d));
        allow.push(Some(ids));
    }
    let query: Vec<Dependency> = deps.iter().map(|(_, d)| d.clone()).collect();
    let lookup = findings::advisory_client().query_osv_detailed(&query).await;
    let mut raws: Vec<Raw> = Vec::new();
    for (((i, d), matches), allow) in deps.iter().zip(&lookup.per_dep).zip(&allow) {
        let version = d.version.clone().unwrap_or_default();
        for m in matches {
            if allow.as_ref().is_some_and(|a| !a.contains(&m.id)) {
                continue;
            }
            let mut raw = raw_of_match(m, &d.name, &version);
            // Placed by component id below, not by name lookup.
            raw.component = Some(comps[*i].0.clone());
            raws.push(raw);
        }
    }
    let pkgs = packages(&comps);
    let root_id = component(&root).unwrap_or_else(|| ComponentId {
        scheme: root.clone(),
        short: root.clone(),
        purl: String::new(),
    });
    let mut hits: Vec<Hit> = place(&raws, &pkgs, &root_id);
    let ids: Vec<&ComponentId> = pkgs.iter().map(|p| &p.id).collect();
    hits.extend(crate::compat::scan::custom::hits(db, &ids).await?);

    let mut stored: Vec<StoredHit> = Vec::new();
    {
        let mut conn = db.acquire().await?;
        for h in &hits {
            let issue_id = if h.key.starts_with("custom:") {
                let id: Option<String> = arsenal_store::query_scalar(
                    "SELECT issue_id FROM compat_xr_issues WHERE issue_key = $1 \
                     AND provider = 'Custom'",
                )
                .bind(&h.key)
                .fetch_optional(&mut *conn)
                .await?;
                let Some(id) = id else { continue };
                id
            } else {
                findings::upsert_issue(&mut conn, h).await?
            };
            stored.push(StoredHit {
                issue_id,
                component: h.component.clone(),
                severity: h.severity.to_string(),
                fixed_versions: h.fixed_versions.clone(),
            });
        }
    }
    let issue_ids: Vec<String> = stored.iter().map(|h| h.issue_id.clone()).collect();
    findings::enrich_issues(db, findings::shared_feeds(), &issue_ids, 2).await?;

    let comp_ids: Vec<String> = comps.iter().map(|(c, _)| c.clone()).collect();
    let lic = component_licenses(db, &comp_ids).await?;
    let outcome = Outcome {
        components: comps
            .into_iter()
            .map(|(id, paths)| Comp {
                licenses: lic.get(&id).cloned().unwrap_or_default(),
                id,
                paths,
            })
            .collect(),
        hits: stored,
        package_type: request
            .pointer("/properties/package_type")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from),
    };
    let (status, error) = if lookup.degraded {
        ("failed", Some("the vulnerability feed did not answer"))
    } else {
        ("completed", None)
    };
    arsenal_store::query(
        "UPDATE compat_xr_graph_scans SET status = $2, outcome = $3, error = $4, \
         updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(serde_json::to_value(&outcome).unwrap_or(Value::Null))
    .bind(error)
    .execute(db)
    .await?;
    Ok(())
}

/// Findings placed on the graph components: `raw.component` carries the
/// component id, so each lands on that exact node.
pub fn place(raws: &[Raw], pkgs: &[Package], root: &ComponentId) -> Vec<Hit> {
    let mut out = Vec::new();
    for raw in raws {
        let target = raw.component.as_deref().unwrap_or_default();
        let one: Vec<Package> = pkgs
            .iter()
            .filter(|p| p.id.scheme == target)
            .cloned()
            .collect();
        let mut r = raw.clone();
        r.component = one.first().map(|p| p.name.clone());
        r.version = one.first().and_then(|p| p.version.clone());
        out.extend(dedupe(std::slice::from_ref(&r), &one, root));
    }
    // Duplicates (an advisory listed twice for one node) collapse here.
    let mut merged: BTreeMap<(String, String), Hit> = BTreeMap::new();
    for h in out {
        match merged.get_mut(&(h.key.clone(), h.component.clone())) {
            Some(m) => {
                if severity_rank(h.severity) > severity_rank(m.severity) {
                    m.severity = h.severity;
                }
                for f in h.fixed_versions {
                    if !m.fixed_versions.contains(&f) {
                        m.fixed_versions.push(f);
                    }
                }
            }
            None => {
                merged.insert((h.key.clone(), h.component.clone()), h);
            }
        }
    }
    merged.into_values().collect()
}

/// Scan `id` (`None` when unknown or expired); a pending scan untouched for
/// [`STALE_SECS`] is marked stale.
pub async fn get(db: &StorePool, id: Uuid) -> arsenal_store::Result<Option<ScanRow>> {
    arsenal_store::query_as(
        "SELECT id, root, request, watches, repo_path, status, outcome, error, created_at, \
         (status = 'pending' AND updated_at < now() - make_interval(secs => $2)) AS stale \
         FROM compat_xr_graph_scans WHERE id = $1 \
         AND created_at >= now() - make_interval(days => $3)",
    )
    .bind(id)
    .bind(STALE_SECS as f64)
    .bind(RETENTION_DAYS as i32)
    .fetch_optional(db)
    .await
}

/// Restart a stale pending scan (its job died with the process).
pub async fn restart(db: &StorePool, id: Uuid) -> arsenal_store::Result<()> {
    let n = arsenal_store::query(
        "UPDATE compat_xr_graph_scans SET updated_at = now() WHERE id = $1 \
         AND status = 'pending' AND updated_at < now() - make_interval(secs => $2)",
    )
    .bind(id)
    .bind(STALE_SECS as f64)
    .execute(db)
    .await?
    .rows_affected();
    if n > 0 {
        spawn(db.clone(), id);
    }
    Ok(())
}

/// The watches a finished scan is evaluated against: the named ones, else
/// with `repo_path` the active watches covering its repository; each with
/// its name and its policies' names.
pub async fn watches_of(
    db: &StorePool,
    names: &[String],
    repo_path: Option<&str>,
) -> arsenal_store::Result<Vec<evaluate::ActiveWatch>> {
    let all = evaluate::active_watches(db).await?;
    let repo = repo_path
        .map(|p| p.trim_matches('/'))
        .and_then(|p| p.split('/').next())
        .filter(|r| !r.is_empty());
    Ok(all
        .into_iter()
        .filter(|w| {
            if !names.is_empty() {
                names.contains(&w.watch.name)
            } else {
                repo.is_some_and(|r| state::covers(&w.watch.resources, r))
            }
        })
        .collect())
}

/// The violations of `watches` on a finished scan.
pub fn violations(
    outcome: &Outcome,
    root: &str,
    repo_path: Option<&str>,
    issues: &[IssueView],
    watches: &[evaluate::ActiveWatch],
    ignore: &[evaluate::IgnoreRule],
) -> Vec<Violation> {
    let components = component_views(outcome, root);
    let path = repo_path.unwrap_or_default().trim_matches('/');
    let (repo_key, inner) = path.split_once('/').unwrap_or((path, ""));
    let artifact = ArtifactRef {
        id: Uuid::nil(),
        repo_key: repo_key.to_string(),
        path: inner.to_string(),
    };
    let op_risk = HashMap::new();
    let now = Utc::now();
    watches
        .iter()
        .flat_map(|w| {
            evaluate::evaluate(&Input {
                artifact: &artifact,
                issues,
                components: &components,
                op_risk: &op_risk,
                watch: &w.watch,
                policies: &w.policies,
                ignore_rules: ignore,
                now,
            })
        })
        .collect()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
