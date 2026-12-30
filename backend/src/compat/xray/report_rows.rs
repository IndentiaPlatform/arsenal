//! Report row shapes (plan task 6.2), as pure functions:
//!
//! - [`vuln_filter_check`], [`vuln_content_matches`]: the vulnerability
//!   content filters, which differ per API version (REQ-XRAY-DATA-049/116);
//! - [`oprisk_rows`]: operational-risk rows (REQ-XRAY-DATA-042,
//!   REQ-XRAY-POLICIES-069);
//! - [`violation_rows`], [`violation_v1`], [`violation_v2`]: violations-report
//!   rows, one per watch, issue and component with the policies merged, and
//!   the v2 grouped form (REQ-XRAY-POLICIES-051/070/071/074).

use std::collections::HashMap;

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::compat::error::XrayError;
use crate::compat::scan::findings::severity_rank;
use crate::compat::scan::view::{ComponentView, IssueView};
use crate::compat::xray::report_model::{
    glob_ci, impact_path, impacted_artifact, package_type, row_cves, str_list, summary_of, ts,
    ArtifactCtx,
};

pub const BAD_FILTERS: &str = "Failed to parse request filters params";

// ---------------------------------------------------------------------------
// Vulnerability content filters
// ---------------------------------------------------------------------------

fn rfc3339(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// The filters of a content read are refused only on v1, whose `published`
/// is one RFC 3339 string.
pub fn vuln_filter_check(filters: &Value, v2: bool) -> Result<(), XrayError> {
    if v2 {
        return Ok(());
    }
    match filters.get("published") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) if rfc3339(s).is_some() => Ok(()),
        Some(_) => Err(XrayError::new(StatusCode::BAD_REQUEST, BAD_FILTERS)),
    }
}

fn wire_severity(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + &c.as_str().to_ascii_lowercase(),
        None => String::new(),
    }
}

fn globs(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => vec![s.clone()],
        other => str_list(other),
    }
}

/// Whether a stored vulnerability row passes a content read's `filters`.
/// Both versions read `issue_id` and `impacted_artifact`; v1 also reads
/// `min_severity`, `vulnerable_component` and `published`, v2 `severity[]`,
/// `cvss_v3_range{from,to}` and `cwe[]`.
pub fn vuln_content_matches(row: &Value, filters: &Value, v2: bool) -> bool {
    let get = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("");
    if let Some(id) = filters.get("issue_id").and_then(Value::as_str) {
        if get("issue_id") != id {
            return false;
        }
    }
    if let Some(p) = filters.get("impacted_artifact").and_then(Value::as_str) {
        if !glob_ci(p, get("impacted_artifact")) {
            return false;
        }
    }
    if v2 {
        let sev = str_list(filters.get("severity"));
        if !sev.is_empty() && !sev.iter().any(|s| s.eq_ignore_ascii_case(get("severity"))) {
            return false;
        }
        if let Some(r) = filters.get("cvss_v3_range") {
            let score = row
                .get("cvss3_max_score")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let from = r.get("from").and_then(Value::as_f64).unwrap_or(0.0);
            let to = r.get("to").and_then(Value::as_f64).unwrap_or(10.0);
            if score < from || score > to {
                return false;
            }
        }
        let cwe = str_list(filters.get("cwe"));
        if !cwe.is_empty() {
            let have = str_list(row.get("cwe"));
            if !cwe
                .iter()
                .any(|c| have.iter().any(|h| h.eq_ignore_ascii_case(c)))
            {
                return false;
            }
        }
        return true;
    }
    if let Some(min) = filters.get("min_severity").and_then(Value::as_str) {
        if severity_rank(&wire_severity(get("severity"))) < severity_rank(&wire_severity(min)) {
            return false;
        }
    }
    let comps = globs(filters.get("vulnerable_component"));
    if !comps.is_empty()
        && !comps
            .iter()
            .any(|p| glob_ci(p, get("vulnerable_component")))
    {
        return false;
    }
    if let Some(t) = filters
        .get("published")
        .and_then(Value::as_str)
        .and_then(rfc3339)
    {
        if !rfc3339(get("published")).is_some_and(|p| p >= t) {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Operational risk
// ---------------------------------------------------------------------------

/// The operational-risk rows of one artifact: one per component the
/// registries know, with the `fields` of its assessment.
pub fn oprisk_rows(
    a: &ArtifactCtx,
    comps: &[ComponentView],
    fields: &HashMap<String, Map<String, Value>>,
) -> Vec<Value> {
    let artifact = impacted_artifact(a, comps);
    let mut out = Vec::new();
    for c in comps {
        let Some(f) = fields.get(&c.component_id) else {
            continue;
        };
        let mut m = Map::new();
        m.insert("component".into(), json!(c.component_id));
        m.insert("artifact".into(), json!(artifact));
        m.insert("path".into(), json!(a.location()));
        m.insert(
            "impact_path".into(),
            json!(impact_path(a, comps, &c.component_id)),
        );
        m.insert(
            "package_type".into(),
            json!(c.pkg_type.to_ascii_lowercase()),
        );
        m.insert("artifact_scan_time".into(), json!(a.scan_time()));
        m.insert("project_keys".into(), json!(a.project_keys));
        m.extend(f.clone());
        out.push(Value::Object(m));
    }
    out
}

// ---------------------------------------------------------------------------
// Violations
// ---------------------------------------------------------------------------

/// The ignore rule that covers a violation.
#[derive(Debug, Clone, PartialEq)]
pub struct IgnoreRef {
    pub id: Uuid,
    pub author: String,
    pub created: DateTime<Utc>,
    pub notes: String,
}

/// One stored violation of an artifact.
#[derive(Debug, Clone, PartialEq)]
pub struct ViolationFact {
    pub kind: String,
    pub severity: String,
    pub issue_id: String,
    pub components: Vec<String>,
    pub watch_id: Uuid,
    pub watch_name: String,
    pub policy_name: String,
    pub ignore: Option<IgnoreRef>,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
}

/// What a violations report reads besides the violations of one artifact.
pub struct ViolationCtx<'a> {
    pub artifact: &'a ArtifactCtx,
    pub sha256: &'a str,
    pub issues: &'a [IssueView],
    pub comps: &'a [ComponentView],
    /// The operational-risk fields by component id.
    pub oprisk: &'a HashMap<String, Map<String, Value>>,
}

fn ignore_doc(r: &Option<IgnoreRef>) -> Value {
    match r {
        Some(r) => json!({
            "id": r.id.to_string(),
            "author": r.author,
            "created": ts(&r.created),
            "notes": r.notes,
        }),
        None => json!({}),
    }
}

/// `cves[]` of a security violation row: the v3 keys always present.
fn violation_cves(issue: &IssueView) -> Vec<Value> {
    row_cves(issue)
        .into_iter()
        .map(|mut c| {
            if let Some(m) = c.as_object_mut() {
                m.entry("cvss_v3_score").or_insert(Value::Null);
                m.entry("cvss_v3_vector").or_insert(Value::Null);
            }
            c
        })
        .collect()
}

/// The kind-specific fields of a violation row.
fn kind_fields(
    catalog: &crate::compat::scan::research::Catalog,
    ctx: &ViolationCtx<'_>,
    f: &ViolationFact,
    component: &str,
) -> Map<String, Value> {
    let mut m = Map::new();
    let mut put = |k: &str, v: Value| {
        m.insert(k.to_string(), v);
    };
    put("license_key", json!(""));
    put("license_name", json!(""));
    put("cves", json!([]));
    put("cvss2_max_score", json!(0));
    put("cvss3_max_score", json!(0));
    put("fixed_versions", json!([]));
    put("published", json!(""));
    put("provider", json!(""));
    put("references", json!([]));
    put("ui_label", json!(f.issue_id));
    put("summary", json!(f.issue_id));
    match f.kind.as_str() {
        "security" => {
            if let Some(i) = ctx.issues.iter().find(|i| i.issue_id == f.issue_id) {
                if let Some(entry) = catalog.get(i) {
                    put("jfrog_severity", json!(entry.jfrog_research_severity));
                }
                let cves = i.cves();
                put("cves", json!(violation_cves(i)));
                put("cve_ids", json!(cves));
                put("cvss2_max_score", json!(i.cvss_v2_score.unwrap_or(0.0)));
                put("cvss3_max_score", json!(i.cvss_v3_score.unwrap_or(0.0)));
                put("fixed_versions", json!(i.fixed_versions));
                put(
                    "published",
                    json!(i.published.as_ref().map(ts).unwrap_or_default()),
                );
                put("provider", json!(i.provider));
                put("summary", json!(summary_of(i)));
                put(
                    "ui_label",
                    json!(cves.first().cloned().unwrap_or_else(|| f.issue_id.clone())),
                );
            }
            put("severity_source", json!(source_of(ctx.issues, &f.issue_id)));
        }
        "license" => {
            let name = crate::compat::xray::licenses::full_name(&f.issue_id)
                .unwrap_or(&f.issue_id)
                .to_string();
            put("license_key", json!(f.issue_id));
            put("license_name", json!(name));
            put("summary", json!(name));
            put(
                "references",
                json!(crate::compat::xray::summary::license_urls(&f.issue_id)),
            );
        }
        _ => {
            if let Some(o) = ctx.oprisk.get(component) {
                put(
                    "summary",
                    o.get("risk_reason").cloned().unwrap_or(json!(f.issue_id)),
                );
                for (k, v) in o {
                    if k != "risk" && k != "version" {
                        put(k, v.clone());
                    }
                }
            }
        }
    }
    m
}

/// `severity_source` of a security row: where its CVSS score comes from.
fn source_of(issues: &[IssueView], issue_id: &str) -> String {
    match issues.iter().find(|i| i.issue_id == issue_id) {
        Some(i) if i.cvss_v3_vector.is_some() => format!("CVSS V3 from {}", i.provider),
        Some(i) if i.cvss_v2_vector.is_some() => format!("CVSS V2 from {}", i.provider),
        Some(i) => i.provider.clone(),
        None => String::new(),
    }
}

/// The violation rows of one artifact: one per watch, kind, issue and
/// component set, with the names of every policy that flagged it. Rows keep
/// `cve_ids` (for the report filters) and `_created` (for v2) internally.
pub fn violation_rows(ctx: &ViolationCtx<'_>, facts: &[ViolationFact]) -> Vec<Value> {
    let mut groups: Vec<(Vec<&ViolationFact>, Vec<String>)> = Vec::new();
    for f in facts {
        let same = |g: &&ViolationFact| {
            g.watch_id == f.watch_id
                && g.kind == f.kind
                && g.issue_id == f.issue_id
                && g.components == f.components
        };
        match groups.iter_mut().find(|(g, _)| g.first().is_some_and(same)) {
            Some((g, policies)) => {
                g.push(f);
                if !policies.contains(&f.policy_name) {
                    policies.push(f.policy_name.clone());
                }
            }
            None => groups.push((vec![f], vec![f.policy_name.clone()])),
        }
    }
    let a = ctx.artifact;
    let artifact = impacted_artifact(a, ctx.comps);
    groups
        .into_iter()
        .map(|(g, mut policies)| {
            policies.sort();
            let f = g[0];
            let component = f.components.first().cloned().unwrap_or_default();
            let ignore = g.iter().find_map(|x| x.ignore.clone());
            let mut m = Map::new();
            m.insert("type".into(), json!(f.kind));
            m.insert(
                "severity".into(),
                json!(g
                    .iter()
                    .map(|x| x.severity.as_str())
                    .max_by_key(|s| severity_rank(s))
                    .unwrap_or("")),
            );
            m.insert("issue_id".into(), json!(f.issue_id));
            m.insert("watch_name".into(), json!(f.watch_name));
            m.insert("watch_id".into(), json!(f.watch_id.to_string()));
            m.insert("policy_names".into(), json!(policies));
            m.insert("vulnerable_component".into(), json!(component));
            m.insert("vulnerable_component_sha".into(), json!(ctx.sha256));
            m.insert("impacted_artifact".into(), json!(artifact));
            m.insert("path".into(), json!(a.location()));
            m.insert(
                "impact_path".into(),
                json!(impact_path(a, ctx.comps, &component)),
            );
            m.insert(
                "package_type".into(),
                json!(package_type(ctx.comps, &component)),
            );
            m.insert("artifact_scan_time".into(), json!(a.scan_time()));
            m.insert("project_keys".into(), json!(a.project_keys));
            m.insert("issue_ticket".into(), json!([]));
            m.insert(
                "status".into(),
                json!(if ignore.is_some() {
                    "ignored"
                } else {
                    "active"
                }),
            );
            m.insert("ignore_rule_details".into(), ignore_doc(&ignore));
            m.insert(
                "updated".into(),
                json!(ts(&g.iter().map(|x| x.updated).max().unwrap_or(f.updated))),
            );
            m.insert(
                "_created".into(),
                json!(ts(&g.iter().map(|x| x.created).min().unwrap_or(f.created))),
            );
            m.insert("applicability".into(), Value::Null);
            m.insert("applicability_result".into(), Value::Null);
            m.extend(kind_fields(
                &crate::compat::scan::research::CATALOG,
                ctx,
                f,
                &component,
            ));
            Value::Object(m)
        })
        .collect()
}

/// A stored violation row as the v1 content shows it (the internal keys
/// dropped).
pub fn violation_v1(row: &Value) -> Value {
    let mut m = row.as_object().cloned().unwrap_or_default();
    m.remove("cve_ids");
    m.remove("_created");
    Value::Object(m)
}

/// The v1-only keys a v2 grouped row leaves out.
pub const V1_ONLY: [&str; 14] = [
    "status",
    "ignore_rule_details",
    "watch_name",
    "watch_id",
    "vulnerable_component",
    "vulnerable_component_sha",
    "impacted_artifact",
    "impact_path",
    "path",
    "issue_ticket",
    "artifact_scan_time",
    "updated",
    "applicability",
    "applicability_result",
];

fn push_unique(list: &mut Vec<Value>, v: Option<&Value>) {
    if let Some(v) = v.filter(|v| !v.is_null()) {
        if !list.contains(v) {
            list.push(v.clone());
        }
    }
}

/// The v2 content: stored rows grouped by issue and policy set, with the
/// watches, artifacts, components and paths of the group and how many of its
/// occurrences are active or ignored.
pub fn violation_v2(rows: &[Value]) -> Vec<Value> {
    let key = |r: &Value| {
        let mut p = str_list(r.get("policy_names"));
        p.sort();
        (
            r.get("type").cloned().unwrap_or(Value::Null),
            r.get("issue_id").cloned().unwrap_or(Value::Null),
            p,
        )
    };
    let mut groups: Vec<(_, Vec<&Value>)> = Vec::new();
    for r in rows {
        let k = key(r);
        match groups.iter_mut().find(|(gk, _)| *gk == k) {
            Some((_, g)) => g.push(r),
            None => groups.push((k, vec![r])),
        }
    }
    groups
        .into_iter()
        .map(|(_, g)| {
            let mut m = g[0].as_object().cloned().unwrap_or_default();
            let (mut watches, mut artifacts, mut components, mut paths) =
                (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            let mut active = 0;
            for r in &g {
                push_unique(&mut watches, r.get("watch_name"));
                push_unique(&mut artifacts, r.get("impacted_artifact"));
                push_unique(&mut components, r.get("vulnerable_component"));
                push_unique(&mut paths, r.get("path"));
                if r.get("status").and_then(Value::as_str) != Some("ignored") {
                    active += 1;
                }
            }
            let created = g
                .iter()
                .filter_map(|r| r.get("_created").and_then(Value::as_str))
                .min()
                .unwrap_or("")
                .to_string();
            for k in V1_ONLY {
                m.remove(k);
            }
            m.remove("cve_ids");
            m.remove("_created");
            m.insert("watch_names".into(), Value::Array(watches));
            m.insert("impacted_artifacts".into(), Value::Array(artifacts));
            m.insert("component_ids".into(), Value::Array(components));
            m.insert("paths".into(), Value::Array(paths));
            m.insert("active_count".into(), json!(active));
            m.insert("ignored_count".into(), json!(g.len() - active));
            m.insert("issue_tickets".into(), json!([]));
            m.insert("created".into(), json!(created));
            Value::Object(m)
        })
        .collect()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
