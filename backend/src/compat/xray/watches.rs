//! Xray watches, v2 and the v1 legacy views (plan task 1.3; REQ-SCAN-040,
//! 041, 043; REQ-XRAY-POLICIES-006, 010-012, 060, 065, 072, 081).
//!
//! The wire rules are the pure functions of [`super::watch_model`]; this
//! module binds them to `compat_xr_watches` / `compat_xr_watch_policies`
//! (migration 1251), completes resources from the store (build existence,
//! repository type) and records audit events.
//!
//! Reads are open to every authenticated caller: on the original any user
//! reads every project's watches (REQ-XRAY-POLICIES-081). Writes need the
//! manage right on the watch's project, or instance admin for a global one.

use std::collections::HashMap;

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::later::edge::router_404;
use crate::compat::xray::audit;
use crate::compat::xray::policy_model::Policy;
use crate::compat::xray::projects::{db_error, project_exists, project_not_found, Caller};
use crate::compat::xray::watch_model::{
    stored_doc, unknown_build, unknown_policy, validate, Watch, WatchInput, CREATED, DELETED,
    DELETE_NOT_FOUND, EXISTS, NOT_FOUND, UPDATED,
};
use crate::compat::xray::wire::{info, parse_object, BodyError};

type QueryMap = Query<HashMap<String, String>>;
type XResult<T> = Result<T, XrayError>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v2/watches", get(list_v2).post(create))
        .route(
            "/xray/api/v2/watches/{name}",
            get(read_v2).put(update).delete(delete),
        )
        // The original has no v1 watch writes: `404 page not found`.
        .route(
            "/xray/api/v1/watches",
            get(list_v1).post(|| async { router_404() }),
        )
        .route(
            "/xray/api/v1/watches/{name}",
            get(read_v1).delete(delete).put(|| async { router_404() }),
        )
}

fn not_found() -> XrayError {
    XrayError::new(StatusCode::NOT_FOUND, NOT_FOUND)
}

fn project_key(q: &HashMap<String, String>) -> Option<&str> {
    q.get("projectKey")
        .map(|k| k.trim())
        .filter(|k| !k.is_empty())
}

macro_rules! columns {
    () => {
        "id, name, project_key, description, active, resources, doc, created_by, created_at, modified_at"
    };
}

async fn find(db: &StorePool, name: &str, key: Option<&str>) -> XResult<Option<Watch>> {
    arsenal_store::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM compat_xr_watches WHERE name = $1"
    ))
    .bind(name)
    .fetch_optional(db)
    .await
    .map(|w: Option<Watch>| w.filter(|w| key.is_none() || w.project_key.as_deref() == key))
    .map_err(db_error)
}

async fn all(db: &StorePool, key: Option<&str>) -> XResult<Vec<Watch>> {
    arsenal_store::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM compat_xr_watches WHERE ($1::text IS NULL OR project_key = $1) ORDER BY name"
    ))
    .bind(key)
    .fetch_all(db)
    .await
    .map_err(db_error)
}

/// The policies a watch assigns, in assignment order.
async fn assigned(db: &StorePool, watch: Uuid) -> XResult<Vec<Policy>> {
    arsenal_store::query_as(
        "SELECT p.id, p.name, p.project_key, p.type, p.description, p.rules, p.author,
                p.created_at, p.modified_at
           FROM compat_xr_watch_policies wp
           JOIN compat_xr_policies p ON p.id = wp.policy_id
          WHERE wp.watch_id = $1
          ORDER BY wp.position, p.name",
    )
    .bind(watch)
    .fetch_all(db)
    .await
    .map_err(db_error)
}

async fn v2_doc(db: &StorePool, w: &Watch) -> XResult<Value> {
    let pairs: Vec<(String, String)> = assigned(db, w.id)
        .await?
        .into_iter()
        .map(|p| (p.name, p.policy_type))
        .collect();
    Ok(w.v2_doc(&pairs))
}

async fn v1_doc(db: &StorePool, c: &Caller, w: &Watch) -> XResult<Value> {
    let policies = assigned(db, w.id).await?;
    let mut rights = c.rights(w.project_key.as_deref());
    // Every authenticated caller reads watches.
    rights.read = true;
    Ok(w.v1_doc(&policies, rights, 0))
}

async fn caller(state: &SharedState, user: &CompatUser) -> XResult<Caller> {
    Caller::load(&state.db, &user.0).await.map_err(db_error)
}

async fn list_v2(
    State(state): State<SharedState>,
    _user: CompatUser,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let mut docs = Vec::new();
        for w in all(&state.db, project_key(&q)).await? {
            docs.push(v2_doc(&state.db, &w).await?);
        }
        Ok::<_, XrayError>(Json(Value::Array(docs)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn list_v1(
    State(state): State<SharedState>,
    user: CompatUser,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let c = caller(&state, &user).await?;
        let mut docs = Vec::new();
        for w in all(&state.db, project_key(&q)).await? {
            docs.push(v1_doc(&state.db, &c, &w).await?);
        }
        Ok::<_, XrayError>(Json(Value::Array(docs)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn read_v2(
    State(state): State<SharedState>,
    _user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let w = find(&state.db, &name, project_key(&q))
            .await?
            .ok_or_else(not_found)?;
        Ok::<_, XrayError>(Json(v2_doc(&state.db, &w).await?).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn read_v1(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let c = caller(&state, &user).await?;
        let w = find(&state.db, &name, project_key(&q))
            .await?
            .ok_or_else(not_found)?;
        Ok::<_, XrayError>(Json(v1_doc(&state.db, &c, &w).await?).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

/// Completes the resources from the store: a named build must exist, a
/// repository gains its `repo_type`.
async fn complete_resources(db: &StorePool, resources: &mut [Map<String, Value>]) -> XResult<()> {
    for r in resources.iter_mut() {
        let kind = r.get("type").and_then(Value::as_str).unwrap_or_default();
        let name = r
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        match kind {
            "build" => {
                let known: bool = arsenal_store::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM compat_build_info WHERE name = $1)",
                )
                .bind(&name)
                .fetch_one(db)
                .await
                .map_err(db_error)?;
                if !known {
                    return Err(unknown_build(&name));
                }
            }
            "repository" => {
                let t: Option<String> = arsenal_store::query_scalar(
                    "SELECT repo_type::text FROM repositories WHERE key = $1",
                )
                .bind(&name)
                .fetch_optional(db)
                .await
                .map_err(db_error)?;
                if let Some(t) = t {
                    r.insert("repo_type".into(), json!(t));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The ids of the assigned policies, in body order.
async fn policy_ids(db: &StorePool, names: &[String]) -> XResult<Vec<Uuid>> {
    let mut ids = Vec::with_capacity(names.len());
    for n in names {
        let id: Option<Uuid> =
            arsenal_store::query_scalar("SELECT id FROM compat_xr_policies WHERE name = $1")
                .bind(n)
                .fetch_optional(db)
                .await
                .map_err(db_error)?;
        ids.push(id.ok_or_else(|| unknown_policy(n))?);
    }
    Ok(ids)
}

/// A validated body with its resources completed and policies resolved.
async fn prepare(
    db: &StorePool,
    body: &Bytes,
    path_name: Option<&str>,
) -> XResult<(WatchInput, Vec<Uuid>)> {
    let body = parse_object(body, BodyError::Json)?;
    let mut input = validate(&body, path_name)?;
    complete_resources(db, &mut input.resources).await?;
    let ids = policy_ids(db, &input.policies).await?;
    Ok((input, ids))
}

fn resources_value(input: &WatchInput) -> Value {
    Value::Array(input.resources.iter().cloned().map(Value::Object).collect())
}

async fn link_policies(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
    watch: Uuid,
    ids: &[Uuid],
) -> XResult<()> {
    arsenal_store::query("DELETE FROM compat_xr_watch_policies WHERE watch_id = $1")
        .bind(watch)
        .execute(&mut **tx)
        .await
        .map_err(db_error)?;
    for (pos, id) in ids.iter().enumerate() {
        arsenal_store::query(
            "INSERT INTO compat_xr_watch_policies (watch_id, policy_id, position)
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(watch)
        .bind(id)
        .bind(pos as i32)
        .execute(&mut **tx)
        .await
        .map_err(db_error)?;
    }
    Ok(())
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
        let (input, ids) = prepare(&state.db, &body, None).await?;
        if let Some(k) = key {
            if !project_exists(&state.db, k).await.map_err(db_error)? {
                return Err(project_not_found(k));
            }
        }
        let mut tx = state.db.begin().await.map_err(db_error)?;
        let id: Option<Uuid> = arsenal_store::query_scalar(
            "INSERT INTO compat_xr_watches
                 (name, project_key, description, active, resources, doc, created_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (name) DO NOTHING RETURNING id",
        )
        .bind(&input.name)
        .bind(key)
        .bind(&input.description)
        .bind(input.active)
        .bind(resources_value(&input))
        .bind(stored_doc(&input))
        .bind(&user.0.username)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_error)?;
        let Some(id) = id else {
            return Err(XrayError::new(StatusCode::CONFLICT, EXISTS));
        };
        link_policies(&mut tx, id, &ids).await?;
        tx.commit().await.map_err(db_error)?;
        audit::record(
            &state.db,
            audit::WATCH_CREATED,
            &input.name,
            json!({ "project_key": key }),
            &user.0.username,
        )
        .await;
        crate::compat::scan::evaluate::touch(&state.db).await;
        Ok(info(StatusCode::CREATED, CREATED))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

/// The watch a write targets: `403` without manage rights on the asked
/// project or the watch's own, `404` (as `missing`) when it does not exist.
async fn writable(
    state: &SharedState,
    c: &Caller,
    name: &str,
    key: Option<&str>,
    missing: fn() -> XrayError,
) -> XResult<Watch> {
    if key.is_some() {
        Caller::require(c.may_manage(key))?;
    }
    let Some(w) = find(&state.db, name, key).await? else {
        Caller::require(c.is_admin() || key.is_some())?;
        return Err(missing());
    };
    Caller::require(c.may_manage(w.project_key.as_deref()))?;
    Ok(w)
}

async fn update(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
    body: Bytes,
) -> Response {
    let run = async {
        let c = caller(&state, &user).await?;
        let w = writable(&state, &c, &name, project_key(&q), not_found).await?;
        let (input, ids) = prepare(&state.db, &body, Some(&name)).await?;
        let mut tx = state.db.begin().await.map_err(db_error)?;
        arsenal_store::query(
            "UPDATE compat_xr_watches
                SET description = $2, active = $3, resources = $4, doc = $5, modified_at = now()
              WHERE id = $1",
        )
        .bind(w.id)
        .bind(&input.description)
        .bind(input.active)
        .bind(resources_value(&input))
        .bind(stored_doc(&input))
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
        link_policies(&mut tx, w.id, &ids).await?;
        tx.commit().await.map_err(db_error)?;
        audit::record(
            &state.db,
            audit::WATCH_UPDATED,
            &name,
            json!({ "project_key": w.project_key }),
            &user.0.username,
        )
        .await;
        crate::compat::scan::evaluate::touch(&state.db).await;
        Ok::<_, XrayError>(info(StatusCode::OK, UPDATED))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

fn delete_not_found() -> XrayError {
    XrayError::new(StatusCode::NOT_FOUND, DELETE_NOT_FOUND)
}

/// v2 and v1 delete: the watch, its policy links (cascade) and, from phase 4
/// on, its violations.
async fn delete(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(name): Path<String>,
    Query(q): QueryMap,
) -> Response {
    let run = async {
        let c = caller(&state, &user).await?;
        let w = writable(&state, &c, &name, project_key(&q), delete_not_found).await?;
        let done = arsenal_store::query("DELETE FROM compat_xr_watches WHERE id = $1")
            .bind(w.id)
            .execute(&state.db)
            .await
            .map_err(db_error)?;
        if done.rows_affected() == 0 {
            return Err(delete_not_found());
        }
        audit::record(
            &state.db,
            audit::WATCH_DELETED,
            &name,
            json!({ "project_key": w.project_key }),
            &user.0.username,
        )
        .await;
        crate::compat::scan::evaluate::touch(&state.db).await;
        Ok(info(StatusCode::OK, DELETED))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        assert_eq!(not_found().message, "Watch was not found");
        assert_eq!(
            delete_not_found().message,
            "Failed to delete Watch: Watch was not found"
        );
        let mut q = HashMap::new();
        q.insert("projectKey".to_string(), " k ".to_string());
        assert_eq!(project_key(&q), Some("k"));
    }
}
