//! Ignore rules (plan task 4.4; REQ-SCAN-055/056,
//! REQ-XRAY-POLICIES-020/021/022/066/067, the listing part of 071).
//!
//! - `POST /xray/api/v1/ignore_rules` creates a rule (`201 {"info":
//!   "Successfully added Ignore rule with id: <uuid>"}`), validated and
//!   normalised by [`super::ignore_model`]; `GET` lists the live rules with
//!   query filters; `GET|DELETE /ignore_rules/<id>` read and soft-delete one
//!   (`deleted_by`/`deleted_at`; never-existed → `404`, already deleted →
//!   `204`); `POST /ignore_rules/delete {"ids":[..]}` soft-deletes in bulk.
//! - Every change marks policies changed, so the worker re-evaluates and
//!   stores the covering rule on each violation (`ignore_rule_id`) on its
//!   next round (REQ-XRAY-POLICIES-078: no synchronous rewrite).
//! - `GET /violations/ignored/<watch>` and `POST /violations/ignored` list
//!   the violations ignore rules cover. The POST selects rules first: every
//!   selector kind (AND) must hit the rule's own filters or one of its
//!   violations (any value, OR), then all violations of the selected rules
//!   are listed (REQ-XRAY-POLICIES-083).
//! - The retired `POST /violations/ignore|restore` answer `404 Endpoint has
//!   been deprecated`.

use std::collections::{HashMap, HashSet};

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::scan::evaluate::{self, name_version};
use crate::compat::scan::view::IssueView;
use crate::compat::xray::audit;
use crate::compat::xray::ignore_model::{
    self as model, created_info, not_found, parse_rule, StoredRule, BULK_NOT_FOUND, DEPRECATED,
    VALIDATION,
};
use crate::compat::xray::projects::{db_error, project_exists};
use crate::compat::xray::violations::{
    self as viol, group, issue_of, readable_rows, security_issues, violation_doc, Listed, Row,
};
use crate::compat::xray::wire::{info, parse_object, BodyError, XrayAdmin};

/// An unknown watch or a bad page parameter on the ignored listing.
pub const INVALID_PARAM: &str = "invalid param";
/// Page size of `POST /violations/ignored` when the query names none.
pub const DEFAULT_LIMIT: usize = 100;

type XResult<T> = Result<T, XrayError>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/ignore_rules", get(list).post(create))
        .route("/xray/api/v1/ignore_rules/delete", post(bulk_delete))
        .route(
            "/xray/api/v1/ignore_rules/{id}",
            get(read_one).delete(delete_one),
        )
        .route("/xray/api/v1/violations/ignore", post(deprecated))
        .route("/xray/api/v1/violations/restore", post(deprecated))
        .route("/xray/api/v1/violations/ignored", post(ignored_search))
        .route(
            "/xray/api/v1/violations/ignored/{watch}",
            get(ignored_of_watch),
        )
}

fn run(r: XResult<Response>) -> Response {
    r.unwrap_or_else(IntoResponse::into_response)
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

/// The rules not deleted, for evaluation and listing.
pub async fn live(db: &StorePool) -> arsenal_store::Result<Vec<StoredRule>> {
    arsenal_store::query_as(
        "SELECT id, author, notes, filters, expires_at, expires_raw, created_at, deleted_by, deleted_at \
         FROM compat_xr_ignore_rules WHERE deleted_at IS NULL",
    )
    .fetch_all(db)
    .await
}

async fn find(db: &StorePool, id: Uuid) -> arsenal_store::Result<Option<StoredRule>> {
    arsenal_store::query_as(
        "SELECT id, author, notes, filters, expires_at, expires_raw, created_at, deleted_by, deleted_at \
         FROM compat_xr_ignore_rules WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

async fn by_ids(db: &StorePool, ids: &[Uuid]) -> arsenal_store::Result<Vec<StoredRule>> {
    arsenal_store::query_as(
        "SELECT id, author, notes, filters, expires_at, expires_raw, created_at, deleted_by, deleted_at \
         FROM compat_xr_ignore_rules WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await
}

/// Soft-deletes the live rules among `ids`; the number deleted.
async fn soft_delete(db: &StorePool, ids: &[Uuid], by: &str) -> arsenal_store::Result<u64> {
    let done = arsenal_store::query(
        "UPDATE compat_xr_ignore_rules SET deleted_by = $2, deleted_at = now() \
         WHERE id = ANY($1) AND deleted_at IS NULL",
    )
    .bind(ids)
    .bind(by)
    .execute(db)
    .await?;
    Ok(done.rows_affected())
}

// ---------------------------------------------------------------------------
// Rule routes
// ---------------------------------------------------------------------------

async fn do_create(state: &SharedState, author: &str, body: &[u8]) -> XResult<Response> {
    let rule = parse_rule(body, Utc::now())?;
    for key in &rule.projects {
        if !project_exists(&state.db, key).await.map_err(db_error)? {
            return Err(XrayError::new(StatusCode::BAD_REQUEST, VALIDATION));
        }
    }
    let id: Uuid = arsenal_store::query_scalar(
        "INSERT INTO compat_xr_ignore_rules (author, notes, filters, expires_at, expires_raw) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(author)
    .bind(&rule.notes)
    .bind(&rule.filters)
    .bind(rule.expires_at)
    .bind(&rule.expires_raw)
    .fetch_one(&state.db)
    .await
    .map_err(db_error)?;
    audit::record(
        &state.db,
        audit::IGNORE_RULE_CREATED,
        &id.to_string(),
        json!({ "notes": rule.notes }),
        author,
    )
    .await;
    evaluate::touch(&state.db).await;
    Ok(info(StatusCode::CREATED, created_info(id)))
}

async fn create(State(state): State<SharedState>, a: XrayAdmin, body: Bytes) -> Response {
    run(do_create(&state, &a.0.username, &body).await)
}

async fn do_list(state: &SharedState, q: &HashMap<String, String>) -> XResult<Response> {
    let q = model::parse_list_query(q)?;
    let mut rules: Vec<StoredRule> = live(&state.db)
        .await
        .map_err(db_error)?
        .into_iter()
        .filter(|r| model::list_keep(r, &q))
        .collect();
    model::sort(&mut rules, &q);
    let now = Utc::now();
    let data: Vec<Value> = model::page(&rules, &q).iter().map(|r| r.doc(now)).collect();
    Ok(Json(json!({ "data": data, "total_count": rules.len() })).into_response())
}

async fn list(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    run(do_list(&state, &q).await)
}

async fn do_read(state: &SharedState, id: &str) -> XResult<Response> {
    let uuid = Uuid::parse_str(id).map_err(|_| not_found(id))?;
    let rule = find(&state.db, uuid)
        .await
        .map_err(db_error)?
        .ok_or_else(|| not_found(id))?;
    Ok(Json(rule.doc(Utc::now())).into_response())
}

async fn read_one(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    Path(id): Path<String>,
) -> Response {
    run(do_read(&state, &id).await)
}

async fn do_delete(state: &SharedState, by: &str, id: &str) -> XResult<Response> {
    let uuid = Uuid::parse_str(id).map_err(|_| not_found(id))?;
    if find(&state.db, uuid).await.map_err(db_error)?.is_none() {
        return Err(not_found(id));
    }
    if soft_delete(&state.db, &[uuid], by)
        .await
        .map_err(db_error)?
        > 0
    {
        record_deleted(state, &[uuid], by).await;
        evaluate::touch(&state.db).await;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete_one(
    State(state): State<SharedState>,
    a: XrayAdmin,
    Path(id): Path<String>,
) -> Response {
    run(do_delete(&state, &a.0.username, &id).await)
}

/// The ids of a bulk-delete body that parse as UUIDs.
pub fn bulk_ids(body: &Map<String, Value>) -> Vec<Uuid> {
    body.get("ids")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter_map(|s| Uuid::parse_str(s.trim()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// One `ignoreRuleDeleted` audit event per deleted rule.
async fn record_deleted(state: &SharedState, ids: &[Uuid], by: &str) {
    for id in ids {
        audit::record(
            &state.db,
            audit::IGNORE_RULE_DELETED,
            &id.to_string(),
            json!({}),
            by,
        )
        .await;
    }
}

async fn do_bulk_delete(state: &SharedState, by: &str, body: &[u8]) -> XResult<Response> {
    let body = parse_object(body, BodyError::Json)?;
    let ids = bulk_ids(&body);
    let known = by_ids(&state.db, &ids).await.map_err(db_error)?;
    if known.is_empty() {
        return Err(XrayError::new(StatusCode::NOT_FOUND, BULK_NOT_FOUND));
    }
    let ids: Vec<Uuid> = known.iter().map(|r| r.id).collect();
    if soft_delete(&state.db, &ids, by).await.map_err(db_error)? > 0 {
        record_deleted(state, &ids, by).await;
        evaluate::touch(&state.db).await;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn bulk_delete(State(state): State<SharedState>, a: XrayAdmin, body: Bytes) -> Response {
    run(do_bulk_delete(&state, &a.0.username, &body).await)
}

async fn deprecated(CompatUser(_auth): CompatUser) -> Response {
    XrayError::new(StatusCode::NOT_FOUND, DEPRECATED).into_response()
}

// ---------------------------------------------------------------------------
// Ignored violations
// ---------------------------------------------------------------------------

/// The selectors of `POST /violations/ignored`: (kind, wanted values).
pub fn selectors(body: &Map<String, Value>) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for (kind, value) in body {
        let Some(items) = value.as_array() else {
            continue;
        };
        let values: Vec<String> = items
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Object(o) => o
                    .get("name")
                    .or_else(|| o.get("path"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                _ => None,
            })
            .collect();
        if !values.is_empty() {
            out.push((kind.clone(), values));
        }
    }
    out
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || model::name_tail(a).eq_ignore_ascii_case(model::name_tail(b))
}

/// Whether violation row `r` (its issue `issue`) hits selector `kind`.
pub fn row_hits(kind: &str, values: &[String], r: &Row, issue: Option<&IssueView>) -> bool {
    let any = |x: &str| values.iter().any(|v| same(v, x));
    match kind {
        "watches" => any(&r.watch_name),
        "policies" => any(&r.policy_name),
        "vulnerabilities" => r.kind == "security" && any(&r.issue_id),
        "cves" => r.kind == "security" && issue.is_some_and(|i| i.cves().iter().any(|c| any(c))),
        "licenses" => r.kind == "license" && any(&r.issue_id),
        "operational_risk" => r.kind == "operational_risk",
        "components" | "packages" => r.components.iter().any(|c| {
            let (n, _) = name_version(c);
            any(c) || any(n)
        }),
        "artifacts" => {
            let full = format!("{}/{}", r.repo_key, r.path);
            let file = r.path.rsplit('/').next().unwrap_or_default();
            values.iter().any(|v| {
                let p = v.trim_matches('/');
                v == file || p == full || full.starts_with(&format!("{p}/"))
            })
        }
        _ => false,
    }
}

/// Whether `rule` is selected: every selector kind hits the rule's own
/// filter of that kind or one of its violation rows.
pub fn rule_selected(
    rule: &StoredRule,
    rows: &[(&Row, Option<&IssueView>)],
    sel: &[(String, Vec<String>)],
) -> bool {
    sel.iter().all(|(kind, values)| {
        let own = rule
            .values(kind)
            .iter()
            .any(|x| values.iter().any(|v| same(v, x)));
        own || rows.iter().any(|(r, i)| row_hits(kind, values, r, *i))
    })
}

/// One ignored-violation row: the detailed violation document with
/// `ignore_rule_details` and every matched policy marked ignored.
pub fn ignored_doc(
    l: &Listed,
    issue: Option<&IssueView>,
    rule: Option<&StoredRule>,
    origin: &str,
) -> Value {
    let mut doc = violation_doc(l, issue, origin, true);
    if let Some(Value::Array(ps)) = doc.get_mut("matched_policies") {
        for p in ps.iter_mut() {
            p["is_ignored"] = json!(true);
        }
    }
    doc["ignore_rule_details"] = rule
        .map(StoredRule::details_doc)
        .unwrap_or_else(|| json!({}));
    doc
}

/// The ignored rows the caller can read, their issues and their rules.
struct Ignored {
    rows: Vec<Row>,
    issues: HashMap<(Uuid, String), IssueView>,
    rules: HashMap<Uuid, StoredRule>,
}

async fn load_ignored(
    state: &SharedState,
    auth: &crate::api::middleware::auth::AuthExtension,
    watch: Option<&str>,
) -> XResult<Ignored> {
    let rows = viol::load(&state.db, watch, true).await.map_err(db_error)?;
    let rows = readable_rows(state, auth, rows).await?;
    let issues = security_issues(&state.db, &rows).await?;
    let ids: Vec<Uuid> = rows
        .iter()
        .filter_map(|r| r.ignore_rule_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let rules = by_ids(&state.db, &ids)
        .await
        .map_err(db_error)?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    Ok(Ignored {
        rows,
        issues,
        rules,
    })
}

impl Ignored {
    /// The grouped documents of `rows`, in creation order.
    fn docs(&self, rows: Vec<Row>, origin: &str) -> Vec<Value> {
        let rule_of: HashMap<Uuid, Uuid> = rows
            .iter()
            .filter_map(|r| r.ignore_rule_id.map(|g| (r.id, g)))
            .collect();
        let mut list = group(rows);
        list.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then(a.violation_id.cmp(&b.violation_id))
        });
        list.iter()
            .map(|l| {
                let rule = rule_of.get(&l.violation_id).and_then(|g| self.rules.get(g));
                ignored_doc(l, issue_of(&self.issues, l), rule, origin)
            })
            .collect()
    }
}

async fn watch_known(db: &StorePool, name: &str) -> XResult<bool> {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM compat_xr_watches WHERE name = $1)",
    )
    .bind(name)
    .fetch_one(db)
    .await
    .map_err(db_error)
}

fn invalid_param() -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, INVALID_PARAM)
}

async fn do_ignored_of_watch(
    state: &SharedState,
    auth: &crate::api::middleware::auth::AuthExtension,
    watch: &str,
    origin: &str,
) -> XResult<Response> {
    if !watch_known(&state.db, watch).await? {
        return Err(invalid_param());
    }
    let ig = load_ignored(state, auth, Some(watch)).await?;
    let docs = ig.docs(ig.rows.clone(), origin);
    Ok(Json(json!({ "violations_count": docs.len(), "violations": docs })).into_response())
}

async fn ignored_of_watch(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    headers: HeaderMap,
    uri: Uri,
    Path(watch): Path<String>,
) -> Response {
    let origin = crate::compat::events::build::origin(&headers, &uri);
    run(do_ignored_of_watch(&state, &auth, &watch, &origin).await)
}

/// `limit` (default [`DEFAULT_LIMIT`]) and 0-based `offset` of the query.
pub fn limit_offset(q: &HashMap<String, String>) -> XResult<(usize, usize)> {
    let num = |k: &str, d: usize| match q.get(k).map(|v| v.trim()) {
        None | Some("") => Ok(d),
        Some(v) => v.parse::<usize>().map_err(|_| invalid_param()),
    };
    let limit = num("limit", DEFAULT_LIMIT)?;
    Ok((
        if limit == 0 { DEFAULT_LIMIT } else { limit },
        num("offset", 0)?,
    ))
}

async fn do_ignored_search(
    state: &SharedState,
    auth: &crate::api::middleware::auth::AuthExtension,
    q: &HashMap<String, String>,
    body: &[u8],
    origin: &str,
) -> XResult<Response> {
    let (limit, offset) = limit_offset(q)?;
    let body = if body.iter().all(u8::is_ascii_whitespace) {
        Map::new()
    } else {
        parse_object(body, BodyError::Json)?
    };
    let sel = selectors(&body);
    for (kind, values) in &sel {
        if kind == "watches" {
            for w in values {
                if !watch_known(&state.db, w).await? {
                    return Err(invalid_param());
                }
            }
        }
    }
    let ig = load_ignored(state, auth, None).await?;
    let mut by_rule: HashMap<Uuid, Vec<(&Row, Option<&IssueView>)>> = HashMap::new();
    for r in &ig.rows {
        let Some(g) = r.ignore_rule_id else { continue };
        let issue = (r.kind == "security")
            .then(|| ig.issues.get(&(r.artifact_id, r.issue_id.clone())))
            .flatten();
        by_rule.entry(g).or_default().push((r, issue));
    }
    let selected: HashSet<Uuid> = by_rule
        .iter()
        .filter(|(g, rows)| {
            ig.rules
                .get(g)
                .is_some_and(|rule| rule_selected(rule, rows, &sel))
        })
        .map(|(g, _)| *g)
        .collect();
    let rows: Vec<Row> = ig
        .rows
        .iter()
        .filter(|r| r.ignore_rule_id.is_some_and(|g| selected.contains(&g)))
        .cloned()
        .collect();
    let docs = ig.docs(rows, origin);
    let total = docs.len();
    let data: Vec<Value> = docs.into_iter().skip(offset).take(limit).collect();
    Ok(Json(json!({ "data": data, "total_count": total })).into_response())
}

async fn ignored_search(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    headers: HeaderMap,
    uri: Uri,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let origin = crate::compat::events::build::origin(&headers, &uri);
    run(do_ignored_search(&state, &auth, &q, &body, &origin).await)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
