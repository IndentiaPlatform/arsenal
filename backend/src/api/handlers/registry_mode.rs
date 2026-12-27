//! Shared maintenance mode for registry content, independent of demo mode.
use arsenal_store::{StorePool, READ_ONLY_SETTING};
use axum::{
    extract::{Extension, Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    api::{
        middleware::{auth::AuthExtension, oci_errors},
        SharedState,
    },
    error::Result,
};

pub fn router() -> Router<SharedState> {
    Router::new().route("/registry-mode", get(status).put(change))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeMode {
    read_only: bool,
}

fn response(db: &StorePool, read_only: bool) -> Json<Value> {
    Json(json!({ "read_only": read_only, "multi_node": db.options().is_multi_node() }))
}

async fn status(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
) -> Result<Json<Value>> {
    auth.require_unscoped_admin("registry mode")?;
    Ok(response(&state.db, state.db.registry_read_only().await?))
}

async fn change(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Json(change): Json<ChangeMode>,
) -> Result<Json<Value>> {
    auth.require_unscoped_admin("registry mode")?;
    let db = &state.db;
    let mut tx = db.begin().await?;
    let before: Option<Value> =
        arsenal_store::query_scalar("SELECT value FROM system_settings WHERE key = $1")
            .bind(READ_ONLY_SETTING)
            .fetch_optional(&mut *tx)
            .await?;
    arsenal_store::query(
        "INSERT INTO system_settings (key, value, updated_by) VALUES ($1, $2, $3) \
         ON CONFLICT (key) DO UPDATE SET value = $2, updated_by = $3, updated_at = NOW()",
    )
    .bind(READ_ONLY_SETTING)
    .bind(json!(change.read_only))
    .bind(auth.user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    super::admin::audit_setting_changed(
        &state,
        &auth,
        READ_ONLY_SETTING,
        json!({ "setting": READ_ONLY_SETTING, "from": before.unwrap_or(json!(false)), "to": change.read_only }),
    ).await;
    Ok(response(db, change.read_only))
}

fn exempt(method: &Method, path: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
        || (*method == Method::PUT && path == "/api/v1/admin/registry-mode")
        || (*method == Method::POST && matches!(path,
            "/api/v1/auth/login" | "/api/v1/auth/logout" | "/api/v1/auth/refresh"
            | "/api/v1/auth/ticket" | "/api/v1/auth/totp/verify"
            | "/api/v1/auth/sso/exchange" | "/v2/token"
            | "/artifactory/api/search/aql"
        ))
        || (*method == Method::POST && path.strip_prefix("/api/v1/auth/sso/").is_some_and(|tail| {
            matches!(tail.split('/').collect::<Vec<_>>().as_slice(), ["saml", id, "acs"] | ["ldap", id, "login"] if !id.is_empty())
        }))
}

/// Runs before reading the upload body, including repository-specific Docker
/// connectors. The exact mode-change route still runs the normal admin gates.
pub async fn guard(State(db): State<StorePool>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if exempt(req.method(), path) {
        return next.run(req).await;
    }
    let (status, code, message) = match db.registry_read_only().await {
        Ok(false) => return next.run(req).await,
        Ok(true) => (
            StatusCode::FORBIDDEN,
            "REGISTRY_READ_ONLY",
            "Registry is read-only",
        ),
        Err(err) => {
            tracing::warn!(error = %err, "cannot check registry mode");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "REGISTRY_MODE_UNAVAILABLE",
                "Cannot check registry mode",
            )
        }
    };
    if oci_errors::is_oci_v2_path(path) || path.starts_with("/repository/") && path.contains("/v2/")
    {
        return oci_errors::oci_denied_response(status, "DENIED", message);
    }
    (status, Json(json!({ "code": code, "error": message }))).into_response()
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::handlers::test_db_helpers as tdh;
    use crate::storage::{filesystem::FilesystemStorage, StorageBackend};
    use axum::{
        body::{Body, Bytes},
        middleware,
        routing::put,
    };
    use http_body_util::{BodyExt, Limited};
    use tower::ServiceExt;

    #[test]
    fn registry_mode_only_exempts_reads_sessions_and_admin_recovery() {
        for method in [Method::GET, Method::HEAD, Method::OPTIONS] {
            assert!(exempt(&method, "/v2/repo/img/manifests/stable"));
        }
        assert!(exempt(&Method::POST, "/api/v1/auth/login"));
        assert!(exempt(&Method::POST, "/api/v1/auth/totp/verify"));
        assert!(exempt(&Method::POST, "/artifactory/api/search/aql"));
        assert!(exempt(&Method::PUT, "/api/v1/admin/registry-mode"));
        for path in [
            "/api/v1/auth/tokens",
            "/api/v1/auth/totp/disable",
            "/artifactory/a/b",
            "/api/v1/admin/registry-mode/anything",
            "/api/v1/peers",
            "/repository/docker/v2/image/blob",
            "/service/rest/v1/repositories",
            "/api/v2.0/projects",
            "/v2/repo/img/manifests/latest",
        ] {
            for method in [Method::POST, Method::PATCH, Method::PUT, Method::DELETE] {
                assert!(!exempt(&method, path));
            }
        }
        assert!(!exempt(&Method::DELETE, "/api/v1/auth/login"));
    }

    fn upload_router(db: StorePool) -> Router {
        Router::new()
            .route(
                "/v2/r/a/manifests/current",
                put(|| async { StatusCode::CREATED }).get(|| async { StatusCode::OK }),
            )
            .layer(middleware::from_fn_with_state(db, guard))
    }

    fn req(method: Method) -> Request {
        Request::builder()
            .method(method)
            .uri("/v2/r/a/manifests/current")
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn registry_mode_unavailable_cannot_accept_a_write() {
        let db = tdh::lazy_pool();
        db.close().await;
        let result = upload_router(db).oneshot(req(Method::PUT)).await.unwrap();
        assert_eq!(result.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn multi_node_registry_mode_has_one_shared_fence_and_survives_failover() {
        let Some(url) = crate::testing::require_db_url() else {
            return;
        };
        let opts = arsenal_store::PoolOptions::new()
            .multi_node(true)
            .isolated(&uuid::Uuid::new_v4().to_string());
        // Independent clients, HTTP pools and projections, as on distinct replicas.
        let a = opts.clone().connect(&url).await.unwrap();
        let b = opts.clone().connect(&url).await.unwrap();
        let (user, username) = tdh::create_user(&a).await;
        let (repo, key, storage) = tdh::create_repo(&a, "local", "generic").await;
        let state =
            |pool: &StorePool| State(tdh::build_state(pool.clone(), storage.to_str().unwrap()));
        let admin = Extension(tdh::admin_auth(user, &username));
        let ordinary = Extension(tdh::make_auth(user, &username));
        let mut restricted = admin.clone();
        restricted.0.allowed_repo_ids =
            crate::models::access_scope::AccessScope::Restricted(vec![repo]);
        let body = |read_only| Json(ChangeMode { read_only });

        let dir = FilesystemStorage::new(&storage);
        dir.put("ha/artifact", Bytes::from_static(b"single copy"))
            .await
            .unwrap();
        assert_eq!(
            FilesystemStorage::new(&storage)
                .get("ha/artifact")
                .await
                .unwrap(),
            "single copy"
        );
        assert!(change(state(&a), ordinary, body(true)).await.is_err());
        assert!(change(state(&a), restricted, body(true)).await.is_err());
        let reply = change(state(&a), admin.clone(), body(true))
            .await
            .unwrap()
            .0;
        assert_eq!(reply, json!({"read_only":true, "multi_node":true}));
        assert!(b.registry_read_only().await.unwrap());
        let app = upload_router(b.clone());
        assert_eq!(
            app.clone()
                .oneshot(req(Method::GET))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let stopped = app.clone().oneshot(req(Method::PUT)).await.unwrap();
        assert_eq!(stopped.status(), StatusCode::FORBIDDEN);
        let bytes = Limited::new(stopped.into_body(), 4096)
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["errors"][0]["code"],
            "DENIED"
        );
        // Test a worker bypassing HTTP as well as a competing writer.
        let rename = || {
            arsenal_store::query("UPDATE repositories SET name = 'renamed' WHERE id = $1")
                .bind(repo)
        };
        let error = rename().execute(&b).await.unwrap_err();
        assert_eq!(
            error.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("25006")
        );
        let name = || {
            arsenal_store::query_scalar::<_, String>("SELECT name FROM repositories WHERE id = $1")
                .bind(repo)
        };
        assert_eq!(name().fetch_one(&a).await.unwrap(), key);
        a.close().await;
        let _updated = change(state(&b), admin, body(false)).await.unwrap();
        assert_eq!(
            app.oneshot(req(Method::PUT)).await.unwrap().status(),
            StatusCode::CREATED
        );
        rename().execute(&b).await.unwrap();
        let recovered = opts.connect(&url).await.unwrap();
        assert_eq!(name().fetch_one(&recovered).await.unwrap(), "renamed");
        assert!(!recovered.registry_read_only().await.unwrap());
        tdh::cleanup(&b, repo, user).await;
        std::fs::remove_dir_all(&storage).unwrap();
    }

    #[tokio::test]
    async fn multi_node_concurrent_transactions_and_scheduler_ownership() {
        use crate::services::cluster_work::try_acquire_scheduler_lease;
        let Some(url) = crate::testing::require_db_url() else {
            return;
        };
        let opts = arsenal_store::PoolOptions::new()
            .multi_node(true)
            .isolated(&uuid::Uuid::new_v4().to_string());
        let a = opts.clone().connect(&url).await.unwrap();
        let b = opts.connect(&url).await.unwrap();
        let mut first = a.begin().await.unwrap();
        arsenal_store::query("INSERT INTO system_settings(key, value) VALUES ('ha-test', $1)")
            .bind(json!(1))
            .execute(&mut *first)
            .await
            .unwrap();
        let second = async {
            let mut tx = b.begin().await.unwrap();
            let previous: Value = arsenal_store::query_scalar(
                "SELECT value FROM system_settings WHERE key = 'ha-test'",
            )
            .fetch_one(&mut *tx)
            .await
            .unwrap();
            assert_eq!(previous, json!(1));
            arsenal_store::query("UPDATE system_settings SET value = $1 WHERE key = 'ha-test'")
                .bind(json!(2))
                .execute(&mut *tx)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        };
        let finish = async {
            tokio::time::sleep(std::time::Duration::from_millis(75)).await;
            first.commit().await.unwrap();
        };
        tokio::join!(second, finish);
        let value: Value =
            arsenal_store::query_scalar("SELECT value FROM system_settings WHERE key = 'ha-test'")
                .fetch_one(&a)
                .await
                .unwrap();
        assert_eq!(value, json!(2));
        let (left, right) = tokio::join!(
            try_acquire_scheduler_lease(&a, "registry-ha-test", "a", 30.0),
            try_acquire_scheduler_lease(&b, "registry-ha-test", "b", 30.0),
        );
        assert_ne!(left.unwrap().is_some(), right.unwrap().is_some());
    }
}
