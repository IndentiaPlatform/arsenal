//! Plan task 8.1 (REQ-PLATFORM-001, REQ-PLATFORM-002): platform probes and
//! the Artifactory service identity.
//!
//! - `GET /artifactory/api/v1/system/{liveness,readiness}`: `{code:"OK"}`,
//!   anonymous (readiness probes the database, `503 {code:"ERROR"}` when it
//!   is down; the same handlers as the Access probes).
//! - `GET /router/api/v1/system/health`: `{status:"HEALTHY"}` with the
//!   services this server plays, anonymous.
//! - `GET /artifactory/api/system/service_id`: text `jfrt@artifact-keeper`,
//!   anonymous.
//! - [`version_header`]: every `/artifactory` response carries
//!   `X-JFrog-Version: Artifactory/<version> <revision>`, the values
//!   `GET /artifactory/api/system/version` reports.
//!
//! The Artifactory-shaped header, service id and version document are a
//! wire-protocol compatibility surface for unmodified Artifactory clients,
//! not a claim of origin or affiliation. See `docs/compatibility.md` and the
//! trademark section of `NOTICE`; do not remove the disclaimers or add
//! vendor logos alongside these identifiers.
//!
//! The anonymous entries are in `anonymous.rs`; nothing here writes.

use axum::{
    extract::Request,
    http::{header, HeaderName, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::access::system::{liveness, readiness, SERVICE_ID as ACCESS_SERVICE_ID};
use crate::compat::system::ARTIFACTORY_VERSION;

/// The Artifactory service id.
pub const SERVICE_ID: &str = "jfrt@artifact-keeper";

/// Name of the version header.
pub const VERSION_HEADER: HeaderName = HeaderName::from_static("x-jfrog-version");

/// The routes of plan task 8.1.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/v1/system/liveness", get(liveness))
        .route("/artifactory/api/v1/system/readiness", get(readiness))
        .route("/artifactory/api/system/service_id", get(service_id))
        .route("/router/api/v1/system/health", get(router_health))
}

async fn service_id() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        SERVICE_ID,
    )
        .into_response()
}

/// The router health document.
pub fn router_health_doc() -> Value {
    let service = |id: &str| json!({ "service_id": id, "state": "HEALTHY" });
    json!({
        "router": { "node_id": super::readouts::NODE_ID, "state": "HEALTHY" },
        "services": [service(SERVICE_ID), service(ACCESS_SERVICE_ID)],
        "status": "HEALTHY",
    })
}

async fn router_health() -> Json<Value> {
    Json(router_health_doc())
}

/// `Artifactory/<version> <revision>`.
pub fn version_header_value() -> String {
    format!(
        "Artifactory/{ARTIFACTORY_VERSION} {}",
        crate::build_info::short_sha()
    )
}

/// Whether `path` is in the Artifactory URL space.
fn is_artifactory_path(path: &str) -> bool {
    path == "/artifactory" || path.starts_with("/artifactory/")
}

/// Response layer: stamp [`VERSION_HEADER`] on every `/artifactory`
/// response (also errors and `401`s), keeping a value a handler set.
pub async fn version_header(request: Request, next: Next) -> Response {
    let artifactory = is_artifactory_path(request.uri().path());
    let mut resp = next.run(request).await;
    if artifactory && !resp.headers().contains_key(&VERSION_HEADER) {
        if let Ok(v) = HeaderValue::from_str(&version_header_value()) {
            resp.headers_mut().insert(VERSION_HEADER, v);
        }
    }
    resp
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::middleware;
    use tower::ServiceExt;

    #[test]
    fn service_id_is_a_jfrt_id() {
        let rest = SERVICE_ID.strip_prefix("jfrt@").unwrap();
        assert!(rest.chars().next().unwrap().is_ascii_alphanumeric());
    }

    #[test]
    fn router_health_is_healthy_and_lists_the_services() {
        let doc = router_health_doc();
        assert_eq!(doc["status"], "HEALTHY");
        let ids: Vec<&str> = doc["services"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["service_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, [SERVICE_ID, ACCESS_SERVICE_ID]);
    }

    #[test]
    fn version_header_matches_the_version_document() {
        let v = version_header_value();
        assert_eq!(
            v,
            format!(
                "Artifactory/{} {}",
                ARTIFACTORY_VERSION,
                crate::build_info::short_sha()
            )
        );
    }

    async fn header_on(path: &str) -> Option<String> {
        let app: Router = Router::new()
            .route("/{*rest}", get(|| async { StatusCode::UNAUTHORIZED }))
            .layer(middleware::from_fn(version_header));
        let resp = app
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        resp.headers()
            .get(VERSION_HEADER)
            .map(|v| v.to_str().unwrap().to_string())
    }

    #[tokio::test]
    async fn header_only_on_artifactory_paths_and_also_on_errors() {
        assert_eq!(
            header_on("/artifactory/api/system/version").await,
            Some(version_header_value())
        );
        assert!(header_on("/artifactory").await.is_some());
        assert_eq!(header_on("/artifactoryx/a").await, None);
        assert_eq!(header_on("/access/api/v1/system/ping").await, None);
    }

    #[test]
    fn probes_are_on_the_anonymous_table() {
        use axum::http::Method;
        for p in [
            "/artifactory/api/v1/system/liveness",
            "/artifactory/api/v1/system/readiness",
            "/artifactory/api/system/service_id",
            "/router/api/v1/system/health",
        ] {
            assert!(super::super::anonymous::may_reach(&Method::GET, p), "{p}");
            assert!(!super::super::anonymous::may_reach(&Method::POST, p), "{p}");
        }
    }
}
