//! The wire rules of Xray reports (plan task 6.1; REQ-XRAY-DATA-040/045,
//! 080-083, 087-089; REQ-XRAY-POLICIES-030/031/068/082), as pure functions:
//!
//! - [`validate`]: the request checks with the original's texts, in the
//!   order the original applies them, and the normalised request that the
//!   details and spec endpoints echo;
//! - [`schedule_check`]: a cron schedule that fires twice within 24 hours is
//!   refused;
//! - [`details_doc`], [`spec_doc`], [`sort_reports`]: report metadata;
//! - [`vuln_rows`], [`license_rows`], [`cve_rows`], [`violation_matches`]:
//!   the rows a report produces, and their per-version shapes (the
//!   operational-risk and violation rows are in
//!   [`crate::compat::xray::report_rows`]);
//! - [`export_zip`]: the `json|csv|pdf` export, with a minimal PDF writer.

use std::io::Write;
use std::str::FromStr;

use axum::http::StatusCode;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::{json, Map, Value};

use crate::compat::error::XrayError;
use crate::compat::scan::view::{ComponentView, IssueView};
use crate::compat::xray::summary::{license_full_name, license_urls};
use crate::util::glob::glob_match;

/// The `pdf_export_limit` report details carry.
pub const PDF_EXPORT_LIMIT: u32 = 1000;
/// The `api_version` of reports created through this API.
pub const API_VERSION: u32 = 2;

pub const UNKNOWN_REPORT: &str = "Unknown report";
pub const NO_SUCH_ID: &str = "report id does not exist";
pub const NOT_FOUND: &str = "Report not found";
pub const UNSUPPORTED_EXPORT: &str = "Unsupported export format.";
pub const DELETED: &str = "report deleted successfully";
pub const ABORTED: &str = "report aborted successfully";
pub const BAD_ORDER_BY: &str = "order by parameter is invalid";

/// The row fields a CVE-search read may order by.
pub const CVE_ROW_FIELDS: [&str; 17] = [
    "vulnerable_component",
    "impacted_artifact",
    "path",
    "fixed_versions",
    "artifact_scan_time",
    "package_type",
    "issue_id",
    "severity",
    "cvss_v2_score",
    "cvss_v2_vector",
    "cvss_v3_score",
    "cvss_v3_vector",
    "provider",
    "published",
    "summary",
    "description",
    "references",
];

/// The resource kinds a report can be scoped to.
pub const RESOURCE_KINDS: [&str; 5] = [
    "repositories",
    "builds",
    "release_bundles",
    "release_bundles_v2",
    "projects",
];

/// The report kinds, named by their route segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Vulnerabilities,
    Licenses,
    OperationalRisks,
    Violations,
    CveSearch,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Vulnerabilities,
        Kind::Licenses,
        Kind::OperationalRisks,
        Kind::Violations,
        Kind::CveSearch,
    ];

    /// The route segment (and stored kind).
    pub fn segment(self) -> &'static str {
        match self {
            Kind::Vulnerabilities => "vulnerabilities",
            Kind::Licenses => "licenses",
            Kind::OperationalRisks => "operationalRisks",
            Kind::Violations => "violations",
            Kind::CveSearch => "cveSearch",
        }
    }

    pub fn from_segment(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.segment() == s)
    }

    /// The `report_type` of the details.
    pub fn report_type(self) -> &'static str {
        match self {
            Kind::Vulnerabilities => "vulnerability",
            Kind::Licenses => "license",
            Kind::OperationalRisks => "operational_risk",
            Kind::Violations => "violation",
            Kind::CveSearch => "cve_search",
        }
    }
}

/// `400 Request payload is invalid as <msg>`.
pub fn invalid(msg: impl std::fmt::Display) -> XrayError {
    XrayError::new(
        StatusCode::BAD_REQUEST,
        format!("Request payload is invalid as {msg}"),
    )
}

/// A report name: non-empty, alphanumerics, `-`, `_` and `.` only.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Whether a JSON value carries anything (not null, not an empty list or
/// object, not an empty string).
fn present(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn non_empty_list(obj: &Map<String, Value>, key: &str) -> bool {
    obj.get(key)
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
}

/// A `CVE-YYYY-NNNN` id.
pub fn valid_cve(cve: &str) -> bool {
    let mut parts = cve.split('-');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some("CVE"), Some(y), Some(n), None)
            if y.len() == 4 && y.chars().all(|c| c.is_ascii_digit())
                && n.len() >= 4 && n.chars().all(|c| c.is_ascii_digit())
    )
}

/// The `builds_with_repos[]` items as the original reads them:
/// `{build, repo, project}` (missing keys read as `""`).
pub fn normalize_builds_with_repos(items: &[Value]) -> Vec<Value> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    items
        .iter()
        .map(
            |v| json!({ "build": s(v, "build"), "repo": s(v, "repo"), "project": s(v, "project") }),
        )
        .collect()
}

/// The `(build, versions)` pairs of `builds_with_repos[]` items that list
/// versions; the caller checks them against the stored build runs.
pub fn listed_versions(request: &Map<String, Value>) -> Vec<(String, Vec<String>)> {
    request
        .get("resources")
        .and_then(|r| r.get("builds"))
        .and_then(|b| b.get("builds_with_repos"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| {
                    let versions: Vec<String> = v
                        .get("versions")
                        .and_then(Value::as_array)?
                        .iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect();
                    let build = v.get("build").and_then(Value::as_str).unwrap_or("");
                    (!versions.is_empty()).then(|| (build.to_string(), versions))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `404` of build versions that do not exist.
pub fn versions_not_found(build: &str, missing: &[String]) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!(
            "Version(s) {} not found for build {build} in repo builds",
            missing.join(",")
        ),
    )
}

fn validate_resources(resources: &mut Map<String, Value>) -> Result<(), XrayError> {
    let kinds: Vec<&str> = RESOURCE_KINDS
        .into_iter()
        .filter(|k| resources.get(*k).is_some_and(present))
        .collect();
    match kinds.len() {
        0 => return Err(invalid("resources cannot be empty")),
        1 => {}
        _ => return Err(invalid("only one resource per report is allowed")),
    }
    if let Some(Value::Object(b)) = resources.get_mut("builds") {
        let names = non_empty_list(b, "names");
        let patterns =
            non_empty_list(b, "include_patterns") || non_empty_list(b, "exclude_patterns");
        if names && patterns {
            return Err(invalid(
                "cannot use build name and patterns, must to choose only one",
            ));
        }
        if let Some(items) = b
            .get("builds_with_repos")
            .and_then(Value::as_array)
            .cloned()
        {
            let latest = b.get("number_of_latest_versions").and_then(Value::as_i64);
            if !items.is_empty() && latest.unwrap_or(0) < 1 {
                return Err(invalid("num of last version must be higher than 1"));
            }
            b.insert(
                "builds_with_repos".into(),
                Value::Array(normalize_builds_with_repos(&items)),
            );
        }
    }
    if let Some(p) = resources.get("projects").and_then(Value::as_object) {
        if !non_empty_list(p, "names") && !non_empty_list(p, "include_key_patterns") {
            return Err(invalid("must fill project keys or key patterns"));
        }
    }
    Ok(())
}

fn validate_filters(kind: Kind, filters: Option<&Value>) -> Result<(), XrayError> {
    let Some(f) = filters.and_then(Value::as_object) else {
        return Ok(());
    };
    if kind == Kind::Violations {
        if let Some(t) = f.get("type").and_then(Value::as_str) {
            if !matches!(t, "security" | "license" | "operational_risk") {
                return Err(invalid(format!("type {t} is invalid")));
            }
        }
        if let Some(s) = f.get("violation_status").and_then(Value::as_str) {
            if !matches!(s, "active" | "ignored") {
                return Err(invalid(
                    "violation_status is invalid, options are active/ignored",
                ));
            }
        }
    }
    Ok(())
}

/// Checks a report request and answers the request as stored (and echoed).
pub fn validate(kind: Kind, mut body: Map<String, Value>) -> Result<Map<String, Value>, XrayError> {
    if body
        .get("notify")
        .is_some_and(|n| !n.is_object() && !n.is_null())
    {
        return Err(XrayError::new(
            StatusCode::BAD_REQUEST,
            crate::compat::xray::wire::PARSE_REQUEST,
        ));
    }
    let name = body.get("name").and_then(Value::as_str).unwrap_or("");
    if !valid_name(name) {
        return Err(invalid(format!(
            "report name {name} is invalid, only alphanumeric characters, hyphens, underscores and dots are allowed"
        )));
    }
    match body.get_mut("resources") {
        Some(Value::Object(r)) => validate_resources(r)?,
        _ => return Err(invalid("resources cannot be empty")),
    }
    validate_filters(kind, body.get("filters"))?;
    if kind == Kind::CveSearch {
        let cve = body.get("cve").and_then(Value::as_str).unwrap_or("");
        if !valid_cve(cve) {
            return Err(invalid("cve ID does not match required pattern"));
        }
    }
    if let Some(c) = body.get("cron_schedule").and_then(Value::as_str) {
        if !c.trim().is_empty() {
            schedule_check(c, Utc::now())?;
        }
    }
    Ok(body)
}

/// The firings of a five-field cron schedule are at least 24 hours apart
/// (checked over a year of firings from `from`, in UTC).
pub fn schedule_check(cron: &str, from: DateTime<Utc>) -> Result<(), XrayError> {
    let fields = cron.split_whitespace().count();
    let expr = if fields == 5 {
        format!("0 {cron}")
    } else {
        cron.to_string()
    };
    let schedule = cron::Schedule::from_str(&expr)
        .map_err(|_| invalid(format!("schedule {cron} is invalid")))?;
    let horizon = from + Duration::days(366);
    let mut last: Option<DateTime<Utc>> = None;
    for t in schedule.after(&from).take(2000) {
        if t > horizon {
            break;
        }
        if let Some(prev) = last {
            if t - prev < Duration::hours(24) {
                return Err(invalid(format!(
                    "schedule {cron} runs more than once in a 24-hour period"
                )));
            }
        }
        last = Some(t);
    }
    Ok(())
}

/// One stored report, as the readers see it.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub id: i64,
    pub kind: Kind,
    pub name: String,
    pub request: Value,
    pub status: String,
    pub total_artifacts: i64,
    pub processed_artifacts: i64,
    pub number_of_rows: i64,
    pub author: String,
    pub aborting_user: Option<String>,
    pub error: Option<String>,
    pub start_time: DateTime<Utc>,
    pub end_time: Option<DateTime<Utc>>,
}

/// `0..=100`: `100` once completed.
pub fn progress(r: &Report) -> i64 {
    if r.status == "completed" {
        return 100;
    }
    if r.total_artifacts <= 0 {
        return 0;
    }
    (r.processed_artifacts * 100 / r.total_artifacts).clamp(0, 100)
}

pub(crate) fn ts(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// `GET /reports/<id>` and the list entries.
pub fn details_doc(r: &Report) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(r.id));
    m.insert("name".into(), json!(r.name));
    m.insert("report_type".into(), json!(r.kind.report_type()));
    m.insert("status".into(), json!(r.status));
    m.insert("total_artifacts".into(), json!(r.total_artifacts));
    m.insert(
        "num_of_processed_artifacts".into(),
        json!(r.processed_artifacts),
    );
    m.insert("progress".into(), json!(progress(r)));
    m.insert("number_of_rows".into(), json!(r.number_of_rows));
    m.insert("start_time".into(), json!(ts(&r.start_time)));
    m.insert(
        "end_time".into(),
        json!(r.end_time.as_ref().map(ts).unwrap_or_default()),
    );
    m.insert("author".into(), json!(r.author));
    m.insert(
        "resources".into(),
        r.request.get("resources").cloned().unwrap_or(json!({})),
    );
    m.insert("pdf_export_limit".into(), json!(PDF_EXPORT_LIMIT));
    m.insert("api_version".into(), json!(API_VERSION));
    for k in ["cron_schedule", "cron_schedule_timezone"] {
        if let Some(v) = r.request.get(k).filter(|v| !v.is_null()) {
            m.insert(k.into(), v.clone());
        }
    }
    if r.kind == Kind::CveSearch {
        m.insert(
            "cve".into(),
            r.request.get("cve").cloned().unwrap_or(json!("")),
        );
    }
    if r.status == "aborted" {
        m.insert(
            "aborting_user".into(),
            json!(r.aborting_user.clone().unwrap_or_default()),
        );
    }
    if r.status == "failed" {
        m.insert("error".into(), json!(r.error.clone().unwrap_or_default()));
    }
    Value::Object(m)
}

/// `GET /reports/<kind>/spec/<id>`: the stored request.
pub fn spec_doc(request: &Value) -> Value {
    let mut m = Map::new();
    for k in ["name", "resources", "filters"] {
        if let Some(v) = request.get(k) {
            m.insert(k.into(), v.clone());
        }
    }
    for k in ["cron_schedule", "cron_schedule_timezone", "cve"] {
        if let Some(v) = request.get(k).filter(|v| !v.is_null()) {
            m.insert(k.into(), v.clone());
        }
    }
    m.insert("api_version".into(), json!(API_VERSION));
    m.insert("applicability_enabled".into(), json!(false));
    let emails = request
        .get("notify")
        .and_then(|n| n.get("emails"))
        .cloned()
        .unwrap_or(Value::Null);
    m.insert("notify".into(), json!({ "emails": emails }));
    Value::Object(m)
}

/// Orders report entries by `order_by` (`name`, `id`, `status`,
/// `report_type`, `start_time`, `author`; anything else orders by id).
pub fn sort_reports(entries: &mut [Value], order_by: &str, descending: bool) {
    let key = match order_by {
        "name" | "status" | "report_type" | "start_time" | "author" | "end_time" => order_by,
        _ => "id",
    };
    entries.sort_by(|a, b| {
        let ord = match (a.get(key), b.get(key)) {
            (Some(Value::Number(x)), Some(Value::Number(y))) => x
                .as_f64()
                .partial_cmp(&y.as_f64())
                .unwrap_or(std::cmp::Ordering::Equal),
            (x, y) => value_text(x).cmp(&value_text(y)),
        };
        let ord = ord.then_with(|| {
            a["id"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&b["id"].as_i64().unwrap_or(0))
        });
        if descending {
            ord.reverse()
        } else {
            ord
        }
    });
}

fn value_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// The artifact a row locates its finding in.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactCtx {
    pub repo_key: String,
    pub path: String,
    pub scanned_at: Option<DateTime<Utc>>,
    pub project_keys: Vec<String>,
}

impl ArtifactCtx {
    /// `<repo>/<path>`.
    pub fn location(&self) -> String {
        format!("{}/{}", self.repo_key, self.path)
    }

    pub(crate) fn scan_time(&self) -> String {
        self.scanned_at.as_ref().map(ts).unwrap_or_default()
    }
}

/// The artifact a component belongs to, as reports name it: the root
/// component's id, else the file name.
pub fn impacted_artifact(a: &ArtifactCtx, comps: &[ComponentView]) -> String {
    comps
        .iter()
        .find(|c| c.is_root)
        .map(|c| c.component_id.clone())
        .unwrap_or_else(|| a.path.rsplit('/').next().unwrap_or(&a.path).to_string())
}

pub(crate) fn impact_path(
    a: &ArtifactCtx,
    comps: &[ComponentView],
    component: &str,
) -> Vec<String> {
    let base = a.location();
    match comps.iter().find(|c| c.component_id == component) {
        Some(c) if !c.is_root => vec![format!(
            "{base}/{}",
            c.path.as_deref().unwrap_or(&c.short_id)
        )],
        _ => vec![base],
    }
}

pub(crate) fn package_type(comps: &[ComponentView], component: &str) -> String {
    comps
        .iter()
        .find(|c| c.component_id == component)
        .map(|c| c.pkg_type.to_ascii_lowercase())
        .or_else(|| component.split("://").next().map(str::to_string))
        .unwrap_or_default()
}

/// The `cves[]` of a report row: one entry per CVE (one entry without a
/// CVE id when the issue has none), the scores of the issue.
pub fn row_cves(issue: &IssueView) -> Vec<Value> {
    let mut ids = issue.cves();
    if ids.is_empty() {
        ids.push(String::new());
    }
    ids.into_iter()
        .map(|cve| {
            let mut m = Map::new();
            m.insert("cve".into(), json!(cve));
            if let Some(v) = &issue.cvss_v2_vector {
                m.insert("cvss_v2_score".into(), json!(issue.cvss_v2_score));
                m.insert(
                    "cvss_v2_vector".into(),
                    json!(crate::compat::scan::cvss::v2_vector(v)),
                );
            }
            if let Some(v) = &issue.cvss_v3_vector {
                m.insert("cvss_v3_score".into(), json!(issue.cvss_v3_score));
                m.insert("cvss_v3_vector".into(), json!(v));
            }
            if let Some(v) = &issue.cvss_v4_vector {
                m.insert("cvss_v4_vector".into(), json!(v));
            }
            Value::Object(m)
        })
        .collect()
}

pub(crate) fn summary_of(issue: &IssueView) -> String {
    if issue.summary.is_empty() {
        issue.issue_key.clone()
    } else {
        issue.summary.clone()
    }
}

/// The vulnerability rows of one artifact: one per issue and hit
/// component, in the stored (v1) form plus `cwe` (read by v2).
pub fn vuln_rows(a: &ArtifactCtx, issues: &[IssueView], comps: &[ComponentView]) -> Vec<Value> {
    let artifact = impacted_artifact(a, comps);
    let mut out = Vec::new();
    for issue in issues.iter().filter(|i| i.issue_type == "security") {
        for comp in &issue.components {
            let mut m = Map::new();
            m.insert("cves".into(), json!(row_cves(issue)));
            m.insert("cwe".into(), json!(issue.cwe));
            m.insert("severity".into(), json!(issue.severity));
            m.insert("vulnerable_component".into(), json!(comp));
            m.insert("impacted_artifact".into(), json!(artifact));
            m.insert("path".into(), json!(a.location()));
            m.insert("package_type".into(), json!(package_type(comps, comp)));
            m.insert("impact_path".into(), json!(impact_path(a, comps, comp)));
            m.insert("fixed_versions".into(), json!(issue.fixed_versions));
            m.insert("issue_id".into(), json!(issue.issue_id));
            m.insert("project_keys".into(), json!(a.project_keys));
            m.insert(
                "published".into(),
                json!(issue.published.as_ref().map(ts).unwrap_or_default()),
            );
            m.insert("artifact_scan_time".into(), json!(a.scan_time()));
            m.insert("summary".into(), json!(summary_of(issue)));
            if issue.cvss_v2_score.is_some() {
                m.insert("cvss2_max_score".into(), json!(issue.cvss_v2_score));
            }
            m.insert(
                "cvss3_max_score".into(),
                json!(issue.cvss_v3_score.unwrap_or(0.0)),
            );
            m.insert("applicability".into(), Value::Null);
            m.insert("applicability_result".into(), Value::Null);
            out.push(Value::Object(m));
        }
    }
    out
}

/// A stored vulnerability row in the v1 form.
pub fn vuln_v1(row: &Value) -> Value {
    let mut m = row.as_object().cloned().unwrap_or_default();
    m.remove("cwe");
    Value::Object(m)
}

/// A stored vulnerability row in the v2 form: the plural locators, no
/// singular forms and no `summary`.
pub fn vuln_v2(row: &Value) -> Value {
    let mut m = row.as_object().cloned().unwrap_or_default();
    for (one, many) in [
        ("impacted_artifact", "impacted_artifacts"),
        ("vulnerable_component", "vulnerable_components"),
        ("path", "paths"),
    ] {
        let v = m.remove(one).unwrap_or(Value::Null);
        m.insert(
            many.into(),
            if v.is_null() { json!([]) } else { json!([v]) },
        );
    }
    m.remove("summary");
    Value::Object(m)
}

/// The licence rows of one artifact: one per component and licence.
pub fn license_rows(a: &ArtifactCtx, comps: &[ComponentView]) -> Vec<Value> {
    let artifact = impacted_artifact(a, comps);
    let mut out = Vec::new();
    for c in comps {
        for key in &c.licenses {
            let mut m = Map::new();
            m.insert("license_key".into(), json!(key));
            m.insert("license_name".into(), json!(license_full_name(key)));
            m.insert("component".into(), json!(c.component_id));
            m.insert("artifact".into(), json!(artifact));
            m.insert(
                "impact_path".into(),
                json!(impact_path(a, comps, &c.component_id)),
            );
            m.insert("path".into(), json!(a.location()));
            m.insert(
                "unknown".into(),
                json!(key == crate::compat::scan::findings::UNKNOWN_LICENSE),
            );
            m.insert("unrecognized".into(), json!(false));
            m.insert("custom".into(), json!(false));
            m.insert("artifact_scan_time".into(), json!(a.scan_time()));
            m.insert(
                "package_type".into(),
                json!(c.pkg_type.to_ascii_lowercase()),
            );
            m.insert("references".into(), json!(license_urls(key)));
            if !a.project_keys.is_empty() {
                m.insert("project_keys".into(), json!(a.project_keys));
            }
            out.push(Value::Object(m));
        }
    }
    out
}

/// The CVE-search rows of one artifact: the hits of issues carrying `cve`.
pub fn cve_rows(
    a: &ArtifactCtx,
    issues: &[IssueView],
    comps: &[ComponentView],
    cve: &str,
) -> Vec<Value> {
    let artifact = impacted_artifact(a, comps);
    let mut out = Vec::new();
    for issue in issues
        .iter()
        .filter(|i| i.cves().iter().any(|c| c.eq_ignore_ascii_case(cve)))
    {
        for comp in &issue.components {
            out.push(json!({
                "vulnerable_component": comp,
                "impacted_artifact": artifact,
                "path": a.location(),
                "fixed_versions": issue.fixed_versions,
                "artifact_scan_time": a.scan_time(),
                "package_type": package_type(comps, comp),
                "issue_id": issue.issue_id,
                "severity": issue.severity,
                "cvss_v2_score": issue.cvss_v2_score,
                "cvss_v2_vector": issue.cvss_v2_vector.as_deref().map(crate::compat::scan::cvss::v2_vector),
                "cvss_v3_score": issue.cvss_v3_score,
                "cvss_v3_vector": issue.cvss_v3_vector,
                "provider": issue.provider,
                "published": issue.published.as_ref().map(ts).unwrap_or_default(),
                "summary": summary_of(issue),
                "description": issue.description,
                "references": [],
            }));
        }
    }
    out
}

pub(crate) fn str_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn glob_ci(pattern: &str, text: &str) -> bool {
    glob_match(&pattern.to_ascii_lowercase(), &text.to_ascii_lowercase())
}

/// Whether a violation row passes a violations report's `filters`.
pub fn violation_matches(row: &Value, filters: &Value) -> bool {
    let get = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("");
    if let Some(status) = filters.get("violation_status").and_then(Value::as_str) {
        if get("status") != status {
            return false;
        }
    }
    if let Some(t) = filters.get("type").and_then(Value::as_str) {
        if get("type") != t {
            return false;
        }
    }
    let sev = str_list(filters.get("severities"));
    if !sev.is_empty() && !sev.iter().any(|s| s.eq_ignore_ascii_case(get("severity"))) {
        return false;
    }
    let watches = str_list(filters.get("watch_names"));
    if !watches.is_empty() && !watches.iter().any(|w| w == get("watch_name")) {
        return false;
    }
    let patterns = str_list(filters.get("watch_patterns"));
    if !patterns.is_empty() && !patterns.iter().any(|p| glob_ci(p, get("watch_name"))) {
        return false;
    }
    let policies = str_list(filters.get("policy_names"));
    let have = str_list(row.get("policy_names"));
    if !policies.is_empty() && !policies.iter().any(|p| have.contains(p)) {
        return false;
    }
    let licenses = str_list(
        filters
            .get("license_filters")
            .and_then(|l| l.get("license_names")),
    );
    if !licenses.is_empty()
        && !licenses
            .iter()
            .any(|l| l.eq_ignore_ascii_case(get("license_key")))
    {
        return false;
    }
    for (key, field) in [
        ("component", "vulnerable_component"),
        ("artifact", "impacted_artifact"),
    ] {
        if let Some(p) = filters.get(key).and_then(Value::as_str) {
            if !glob_ci(p, get(field)) {
                return false;
            }
        }
    }
    if let Some(sf) = filters.get("security_filters") {
        if let Some(id) = sf.get("issue_id").and_then(Value::as_str) {
            if get("issue_id") != id {
                return false;
            }
        }
        if let Some(cve) = sf.get("cve").and_then(Value::as_str) {
            let cves = str_list(row.get("cve_ids"));
            if !cves.iter().any(|c| c.eq_ignore_ascii_case(cve)) {
                return false;
            }
        }
    }
    true
}

/// Sorts rows by a row field (`severity` ranks Critical first ascending
/// reversed), keeping the stored order for ties.
pub fn sort_rows(rows: &mut [Value], order_by: &str, descending: bool) {
    rows.sort_by(|a, b| {
        let ord = if order_by == "severity" {
            let r = |v: &Value| {
                crate::compat::scan::findings::severity_rank(
                    v.get("severity").and_then(Value::as_str).unwrap_or(""),
                )
            };
            r(b).cmp(&r(a))
        } else {
            value_text(a.get(order_by)).cmp(&value_text(b.get(order_by)))
        };
        if descending {
            ord.reverse()
        } else {
            ord
        }
    });
}

/// `vulnerabilitiesFiltersCount`: value counts of the filterable fields.
pub fn filters_count(rows: &[Value]) -> Value {
    let fields = [
        "severity",
        "package_type",
        "vulnerable_component",
        "impacted_artifact",
    ];
    Value::Array(
        fields
            .iter()
            .map(|f| {
                let mut counts: Vec<(String, u64)> = Vec::new();
                for r in rows {
                    let v = value_text(r.get(*f));
                    match counts.iter_mut().find(|(k, _)| *k == v) {
                        Some((_, n)) => *n += 1,
                        None => counts.push((v, 1)),
                    }
                }
                json!({
                    "field_name": f,
                    "counts": counts.into_iter().map(|(k, n)| json!({ "value": k, "count": n })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

/// The export formats.
pub fn export_format(f: &str) -> Option<&'static str> {
    match f.to_ascii_lowercase().as_str() {
        "json" => Some("json"),
        "csv" => Some("csv"),
        "pdf" => Some("pdf"),
        _ => None,
    }
}

fn cell(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Array(a) => a.iter().map(cell).collect::<Vec<_>>().join(";"),
        Value::Object(o) => o
            .get("cve")
            .map(cell)
            .unwrap_or_else(|| Value::Object(o.clone()).to_string()),
        other => other.to_string(),
    }
}

/// The columns of rows: the keys of the first row, then any new ones.
pub fn columns(rows: &[Value]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in rows {
        for k in r.as_object().map(|m| m.keys()).into_iter().flatten() {
            if !out.contains(k) {
                out.push(k.clone());
            }
        }
    }
    out
}

/// The rows as CSV (RFC 4180 quoting).
pub fn to_csv(rows: &[Value]) -> String {
    let cols = columns(rows);
    let quote = |s: &str| {
        if s.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    };
    let mut out = cols.iter().map(|c| quote(c)).collect::<Vec<_>>().join(",");
    out.push_str("\r\n");
    for r in rows {
        let line: Vec<String> = cols
            .iter()
            .map(|c| quote(&cell(r.get(c).unwrap_or(&Value::Null))))
            .collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

fn pdf_text(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c
            } else {
                '?'
            }
        })
        .collect::<String>()
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

/// A minimal PDF (Helvetica, one line per entry, 50 lines a page).
pub fn to_pdf(title: &str, lines: &[String]) -> Vec<u8> {
    let mut all: Vec<String> = vec![title.to_string(), String::new()];
    all.extend(lines.iter().map(|l| l.chars().take(150).collect()));
    let pages: Vec<&[String]> = all.chunks(50).collect();
    let n = pages.len();
    // Objects: 1 catalog, 2 pages, 3 font, then per page (page, content).
    let mut objects: Vec<String> = Vec::new();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {n} >>",
        kids.join(" ")
    ));
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    for (i, page) in pages.iter().enumerate() {
        let mut stream = String::from("BT /F1 8 Tf 36 806 Td 11 TL\n");
        for l in page.iter() {
            stream.push_str(&format!("({}) Tj T*\n", pdf_text(l)));
        }
        stream.push_str("ET");
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
            5 + 2 * i
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        ));
    }
    let mut out: Vec<u8> = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// The export zip: one `<file_name>.<format>` entry.
pub fn export_zip(
    report_name: &str,
    rows: &[Value],
    format: &str,
    file_name: &str,
) -> std::io::Result<Vec<u8>> {
    let body: Vec<u8> = match format {
        "json" => serde_json::to_vec(&json!({ "total_rows": rows.len(), "rows": rows }))
            .map_err(std::io::Error::other)?,
        "csv" => to_csv(rows).into_bytes(),
        _ => {
            let lines: Vec<String> = to_csv(rows).lines().map(str::to_string).collect();
            to_pdf(report_name, &lines)
        }
    };
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(
        format!("{file_name}.{format}"),
        zip::write::SimpleFileOptions::default(),
    )
    .map_err(std::io::Error::other)?;
    zip.write_all(&body)?;
    Ok(zip.finish().map_err(std::io::Error::other)?.into_inner())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
