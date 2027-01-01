//! Custom issues (plan task 3.5; REQ-XRAY-DATA-027).
//!
//! An admin adds an issue of their own through `POST /xray/api/v1/events`. It
//! lives in the issue registry (`compat_xr_issues`) with `provider: Custom`,
//! the caller's id as its `issue_id` and `custom:<id>` as its key, so the
//! readers of findings (summary, graph, violations) treat it like any other
//! issue. What the registry has no column for (package type, components with
//! their vulnerable versions, CVEs, sources) is kept in its `custom` document.
//!
//! - [`parse`] checks a create or update body; [`wire`] shapes the
//!   `GET /api/v2/events/<id>` answer, adding [`vulnerable_ranges`] to each
//!   component.
//! - [`matches`] / [`hits`]: [`crate::compat::scan::findings::ingest`] adds a
//!   finding for every custom issue whose package type and name match one of
//!   the artifact's components and whose vulnerable versions hold its
//!   version. Xray's range syntax: `[1.0.0]`, `[1.0, 2.0)`, `(,1.2.3]`,
//!   `[1.0,)`, or a bare version.
//! - A write marks the artifacts holding a component of the issue's package
//!   stale ([`touch`]), so the next reader derives their findings again.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use arsenal_store::StorePool;
use axum::http::StatusCode;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};

use crate::api::handlers::escape_like_literal;
use crate::compat::error::XrayError;
use crate::compat::scan::findings::{name_version, pypi_name, scheme_of, ComponentId, Hit};
use crate::compat::xray::wire::{parse_object, BodyError};

/// The provider of custom issues.
pub const PROVIDER: &str = "Custom";
/// The severities a custom issue may carry.
const SEVERITIES: &[&str] = &[
    "Critical",
    "High",
    "Medium",
    "Low",
    "Information",
    "Unknown",
];

/// The registry key of custom issue `id`.
pub fn key_of(id: &str) -> String {
    format!("custom:{id}")
}

/// `404 Failed to get vulnerability <id>`.
pub fn not_found(id: &str) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!("Failed to get vulnerability {id}"),
    )
}

/// The `DELETE` answer text.
pub fn deleted_info(id: &str) -> String {
    format!("Vulnerability with id {id} has been successfully deleted")
}

/// One component of a custom issue.
#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub id: String,
    pub vulnerable_versions: Vec<String>,
    pub fixed_versions: Vec<String>,
}

/// A custom issue as the caller describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomIssue {
    pub id: String,
    /// As sent (`Security`); shown lower-cased.
    pub issue_type: String,
    pub severity: String,
    pub summary: String,
    pub description: String,
    pub package_type: String,
    pub components: Vec<Component>,
    pub cves: Vec<Value>,
    pub sources: Vec<Value>,
}

fn bad(msg: impl Into<String>) -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, msg)
}

fn string_of(m: &Map<String, Value>, k: &str) -> Result<String, XrayError> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.trim().to_owned()),
        _ => Err(BodyError::Json.to_error()),
    }
}

fn strings_of(m: &Map<String, Value>, k: &str) -> Result<Vec<String>, XrayError> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                v.as_str()
                    .map(|s| s.trim().to_owned())
                    .ok_or_else(|| BodyError::Json.to_error())
            })
            .collect(),
        _ => Err(BodyError::Json.to_error()),
    }
}

fn objects_of(m: &Map<String, Value>, k: &str) -> Result<Vec<Value>, XrayError> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) if a.iter().all(Value::is_object) => Ok(a.clone()),
        _ => Err(BodyError::Json.to_error()),
    }
}

/// Checks a create (`path_id` `None`, the id comes from the body) or update
/// (`path_id` names the issue; a body id is ignored) body.
pub fn parse(body: &[u8], path_id: Option<&str>) -> Result<CustomIssue, XrayError> {
    let m = parse_object(body, BodyError::Json)?;
    let id = match path_id {
        Some(p) => p.trim().to_owned(),
        None => string_of(&m, "id")?,
    };
    if id.is_empty() {
        return Err(bad("Failed to create vulnerability: id is required"));
    }
    if id.contains('/') {
        return Err(bad(format!("Invalid vulnerability id {id}")));
    }
    let provider = string_of(&m, "provider")?;
    if !provider.is_empty() && !provider.eq_ignore_ascii_case(PROVIDER) {
        return Err(bad("provider must be Custom"));
    }
    let raw_sev = string_of(&m, "severity")?;
    let severity = SEVERITIES
        .iter()
        .find(|s| s.eq_ignore_ascii_case(&raw_sev))
        .ok_or_else(|| bad(format!("Invalid severity '{raw_sev}'")))?;
    let issue_type = match string_of(&m, "type")? {
        t if t.is_empty() => "Security".to_owned(),
        t => t,
    };
    let package_type = string_of(&m, "package_type")?.to_ascii_lowercase();
    let mut components = Vec::new();
    for c in objects_of(&m, "components")? {
        let cm = c.as_object().expect("objects_of keeps objects");
        let cid = string_of(cm, "id")?;
        if cid.is_empty() {
            return Err(bad("component id is required"));
        }
        components.push(Component {
            id: cid,
            vulnerable_versions: strings_of(cm, "vulnerable_versions")?,
            fixed_versions: strings_of(cm, "fixed_versions")?,
        });
    }
    if components.is_empty() {
        return Err(bad("at least one component is required"));
    }
    Ok(CustomIssue {
        id,
        issue_type,
        severity: (*severity).to_owned(),
        summary: string_of(&m, "summary")?,
        description: string_of(&m, "description")?,
        package_type,
        components,
        cves: objects_of(&m, "cves")?,
        sources: objects_of(&m, "sources")?,
    })
}

impl CustomIssue {
    /// The `custom` column.
    pub fn document(&self) -> Value {
        json!({
            "package_type": self.package_type,
            "components": self.components.iter().map(|c| json!({
                "id": c.id,
                "vulnerable_versions": c.vulnerable_versions,
                "fixed_versions": c.fixed_versions,
            })).collect::<Vec<_>>(),
            "cves": self.cves,
            "sources": self.sources,
        })
    }

    /// The CVE ids the issue names (registry aliases).
    pub fn cve_ids(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in &self.cves {
            if let Some(id) = c.get("cve").and_then(Value::as_str).map(str::trim) {
                let id = id.to_ascii_uppercase();
                if id.starts_with("CVE-") && !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        out
    }

    /// The first numeric CVSS v3 score the CVEs carry.
    pub fn cvss_v3_score(&self) -> Option<f64> {
        self.cves.iter().find_map(|c| match c.get("cvss_v3")? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.split('/').next()?.trim().parse().ok(),
            _ => None,
        })
    }

    /// Rebuilds an issue from its registry row.
    pub fn from_row(row: &Row) -> Self {
        let d = &row.custom;
        let strs = |v: Option<&Value>| -> Vec<String> {
            v.and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let objs = |k: &str| -> Vec<Value> {
            d.get(k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        Self {
            id: row.issue_id.clone(),
            issue_type: row.issue_type.clone(),
            severity: row.severity.clone(),
            summary: row.summary.clone(),
            description: row.description.clone(),
            package_type: d
                .get("package_type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            components: objs("components")
                .iter()
                .map(|c| Component {
                    id: c
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    vulnerable_versions: strs(c.get("vulnerable_versions")),
                    fixed_versions: strs(c.get("fixed_versions")),
                })
                .collect(),
            cves: objs("cves"),
            sources: objs("sources"),
        }
    }
}

/// A custom issue row.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct Row {
    pub issue_id: String,
    pub issue_type: String,
    pub severity: String,
    pub summary: String,
    pub description: String,
    pub custom: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Each vulnerable version range of a component as its own entry, the fixed
/// versions on the last; with no vulnerable versions, everything below each
/// fixed version.
pub fn vulnerable_ranges(c: &Component) -> Vec<Value> {
    let mut out: Vec<Value> = c
        .vulnerable_versions
        .iter()
        .map(|r| json!({ "vulnerable_versions": [r] }))
        .collect();
    if out.is_empty() {
        out = c
            .fixed_versions
            .iter()
            .map(|f| {
                let f = f.trim_matches(['[', ']', '(', ')']);
                json!({ "vulnerable_versions": [format!("(,{f})")], "fixed_versions": [format!("[{f}]")] })
            })
            .collect();
    } else if !c.fixed_versions.is_empty() {
        if let Some(Value::Object(last)) = out.last_mut() {
            last.insert("fixed_versions".into(), json!(c.fixed_versions));
        }
    }
    out
}

fn stamp(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The `GET /api/v2/events/<id>` answer.
pub fn wire(issue: &CustomIssue, created: &DateTime<Utc>, modified: &DateTime<Utc>) -> Value {
    let components: Vec<Value> = issue
        .components
        .iter()
        .map(|c| {
            let mut m = Map::new();
            m.insert("id".into(), json!(c.id));
            m.insert("vulnerable_versions".into(), json!(c.vulnerable_versions));
            if !c.fixed_versions.is_empty() {
                m.insert("fixed_versions".into(), json!(c.fixed_versions));
            }
            m.insert("vulnerable_ranges".into(), json!(vulnerable_ranges(c)));
            Value::Object(m)
        })
        .collect();
    json!({
        "id": issue.id,
        "type": issue.issue_type.to_ascii_lowercase(),
        "provider": PROVIDER,
        "package_type": issue.package_type,
        "severity": issue.severity,
        "summary": issue.summary,
        "description": issue.description,
        "components": components,
        "cves": issue.cves,
        "sources": issue.sources,
        "created": stamp(created),
        "modified": stamp(modified),
    })
}

// ---------------------------------------------------------------------------
// Matching
// ---------------------------------------------------------------------------

/// Compares versions by their dot-separated parts, numerically where both
/// parts are numbers; missing parts count as `0` (`1.0` = `1.0.0`).
pub fn cmp_versions(a: &str, b: &str) -> Ordering {
    let parts = |s: &str| -> Vec<String> {
        s.trim()
            .trim_start_matches('v')
            .split(['.', '-', '+', '_'])
            .map(str::to_owned)
            .collect()
    };
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let x = pa.get(i).map_or("0", String::as_str);
        let y = pb.get(i).map_or("0", String::as_str);
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(m), Ok(n)) => m.cmp(&n),
            _ => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

/// Whether `version` lies in Xray range `range`.
pub fn in_range(version: &str, range: &str) -> bool {
    let r = range.trim();
    let (Some(open), Some(close)) = (r.chars().next(), r.chars().last()) else {
        return false;
    };
    if !matches!(open, '[' | '(') || !matches!(close, ']' | ')') || r.len() < 2 {
        return cmp_versions(version, r) == Ordering::Equal;
    }
    let inner = &r[1..r.len() - 1];
    let Some((lo, hi)) = inner.split_once(',') else {
        // `[1.0.0]`: exactly this version.
        return open == '[' && close == ']' && cmp_versions(version, inner) == Ordering::Equal;
    };
    let (lo, hi) = (lo.trim(), hi.trim());
    let above = lo.is_empty()
        || match cmp_versions(version, lo) {
            Ordering::Greater => true,
            Ordering::Equal => open == '[',
            Ordering::Less => false,
        };
    let below = hi.is_empty()
        || match cmp_versions(version, hi) {
            Ordering::Less => true,
            Ordering::Equal => close == ']',
            Ordering::Greater => false,
        };
    above && below
}

/// The package name a custom component id names (`npm://lodash` or
/// `lodash` → `lodash`), normalised as the component ids are.
fn package_name(id: &str, scheme: &str) -> String {
    let bare = id.split_once("://").map_or(id, |(_, rest)| rest);
    if scheme == "pypi" {
        pypi_name(bare)
    } else {
        bare.to_owned()
    }
}

/// Whether `issue` hits component `c`: same package type and name, and a
/// vulnerable version range (or, with none, a version below a fix) holds
/// its version.
pub fn matches(issue: &CustomIssue, c: &ComponentId) -> bool {
    let want = scheme_of(&issue.package_type).0;
    let Some((have, _)) = c.scheme.split_once("://") else {
        return false;
    };
    if want != have {
        return false;
    }
    let Some((name, version)) = name_version(c) else {
        return false;
    };
    issue.components.iter().any(|ic| {
        package_name(&ic.id, have) == name
            && if ic.vulnerable_versions.is_empty() {
                ic.fixed_versions.iter().any(|f| {
                    let f = f.trim_matches(['[', ']', '(', ')']);
                    cmp_versions(&version, f) == Ordering::Less
                })
            } else {
                ic.vulnerable_versions.iter().any(|r| in_range(&version, r))
            }
    })
}

/// The wire severity of a stored custom severity.
fn severity_static(s: &str) -> &'static str {
    SEVERITIES
        .iter()
        .find(|k| k.eq_ignore_ascii_case(s))
        .copied()
        .unwrap_or("Unknown")
}

/// The findings `issues` add to an artifact with `components`.
pub fn hits_of(issues: &[CustomIssue], components: &[&ComponentId]) -> Vec<Hit> {
    let mut out = Vec::new();
    for issue in issues {
        for c in components {
            if matches(issue, c) {
                out.push(Hit {
                    key: key_of(&issue.id),
                    osv_id: None,
                    aliases: issue.cve_ids().into_iter().collect::<BTreeSet<_>>(),
                    component: c.scheme.clone(),
                    severity: severity_static(&issue.severity),
                    summary: issue.summary.clone(),
                    description: issue.description.clone(),
                    fixed_versions: issue
                        .components
                        .iter()
                        .flat_map(|ic| ic.fixed_versions.clone())
                        .collect(),
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

/// Every custom issue.
pub async fn all(db: &StorePool) -> arsenal_store::Result<Vec<CustomIssue>> {
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT issue_id, issue_type, severity, summary, description, custom, created_at, \
         updated_at FROM compat_xr_issues WHERE provider = 'Custom' AND custom IS NOT NULL",
    )
    .fetch_all(db)
    .await?;
    Ok(rows.iter().map(CustomIssue::from_row).collect())
}

/// The findings the custom issues add to an artifact with `components`.
pub async fn hits(db: &StorePool, components: &[&ComponentId]) -> arsenal_store::Result<Vec<Hit>> {
    Ok(hits_of(&all(db).await?, components))
}

/// Custom issue `id`.
pub async fn get(db: &StorePool, id: &str) -> arsenal_store::Result<Option<Row>> {
    arsenal_store::query_as(
        "SELECT issue_id, issue_type, severity, summary, description, custom, created_at, \
         updated_at FROM compat_xr_issues WHERE issue_id = $1 AND provider = 'Custom'",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Whether issue id `id` is taken (by any provider).
pub async fn exists(db: &StorePool, id: &str) -> arsenal_store::Result<bool> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_xr_issues WHERE issue_id = $1 OR issue_key = $2)",
    )
    .bind(id)
    .bind(key_of(id))
    .fetch_one(db)
    .await
}

/// Adds `issue`; `false` when its id is taken.
pub async fn create(db: &StorePool, issue: &CustomIssue) -> arsenal_store::Result<bool> {
    let n = arsenal_store::query(
        "INSERT INTO compat_xr_issues (issue_id, issue_key, aliases, provider, issue_type, \
         severity, summary, source_summary, description, cvss_v3_score, custom, osv_at, nvd_at) \
         VALUES ($1, $2, $3, 'Custom', $4, $5, $6, true, $7, $8, $9, now(), now()) \
         ON CONFLICT DO NOTHING",
    )
    .bind(&issue.id)
    .bind(key_of(&issue.id))
    .bind(issue.cve_ids())
    .bind(&issue.issue_type)
    .bind(&issue.severity)
    .bind(&issue.summary)
    .bind(&issue.description)
    .bind(issue.cvss_v3_score())
    .bind(issue.document())
    .execute(db)
    .await?
    .rows_affected();
    if n > 0 {
        touch(db, issue).await?;
    }
    Ok(n > 0)
}

/// Replaces custom issue `issue.id`; `false` when there is none.
pub async fn update(db: &StorePool, issue: &CustomIssue) -> arsenal_store::Result<bool> {
    let before = get(db, &issue.id).await?;
    let n = arsenal_store::query(
        "UPDATE compat_xr_issues SET aliases = $2, issue_type = $3, severity = $4, summary = $5, \
         description = $6, cvss_v3_score = $7, custom = $8, updated_at = now() \
         WHERE issue_id = $1 AND provider = 'Custom'",
    )
    .bind(&issue.id)
    .bind(issue.cve_ids())
    .bind(&issue.issue_type)
    .bind(&issue.severity)
    .bind(&issue.summary)
    .bind(&issue.description)
    .bind(issue.cvss_v3_score())
    .bind(issue.document())
    .execute(db)
    .await?
    .rows_affected();
    if n == 0 {
        return Ok(false);
    }
    // Findings of the old and of the new components are both re-derived.
    if let Some(b) = before {
        touch(db, &CustomIssue::from_row(&b)).await?;
    }
    arsenal_store::query("UPDATE compat_xr_findings SET severity = $2 WHERE issue_id = $1")
        .bind(&issue.id)
        .bind(&issue.severity)
        .execute(db)
        .await?;
    touch(db, issue).await?;
    Ok(true)
}

/// Removes custom issue `id` (its findings go with it); `false` when there
/// is none.
pub async fn delete(db: &StorePool, id: &str) -> arsenal_store::Result<bool> {
    let n = arsenal_store::query(
        "DELETE FROM compat_xr_issues WHERE issue_id = $1 AND provider = 'Custom'",
    )
    .bind(id)
    .execute(db)
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// The `compat_xr_components.component_id` patterns of `issue`'s packages
/// (`npm://lodash:%`).
pub fn component_patterns(issue: &CustomIssue) -> Vec<String> {
    let scheme = scheme_of(&issue.package_type).0;
    issue
        .components
        .iter()
        .map(|c| {
            format!(
                "{scheme}://{}:%",
                escape_like_literal(&package_name(&c.id, scheme))
            )
        })
        .collect()
}

/// Marks the artifacts holding a package of `issue` stale, so their
/// findings are derived again on the next read.
pub async fn touch(db: &StorePool, issue: &CustomIssue) -> arsenal_store::Result<()> {
    arsenal_store::query(
        "UPDATE compat_xr_artifacts SET findings_at = NULL, updated_at = now() \
         WHERE artifact_id IN (SELECT artifact_id FROM compat_xr_components \
                               WHERE component_id LIKE ANY($1))",
    )
    .bind(component_patterns(issue))
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
