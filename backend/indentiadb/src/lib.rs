//! SQL-free Arsenal HTTP service. CLI, workers and this API use the same
//! tenant-scoped records and conditional updates in IndentiaDB.
mod db;
mod files;
mod hub;
mod jobs;
mod models;
mod oci;
mod oidc;
mod registry_mode;
mod search;
mod session;

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode as Code},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
    Extension, Json, Router,
};
use db::{sha, unavailable, ApiResult, Db};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use subtle::ConstantTimeEq;

#[derive(Clone, Deserialize, Serialize)]
struct Grant {
    repository: String,
    actions: Vec<String>,
}

#[derive(Clone, Serialize)]
struct Identity {
    #[serde(skip)]
    version: String,
    #[serde(skip)]
    id: String,
    name: String,
    admin: bool,
    grants: Vec<Grant>,
}
impl Identity {
    fn allows(&self, repo: &str, action: &str) -> bool {
        self.admin
            || self
                .grants
                .iter()
                .any(|g| g.repository == repo && g.actions.iter().any(|a| a == action))
    }
    fn require_admin(&self) -> ApiResult<()> {
        self.admin.then_some(()).ok_or(Code::FORBIDDEN)
    }
}

async fn authenticate(db: &Db, headers: &HeaderMap) -> ApiResult<Identity> {
    if !headers.contains_key("authorization") {
        return session::authenticate(db, headers).await;
    }
    let (name, key) = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|v| v.split_once(':'))
        .ok_or(Code::UNAUTHORIZED)?;
    check_key(db, name, key).await
}
async fn check_key(db: &Db, name: &str, key: &str) -> ApiResult<Identity> {
    if name.is_empty()
        || name.len() > 255
        || !(43..=128).contains(&key.len())
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(Code::UNAUTHORIZED);
    }
    let rec = db.read("accounts", name).await?.ok_or(Code::UNAUTHORIZED)?;
    let user = &rec["data"];
    let actual = sha(json!([db.tenant, name, key]).to_string());
    let expected = user["verifier"].as_str().unwrap_or_default();
    if !bool::from(actual.as_bytes().ct_eq(expected.as_bytes())) || user["active"] != true {
        return Err(Code::UNAUTHORIZED);
    }
    identity(name, &rec)
}
fn identity(name: &str, rec: &Value) -> ApiResult<Identity> {
    let user = &rec["data"];
    if user["active"] != true {
        return Err(Code::UNAUTHORIZED);
    }
    Ok(Identity {
        version: rec["version"]
            .as_str()
            .ok_or(Code::SERVICE_UNAVAILABLE)?
            .into(),
        id: user["sourceId"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| {
                uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, name.as_bytes()).to_string()
            }),
        name: name.into(),
        admin: user["admin"] == true,
        grants: serde_json::from_value(user["grants"].clone()).map_err(unavailable)?,
    })
}

async fn authorize(State(db): State<Db>, mut req: Request, next: Next) -> ApiResult<Response> {
    let user = authenticate(&db, req.headers()).await?;
    req.extensions_mut().insert(user);
    Ok(next.run(req).await)
}
async fn ready(State(db): State<Db>) -> ApiResult<Code> {
    db.ready().await?;
    Ok(Code::OK)
}

/// Build the complete Axum application. Split out so tests can verify every
/// route merge (Axum panics at construction time on overlapping patterns).
pub(crate) fn app(db: Db) -> anyhow::Result<Router> {
    let routes = Router::new()
        .merge(models::router())
        .merge(hub::router())
        .route(
            "/api/v1/admin/registry-mode",
            get(registry_mode::status).put(registry_mode::change),
        )
        .route("/api/v1/containers", get(oci::overview).post(oci::update))
        .route("/api/v1/containers/evidence", get(oci::evidence))
        .route("/api/v1/containers/manifest", get(oci::manifest))
        .route(
            "/api/v1/me",
            get(|Extension(user): Extension<Identity>| async move { Json(user) }),
        )
        .route("/api/v1/auth/me", get(session::me))
        .route("/api/v1/search/quick", get(search::quick))
        .route("/artifactory/api/search/artifact", get(search::artifact))
        .route("/api/v1/jobs", get(jobs::list).post(jobs::enqueue))
        .route("/api/v1/supply-chain", get(jobs::revisions))
        .route("/api/v1/jobs/{id}", get(jobs::get_job))
        .route("/api/v1/supply-chain/{revision}/{kind}", get(jobs::report))
        .route(
            "/artifactory/{repo}/{*path}",
            get(files::download)
                .put(files::upload)
                .delete(files::delete),
        )
        .route(
            "/api/v1/repositories/{repo}/download/{*path}",
            get(files::download),
        )
        .route(
            "/api/v1/repositories/{repo}/artifacts/{*path}",
            axum::routing::put(files::upload),
        )
        .route_layer(middleware::from_fn_with_state(db.clone(), authorize))
        .merge(models::ticket_router())
        .merge(hub::public_router())
        .merge(oci::routes())
        .route("/api/v1/auth/login", post(session::login))
        .route("/api/v1/auth/logout", post(session::logout))
        .route("/api/v1/auth/refresh", post(session::refresh))
        .merge(oidc::router()?)
        .route("/artifactory/api/system/ping", get(|| async { "OK" }))
        .route("/readyz", get(ready))
        .route("/health", get(|| async { Code::OK }))
        .layer(middleware::from_fn_with_state(
            db.clone(),
            registry_mode::guard,
        ))
        .layer(middleware::map_response(|mut res: Response| async move {
            res.headers_mut().insert(
                "cache-control",
                axum::http::HeaderValue::from_static("private, no-store"),
            );
            res.headers_mut().insert(
                "x-content-type-options",
                axum::http::HeaderValue::from_static("nosniff"),
            );
            res
        }))
        .with_state(db);
    Ok(routes)
}

pub async fn serve(
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    let db = db::Connection::configured()?;
    let port = std::env::var("ARSENAL_PORT")
        .unwrap_or_else(|_| "8080".into())
        .parse::<u16>()?;
    let routes = app(db)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    eprintln!(
        "Arsenal IndentiaDB listening on http://{}",
        listener.local_addr()?
    );
    axum::serve(listener, routes)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_route_merges_without_conflicts() {
        let db = db::test_db();
        let _ = app(db).expect("the full router builds");
    }
}
