//! Xray policies, v1 and v2 over one store (plan task 1.2; REQ-SCAN-005,
//! 030-035; REQ-XRAY-POLICIES-001-007, 060-064, 076, 081, 084).
//!
//! The wire rules (validation texts, the v1 and v2 views) are the pure
//! functions of [`super::policy_model`]; this module binds them to
//! `compat_xr_policies` (migration 1251) and checks who may do what
//! ([`super::projects::Caller`]).

use std::collections::HashMap;

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{SubsecRound, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::xray::audit;
use crate::compat::xray::policy_model::{validate, Policy, PolicyInput};
use crate::compat::xray::projects::{db_error, project_exists, project_not_found, Caller};
use crate::compat::xray::webhooks::check_policy_webhooks;
use crate::compat::xray::wire::{info, parse_object, BodyError};

type QueryMap = Query<HashMap<String, String>>;
type XResult<T> = Result<T, XrayError>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/policies", get(list_v1).post(create))
        .route(
            "/xray/api/v1/policies/{name}",
            get(read_v1).put(update_v1).delete(delete),
        )
        .route("/xray/api/v1/policies/{name}/assign", post(assign))
        .route("/xray/api/v2/policies", get(list_v2).post(create))
        .route(
            "/xray/api/v2/policies/{name}",
            get(read_v2).put(update_v2).delete(delete),
        )
        .route("/xray/ui/policies/{name}", get(read_ui))
}

/// `404` of a read or update of an unknown policy.
pub fn not_found(name: &str) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!("Failed to get policy by name {name} : Policy was not found"),
    )
}

fn project_key(q: &HashMap<String, String>) -> Option<&str> {
    q.get("projectKey")
        .map(|k| k.trim())
        .filter(|k| !k.is_empty())
}

/// The policy columns, as a literal so the queries stay static strings.
macro_rules! columns {
    () => {
        "id, name, project_key, type, description, rules, author, created_at, modified_at"
    };
}

pub async fn find(db: &StorePool, name: &str) -> arsenal_store::Result<Option<Policy>> {
    arsenal_store::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM compat_xr_policies WHERE name = $1"
    ))
    .bind(name)
    .fetch_optional(db)
    .await
}

/// The names of the watches that assign `policy`, sorted.
pub async fn assigning_watches(db: &StorePool, policy: Uuid) -> arsenal_store::Result<Vec<String>> {
    arsenal_store::query_scalar(
        "SELECT w.name FROM compat_xr_watch_policies wp
           JOIN compat_xr_watches w ON w.id = wp.watch_id
          WHERE wp.policy_id = $1 ORDER BY w.name",
    )
    .bind(policy)
    .fetch_all(db)
    .await
}

async fn caller(state: &SharedState, user: &CompatUser) -> XResult<Caller> {
    Caller::load(&state.db, &user.0).await.map_err(db_error)
}

/// The policies `caller` may list, optionally within one project.
async fn visible(state: &SharedState, caller: &Caller, key: Option<&str>) -> XResult<Vec<Policy>> {
    if let Some(k) = key {
        Caller::require(caller.may_read(Some(k)))?;
    }
    let all: Vec<Policy> = arsenal_store::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM compat_xr_policies WHERE ($1::text IS NULL OR project_key = $1) ORDER BY name"
    ))
    .bind(key)
    .fetch_all(&state.db)
    .await
    .map_err(db_error)?;
    Ok(all
        .into_iter()
        .filter(|p| caller.may_read(p.project_key.as_deref()))
        .collect())
}

async fn list_v1(
    State(state): State<SharedState>,
    user: CompatUser,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let c = caller(&state, &user).await?;
        let docs: Vec<Value> = visible(&state, &c, project_key(&q))
            .await?
            .iter()
            .map(Policy::v1_doc)
            .collect();
        Ok::<_, XrayError>(Json(Value::Array(docs)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn list_v2(
    State(state): State<SharedState>,
    user: CompatUser,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let c = caller(&state, &user).await?;
        let mut docs = Vec::new();
        for p in visible(&state, &c, project_key(&q)).await? {
            let watches = assigning_watches(&state.db, p.id).await.map_err(db_error)?;
            docs.push(p.v2_doc(&watches));
        }
        Ok::<_, XrayError>(Json(json!({ "result": docs })).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

/// One policy `caller` may read: `403` without read rights on the asked
/// project, `404` when it does not exist (or is not in that project).
async fn readable(
    state: &SharedState,
    user: &CompatUser,
    name: &str,
    q: &HashMap<String, String>,
) -> XResult<(Caller, Policy)> {
    let c = caller(state, user).await?;
    let key = project_key(q);
    if key.is_some() {
        Caller::require(c.may_read(key))?;
    }
    let p = find(&state.db, name)
        .await
        .map_err(db_error)?
        .filter(|p| key.is_none() || p.project_key.as_deref() == key)
        .ok_or_else(|| not_found(name))?;
    Caller::require(c.may_read(p.project_key.as_deref()))?;
    Ok((c, p))
}

async fn read_v1(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
) -> Response {
    match readable(&state, &user, &name, &q).await {
        Ok((_, p)) => Json(p.v1_doc()).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn read_v2(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let (_, p) = readable(&state, &user, &name, &q).await?;
        let watches = assigning_watches(&state.db, p.id).await.map_err(db_error)?;
        Ok::<_, XrayError>(Json(p.v2_doc(&watches)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

/// The UI read: the v2 document plus the caller's `permissions`.
pub fn ui_doc(mut doc: Value, read: bool, manage: bool) -> Value {
    if let Some(o) = doc.as_object_mut() {
        o.insert(
            "permissions".into(),
            json!({ "deletable": manage, "manageable": manage, "readable": read, "viewable": read }),
        );
    }
    doc
}

async fn read_ui(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let (c, p) = readable(&state, &user, &name, &q).await?;
        let watches = assigning_watches(&state.db, p.id).await.map_err(db_error)?;
        let r = c.rights(p.project_key.as_deref());
        Ok::<_, XrayError>(Json(ui_doc(p.v2_doc(&watches), r.read, r.manage)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

/// Parses and validates a create/update body.
fn input(body: &Bytes, path_name: Option<&str>) -> XResult<PolicyInput> {
    let body: Map<String, Value> = parse_object(body, BodyError::Json)?;
    validate(&body, path_name)
}

async fn create(
    State(state): State<SharedState>,
    user: CompatUser,
    Query(q): QueryMap,
    body: Bytes,
) -> Response {
    let run = async {
        let c = caller(&state, &user).await?;
        let key = project_key(&q);
        Caller::require(c.may_manage(key))?;
        let p = input(&body, None)?;
        check_policy_webhooks(&state.db, &p.rules).await?;
        if let Some(k) = key {
            if !project_exists(&state.db, k).await.map_err(db_error)? {
                return Err(project_not_found(k));
            }
        }
        let now = Utc::now().trunc_subsecs(0);
        let inserted = arsenal_store::query(
            "INSERT INTO compat_xr_policies
                 (name, project_key, type, description, rules, author, created_at, modified_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $7)
             ON CONFLICT (name) DO NOTHING",
        )
        .bind(&p.name)
        .bind(key)
        .bind(&p.policy_type)
        .bind(&p.description)
        .bind(Value::Array(p.rules))
        .bind(&user.0.username)
        .bind(now)
        .execute(&state.db)
        .await
        .map_err(db_error)?;
        if inserted.rows_affected() == 0 {
            return Err(XrayError::new(
                StatusCode::CONFLICT,
                "Policy already exists",
            ));
        }
        audit::record(
            &state.db,
            audit::POLICY_CREATED,
            &p.name,
            json!({ "project_key": key, "type": p.policy_type }),
            &user.0.username,
        )
        .await;
        Ok(info(StatusCode::CREATED, "Policy created successfully"))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn update(
    state: &SharedState,
    user: &CompatUser,
    name: &str,
    q: &HashMap<String, String>,
    body: &Bytes,
) -> XResult<()> {
    let c = caller(state, user).await?;
    let key = project_key(q);
    if key.is_some() {
        Caller::require(c.may_manage(key))?;
    }
    let existing = find(&state.db, name)
        .await
        .map_err(db_error)?
        .filter(|p| key.is_none() || p.project_key.as_deref() == key);
    let Some(existing) = existing else {
        Caller::require(c.is_admin() || key.is_some())?;
        return Err(not_found(name));
    };
    Caller::require(c.may_manage(existing.project_key.as_deref()))?;
    let p = input(body, Some(name))?;
    check_policy_webhooks(&state.db, &p.rules).await?;
    // `modified` moves forward even within the second of the create.
    let now = Utc::now()
        .trunc_subsecs(0)
        .max(existing.modified_at + chrono::Duration::seconds(1));
    arsenal_store::query(
        "UPDATE compat_xr_policies
            SET type = $2, description = $3, rules = $4, modified_at = $5
          WHERE id = $1",
    )
    .bind(existing.id)
    .bind(&p.policy_type)
    .bind(&p.description)
    .bind(Value::Array(p.rules))
    .bind(now)
    .execute(&state.db)
    .await
    .map_err(db_error)?;
    audit::record(
        &state.db,
        audit::POLICY_UPDATED,
        name,
        json!({ "project_key": existing.project_key, "type": p.policy_type }),
        &user.0.username,
    )
    .await;
    crate::compat::scan::evaluate::touch(&state.db).await;
    Ok(())
}

async fn update_v1(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
    body: Bytes,
) -> Response {
    match update(&state, &user, &name, &q, &body).await {
        Ok(()) => info(StatusCode::OK, "Policy edited successfully"),
        Err(e) => e.into_response(),
    }
}

async fn update_v2(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
    body: Bytes,
) -> Response {
    match update(&state, &user, &name, &q, &body).await {
        Ok(()) => info(StatusCode::OK, "Policy was edited successfully"),
        Err(e) => e.into_response(),
    }
}

/// `400` while `k` watches assign the policy.
pub fn assigned(name: &str, k: usize) -> XrayError {
    XrayError::new(
        StatusCode::BAD_REQUEST,
        format!("Failed to delete Policy {name} : Policy is assigned to {k} watches"),
    )
}

async fn delete(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let c = caller(&state, &user).await?;
        let key = project_key(&q);
        if key.is_some() {
            Caller::require(c.may_manage(key))?;
        }
        let gone = || {
            XrayError::new(
                StatusCode::NOT_FOUND,
                format!("Policy {name} was not found"),
            )
        };
        let existing = find(&state.db, &name)
            .await
            .map_err(db_error)?
            .filter(|p| key.is_none() || p.project_key.as_deref() == key);
        let Some(p) = existing else {
            Caller::require(c.is_admin() || key.is_some())?;
            return Err(gone());
        };
        Caller::require(c.may_manage(p.project_key.as_deref()))?;
        let watches = assigning_watches(&state.db, p.id).await.map_err(db_error)?;
        if !watches.is_empty() {
            return Err(assigned(&name, watches.len()));
        }
        let done = arsenal_store::query(
            "DELETE FROM compat_xr_policies p WHERE p.id = $1
               AND NOT EXISTS (SELECT 1 FROM compat_xr_watch_policies wp WHERE wp.policy_id = p.id)",
        )
        .bind(p.id)
        .execute(&state.db)
        .await
        .map_err(db_error)?;
        if done.rows_affected() == 0 {
            let k = assigning_watches(&state.db, p.id)
                .await
                .map_err(db_error)?
                .len();
            return Err(if k > 0 { assigned(&name, k) } else { gone() });
        }
        audit::record(
            &state.db,
            audit::POLICY_DELETED,
            &name,
            json!({ "project_key": p.project_key }),
            &user.0.username,
        )
        .await;
        Ok(info(
            StatusCode::OK,
            format!("Policy {name} was deleted successfully"),
        ))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

pub const ASSIGNED: &str = "Policy assigned successfully to Watch";
pub const WATCH_NOT_FOUND: &str = "Watch was not found";

/// The watch names of an assign body (`{"watches":[..]}`).
pub fn assign_targets(body: &Map<String, Value>) -> XResult<Vec<String>> {
    match body.get("watches") {
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| BodyError::Request.to_error()),
        None | Some(Value::Null) => Ok(Vec::new()),
        _ => Err(BodyError::Request.to_error()),
    }
}

async fn assign(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    body: Bytes,
) -> Response {
    let run = async {
        let c = caller(&state, &user).await?;
        let body = parse_object(&body, BodyError::Json)?;
        let targets = assign_targets(&body)?;
        let p = find(&state.db, &name)
            .await
            .map_err(db_error)?
            .ok_or_else(|| not_found(&name))?;
        Caller::require(c.may_manage(p.project_key.as_deref()))?;
        let mut result = Map::new();
        for w in targets {
            let linked = arsenal_store::query(
                "INSERT INTO compat_xr_watch_policies (watch_id, policy_id, position)
                 SELECT w.id, $2,
                        COALESCE((SELECT max(position) + 1 FROM compat_xr_watch_policies
                                   WHERE watch_id = w.id), 0)
                   FROM compat_xr_watches w WHERE w.name = $1
                 ON CONFLICT (watch_id, policy_id) DO NOTHING",
            )
            .bind(&w)
            .bind(p.id)
            .execute(&state.db)
            .await
            .map_err(db_error)?;
            let found = linked.rows_affected() > 0
                || arsenal_store::query_scalar::<_, bool>(
                    "SELECT EXISTS (SELECT 1 FROM compat_xr_watches WHERE name = $1)",
                )
                .bind(&w)
                .fetch_one(&state.db)
                .await
                .map_err(db_error)?;
            let text = if found { ASSIGNED } else { WATCH_NOT_FOUND };
            result.insert(w, json!(text));
        }
        crate::compat::scan::evaluate::touch(&state.db).await;
        Ok::<_, XrayError>(Json(json!({ "result": result })).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        assert_eq!(
            not_found("p").message,
            "Failed to get policy by name p : Policy was not found"
        );
        assert_eq!(
            assigned("p", 1),
            XrayError::new(
                StatusCode::BAD_REQUEST,
                "Failed to delete Policy p : Policy is assigned to 1 watches"
            )
        );
    }

    #[test]
    fn project_key_query() {
        let mut q = HashMap::new();
        assert_eq!(project_key(&q), None);
        q.insert("projectKey".to_string(), " ".to_string());
        assert_eq!(project_key(&q), None);
        q.insert("projectKey".to_string(), "k1".to_string());
        assert_eq!(project_key(&q), Some("k1"));
    }

    #[test]
    fn ui_permissions() {
        let d = ui_doc(json!({"name":"p"}), true, false);
        assert_eq!(
            d["permissions"],
            json!({"deletable":false,"manageable":false,"readable":true,"viewable":true})
        );
    }

    #[test]
    fn assign_body() {
        let b = json!({"watches":["a","b"]}).as_object().cloned().unwrap();
        assert_eq!(assign_targets(&b).unwrap(), vec!["a", "b"]);
        let b = json!({"watches":[1]}).as_object().cloned().unwrap();
        assert_eq!(
            assign_targets(&b).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        let b = json!({}).as_object().cloned().unwrap();
        assert!(assign_targets(&b).unwrap().is_empty());
    }
}
