//! Violation search (plan task 4.2; REQ-SCAN-045, REQ-XRAY-POLICIES-050/022).
//!
//! `POST /xray/api/v1/violations` with
//! `{"filters":{watch_name?, violation_type?, min_severity?, cve_id?, issue_id?,
//! created_from?, created_until?, resources?:{artifacts:[{repo,path}]},
//! include_details?}, "pagination":{order_by?, direction?, limit?, offset?}}`
//! answers `{"total_violations":N,"violations":[...]}` over the rows
//! [`crate::compat::scan::evaluate`] stored in `compat_xr_violations`.
//!
//! One listed violation is one (watch, kind, issue, artifact); the stored
//! rows of several policies or rules on it are its `matched_policies`.
//! Ignored violations are left out (REQ-SCAN-058). `offset` is the 1-based
//! page number (`0` reads as the first page). Only artifacts in repositories
//! the caller can read are listed.
//!
//! `POST /xray/api/v2/violations` is the cursor-paged variant the original
//! keeps behind a system property: `404 POST /api/v2/violations is not
//! enabled`.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::{readable_repos_named, CompatUser};
use crate::compat::error::XrayError;
use crate::compat::scan::findings::severity_rank;
use crate::compat::scan::view::{self, IssueView};
use crate::compat::xray::binmgr::BIN_MGR_ID;
use crate::compat::xray::summary::{internal, license_full_name};
use crate::compat::xray::wire::{parse_object, BodyError};

/// The v2 route's answer on the original.
pub const V2_DISABLED: &str = "POST /api/v2/violations is not enabled";
/// Page size when the request names none.
pub const DEFAULT_LIMIT: usize = 25;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/violations", post(search))
        .route("/xray/api/v2/violations", post(v2_disabled))
}

// ---------------------------------------------------------------------------
// Request model
// ---------------------------------------------------------------------------

/// The search filters.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filters {
    pub watch_name: Option<String>,
    /// `security`, `license` or `operational_risk`.
    pub kind: Option<String>,
    /// Severity rank floor.
    pub min_rank: Option<u8>,
    pub cve_id: Option<String>,
    pub issue_id: Option<String>,
    pub created_from: Option<DateTime<Utc>>,
    pub created_until: Option<DateTime<Utc>>,
    /// `(repo, path)` pairs; empty means every artifact.
    pub artifacts: Vec<(String, String)>,
    pub include_details: bool,
}

/// Sort and page.
#[derive(Debug, Clone, PartialEq)]
pub struct Paging {
    pub order_by: String,
    pub descending: bool,
    pub limit: usize,
    /// 1-based page.
    pub page: usize,
}

impl Default for Paging {
    fn default() -> Self {
        Self {
            order_by: "created".into(),
            descending: false,
            limit: DEFAULT_LIMIT,
            page: 1,
        }
    }
}

fn text(m: &Map<String, Value>, key: &str) -> Option<String> {
    m.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn number(m: &Map<String, Value>, key: &str) -> Option<u64> {
    match m.get(key)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn time(m: &Map<String, Value>, key: &str) -> Option<DateTime<Utc>> {
    text(m, key)
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|t| t.with_timezone(&Utc))
}

/// The stored kind a `violation_type` names (any case; `None` for an
/// unknown type, which then matches nothing).
pub fn kind_of(violation_type: &str) -> Option<&'static str> {
    match violation_type
        .to_ascii_lowercase()
        .replace([' ', '-'], "_")
        .as_str()
    {
        "security" => Some("security"),
        "license" | "licence" => Some("license"),
        "operational_risk" | "operationalrisk" => Some("operational_risk"),
        _ => None,
    }
}

/// The wire `type` of a stored kind.
pub fn type_wire(kind: &str) -> &'static str {
    match kind {
        "license" => "License",
        "operational_risk" => "Operational_Risk",
        _ => "Security",
    }
}

/// The capitalised severity (`high` → `High`).
pub fn severity_wire(s: &str) -> String {
    let lower = s.trim().to_ascii_lowercase();
    let mut c = lower.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Binds the request body. `include_details` is read from `filters` and
/// from the top level.
pub fn parse_request(body: &Map<String, Value>) -> (Filters, Paging) {
    let empty = Map::new();
    let f = body
        .get("filters")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let p = body
        .get("pagination")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let details = |m: &Map<String, Value>| m.get("include_details").and_then(Value::as_bool);
    let mut filters = Filters {
        watch_name: text(f, "watch_name"),
        kind: None,
        min_rank: text(f, "min_severity").map(|s| severity_rank(&severity_wire(&s))),
        cve_id: text(f, "cve_id"),
        issue_id: text(f, "issue_id"),
        created_from: time(f, "created_from"),
        created_until: time(f, "created_until"),
        artifacts: Vec::new(),
        include_details: details(f).or_else(|| details(body)).unwrap_or(false),
    };
    if let Some(t) = text(f, "violation_type") {
        // An unknown type keeps a kind no row has.
        filters.kind = Some(kind_of(&t).unwrap_or("-").to_string());
    }
    if let Some(list) = f
        .get("resources")
        .and_then(|r| r.get("artifacts"))
        .and_then(Value::as_array)
    {
        for a in list.iter().filter_map(Value::as_object) {
            if let (Some(repo), Some(path)) = (text(a, "repo"), text(a, "path")) {
                filters
                    .artifacts
                    .push((repo, path.trim_matches('/').to_string()));
            }
        }
    }
    let mut paging = Paging::default();
    if let Some(o) = text(p, "order_by") {
        paging.order_by = o.to_ascii_lowercase();
    }
    paging.descending = text(p, "direction").is_some_and(|d| d.eq_ignore_ascii_case("desc"));
    if let Some(l) = number(p, "limit").filter(|l| *l > 0) {
        paging.limit = l as usize;
    }
    paging.page = number(p, "offset").unwrap_or(1).max(1) as usize;
    (filters, paging)
}

// ---------------------------------------------------------------------------
// Grouping and shaping
// ---------------------------------------------------------------------------

/// One stored violation row with its names.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct Row {
    pub id: Uuid,
    pub watch_id: Uuid,
    pub watch_name: String,
    pub policy_name: String,
    pub rule_name: String,
    pub kind: String,
    pub issue_id: String,
    pub artifact_id: Uuid,
    pub repo_key: String,
    pub path: String,
    pub components: Vec<String>,
    pub severity: String,
    pub is_blocking: bool,
    pub fail_build: bool,
    pub created_at: DateTime<Utc>,
    /// The ignore rule covering it at its last evaluation.
    pub ignore_rule_id: Option<Uuid>,
}

/// One policy/rule behind a listed violation.
#[derive(Debug, Clone, PartialEq)]
pub struct Matched {
    pub policy: String,
    pub rule: String,
    pub is_blocking: bool,
    pub fail_build: bool,
}

/// One listed violation.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub violation_id: Uuid,
    pub watch_name: String,
    pub kind: String,
    pub issue_id: String,
    pub artifact_id: Uuid,
    pub repo_key: String,
    pub path: String,
    pub components: Vec<String>,
    pub severity: String,
    pub created_at: DateTime<Utc>,
    pub matched: Vec<Matched>,
}

/// Folds rows into one violation per (watch, kind, issue, artifact): the
/// components are merged, the highest severity and the earliest creation
/// win, and the earliest row's id names it.
pub fn group(mut rows: Vec<Row>) -> Vec<Listed> {
    rows.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    let mut by_key: BTreeMap<(Uuid, String, String, Uuid), Listed> = BTreeMap::new();
    for r in rows {
        let key = (
            r.watch_id,
            r.kind.clone(),
            r.issue_id.clone(),
            r.artifact_id,
        );
        let l = by_key.entry(key).or_insert_with(|| Listed {
            violation_id: r.id,
            watch_name: r.watch_name.clone(),
            kind: r.kind.clone(),
            issue_id: r.issue_id.clone(),
            artifact_id: r.artifact_id,
            repo_key: r.repo_key.clone(),
            path: r.path.clone(),
            components: Vec::new(),
            severity: severity_wire(&r.severity),
            created_at: r.created_at,
            matched: Vec::new(),
        });
        let sev = severity_wire(&r.severity);
        if severity_rank(&sev) > severity_rank(&l.severity) {
            l.severity = sev;
        }
        for c in r.components {
            if !l.components.contains(&c) {
                l.components.push(c);
            }
        }
        let m = Matched {
            policy: r.policy_name,
            rule: r.rule_name,
            is_blocking: r.is_blocking,
            fail_build: r.fail_build,
        };
        if !l.matched.contains(&m) {
            l.matched.push(m);
        }
    }
    by_key
        .into_values()
        .map(|mut l| {
            l.components.sort();
            l
        })
        .collect()
}

/// Whether `l` passes the filters; `issue` is its security issue, if any.
pub fn keep(l: &Listed, issue: Option<&IssueView>, f: &Filters) -> bool {
    if f.kind.as_deref().is_some_and(|k| k != l.kind) {
        return false;
    }
    if f.min_rank.is_some_and(|r| severity_rank(&l.severity) < r) {
        return false;
    }
    if let Some(id) = &f.issue_id {
        if !l.issue_id.eq_ignore_ascii_case(id) {
            return false;
        }
    }
    if let Some(cve) = &f.cve_id {
        let hit = issue.is_some_and(|i| i.cves().iter().any(|c| c.eq_ignore_ascii_case(cve)));
        if !hit {
            return false;
        }
    }
    if f.created_from.is_some_and(|t| l.created_at < t)
        || f.created_until.is_some_and(|t| l.created_at > t)
    {
        return false;
    }
    if !f.artifacts.is_empty()
        && !f
            .artifacts
            .iter()
            .any(|(repo, path)| repo == &l.repo_key && path == &l.path)
    {
        return false;
    }
    true
}

/// Sorts by `order_by` (`created`, `severity`, `issue_id`, `type`,
/// `watch_name`; anything else is `created`), ties by violation id.
pub fn sort(list: &mut [Listed], p: &Paging) {
    list.sort_by(|a, b| {
        let primary = match p.order_by.as_str() {
            "severity" => severity_rank(&a.severity).cmp(&severity_rank(&b.severity)),
            "issue_id" => a.issue_id.cmp(&b.issue_id),
            "type" | "violation_type" => a.kind.cmp(&b.kind),
            "watch_name" | "watch" => a.watch_name.cmp(&b.watch_name),
            _ => a.created_at.cmp(&b.created_at),
        };
        let o = primary.then(a.violation_id.cmp(&b.violation_id));
        if p.descending {
            o.reverse()
        } else {
            o
        }
    });
}

/// The page `p` names of `list`.
pub fn page<'a>(list: &'a [Listed], p: &Paging) -> &'a [Listed] {
    let start = (p.page - 1).saturating_mul(p.limit).min(list.len());
    let end = start.saturating_add(p.limit).min(list.len());
    &list[start..end]
}

/// The `description` of a violation.
pub fn description(l: &Listed, issue: Option<&IssueView>) -> String {
    match l.kind.as_str() {
        "license" => license_full_name(&l.issue_id),
        "operational_risk" => format!("Operational risk violation on {}", l.issue_id),
        _ => match issue {
            Some(i) if !i.summary.is_empty() => i.summary.clone(),
            Some(i) if !i.description.is_empty() => i.description.clone(),
            Some(i) => i.issue_key.clone(),
            None => l.issue_id.clone(),
        },
    }
}

/// One `violations[]` entry; `details` adds `violation_id` and
/// `matched_policies`.
pub fn violation_doc(l: &Listed, issue: Option<&IssueView>, origin: &str, details: bool) -> Value {
    let mut m = Map::new();
    m.insert("description".into(), json!(description(l, issue)));
    m.insert("severity".into(), json!(l.severity));
    m.insert("type".into(), json!(type_wire(&l.kind)));
    m.insert("infected_components".into(), json!(l.components));
    m.insert(
        "created".into(),
        json!(l.created_at.to_rfc3339_opts(SecondsFormat::Secs, true)),
    );
    m.insert("watch_name".into(), json!(l.watch_name));
    m.insert("issue_id".into(), json!(l.issue_id));
    m.insert(
        "violation_details_url".into(),
        json!(format!(
            "{origin}/ui/watchesNew/edit/{}?activeTab=violations",
            urlencoding::encode(&l.watch_name)
        )),
    );
    m.insert(
        "impacted_artifacts".into(),
        json!([format!("{BIN_MGR_ID}/{}/{}", l.repo_key, l.path)]),
    );
    let fixes: Vec<String> = issue.map(|i| i.fixed_versions.clone()).unwrap_or_default();
    m.insert("fix_versions".into(), json!(fixes));
    if let Some(i) = issue {
        let cves: Vec<Value> = i.cves().into_iter().map(|c| json!({ "cve": c })).collect();
        if !cves.is_empty() {
            m.insert("cves".into(), Value::Array(cves));
        }
    }
    if details {
        m.insert("violation_id".into(), json!(l.violation_id.to_string()));
        m.insert(
            "matched_policies".into(),
            Value::Array(
                l.matched
                    .iter()
                    .map(|p| {
                        json!({
                            "policy": p.policy,
                            "rule": p.rule,
                            "is_blocking": p.is_blocking,
                            "fail_build": p.fail_build,
                            "is_ignored": false,
                        })
                    })
                    .collect(),
            ),
        );
    }
    Value::Object(m)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// The violation rows of live artifacts, optionally of one watch: the
/// ignored ones when `ignored`, else the others.
pub async fn load(
    db: &arsenal_store::StorePool,
    watch_name: Option<&str>,
    ignored: bool,
) -> arsenal_store::Result<Vec<Row>> {
    arsenal_store::query_as(
        "SELECT v.id, v.watch_id, w.name AS watch_name, p.name AS policy_name, v.rule_name, \
         v.kind, v.issue_id, v.artifact_id, r.key AS repo_key, a.path, v.components, \
         v.severity, v.is_blocking, v.fail_build, v.created_at, v.ignore_rule_id \
         FROM compat_xr_violations v \
         JOIN compat_xr_watches w ON w.id = v.watch_id \
         JOIN compat_xr_policies p ON p.id = v.policy_id \
         JOIN artifacts a ON a.id = v.artifact_id AND a.is_deleted = false \
         JOIN repositories r ON r.id = a.repository_id \
         WHERE (v.ignore_rule_id IS NOT NULL) = $2 AND ($1::text IS NULL OR w.name = $1)",
    )
    .bind(watch_name)
    .bind(ignored)
    .fetch_all(db)
    .await
}

/// The rows of repositories the caller can read.
pub async fn readable_rows(
    state: &SharedState,
    auth: &crate::api::middleware::auth::AuthExtension,
    rows: Vec<Row>,
) -> Result<Vec<Row>, XrayError> {
    let keys: Vec<String> = rows
        .iter()
        .map(|r| r.repo_key.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let readable: HashSet<String> = readable_repos_named(state, Some(auth), &keys)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|(_, k)| k)
        .collect();
    Ok(rows
        .into_iter()
        .filter(|r| readable.contains(&r.repo_key))
        .collect())
}

/// The security issues of the rows' artifacts, by (artifact, issue id).
pub async fn security_issues(
    db: &arsenal_store::StorePool,
    rows: &[Row],
) -> Result<HashMap<(Uuid, String), IssueView>, XrayError> {
    let mut issues = HashMap::new();
    let with_security: HashSet<Uuid> = rows
        .iter()
        .filter(|r| r.kind == "security")
        .map(|r| r.artifact_id)
        .collect();
    for a in with_security {
        for i in view::issues(db, a).await.map_err(internal)? {
            issues.insert((a, i.issue_id.clone()), i);
        }
    }
    Ok(issues)
}

/// The security issue of `l`, if any.
pub fn issue_of<'a>(
    issues: &'a HashMap<(Uuid, String), IssueView>,
    l: &Listed,
) -> Option<&'a IssueView> {
    (l.kind == "security")
        .then(|| issues.get(&(l.artifact_id, l.issue_id.clone())))
        .flatten()
}

async fn search(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let run = async {
        let body = if body.iter().all(u8::is_ascii_whitespace) {
            Map::new()
        } else {
            parse_object(&body, BodyError::Json)?
        };
        let (filters, paging) = parse_request(&body);
        let rows = load(&state.db, filters.watch_name.as_deref(), false)
            .await
            .map_err(internal)?;
        let rows = readable_rows(&state, &auth, rows).await?;
        let issues = security_issues(&state.db, &rows).await?;
        let issue_of = |l: &Listed| issue_of(&issues, l);
        let mut list: Vec<Listed> = group(rows)
            .into_iter()
            .filter(|l| keep(l, issue_of(l), &filters))
            .collect();
        sort(&mut list, &paging);
        let origin = crate::compat::events::build::origin(&headers, &uri);
        let docs: Vec<Value> = page(&list, &paging)
            .iter()
            .map(|l| violation_doc(l, issue_of(l), &origin, filters.include_details))
            .collect();
        Ok::<_, XrayError>(
            Json(json!({ "total_violations": list.len(), "violations": docs })).into_response(),
        )
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn v2_disabled(CompatUser(_auth): CompatUser) -> Response {
    XrayError::new(StatusCode::NOT_FOUND, V2_DISABLED).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
