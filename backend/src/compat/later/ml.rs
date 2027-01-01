//! JFrog ML / AI Catalog absence (REQ-AI-004, ML half of REQ-LATER-MISC-042).
//!
//! The trial has no JFrog ML control plane and no AI Catalog entitlement:
//! - `/ml/core/api/v1/mcp-registry/custom-server` (any method) answers `401`
//!   with an empty body to every caller (anonymous, Basic, admin token) while
//!   `ai_catalog.enabled` is off. With the switch on, the MCP Registry of
//!   [`super::mcp_registry`] serves it ([LATER], REQ-AI-005, 010..012).
//! - Every other `/ml/core/...` path answers `404` with an empty body (e.g.
//!   `/ml/core/api/v1/shadow-ai`).
//! - Every other `/ml/...` path (the ML API root `/ml/api/...` included)
//!   answers the router 404.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::any;
use axum::Router;

use super::edge::{empty, router_404};
use super::settings;
use crate::api::SharedState;

/// The AI Catalog MCP Registry route.
pub const CUSTOM_SERVER: &str = "/ml/core/api/v1/mcp-registry/custom-server";

/// Answer of the custom-server route while the AI Catalog is not entitled.
pub fn custom_server_disabled() -> Response {
    empty(StatusCode::UNAUTHORIZED)
}

/// Unknown `/ml/core` path: `404`, empty body.
pub fn ml_core_404() -> Response {
    empty(StatusCode::NOT_FOUND)
}

async fn custom_server(State(state): State<SharedState>, req: Request) -> Response {
    if settings::ai_catalog_enabled(&state.db).await {
        super::mcp_registry::serve(&state, req).await
    } else {
        custom_server_disabled()
    }
}

/// Routes merged into [`super::edge_routes`].
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(CUSTOM_SERVER, any(custom_server))
        .route(&format!("{CUSTOM_SERVER}/{{*rest}}"), any(custom_server))
        .route("/ml/core", any(|| async { ml_core_404() }))
        .route("/ml/core/", any(|| async { ml_core_404() }))
        .route("/ml/core/{*rest}", any(|| async { ml_core_404() }))
        .route("/ml", any(|| async { router_404() }))
        .route("/ml/", any(|| async { router_404() }))
        .route("/ml/{*rest}", any(|| async { router_404() }))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::edge::tests::parts;
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use tower::ServiceExt;

    async fn call(method: Method, path: &str, auth: Option<&str>) -> (StatusCode, String, String) {
        let mut req = Request::builder().method(method).uri(path);
        if let Some(a) = auth {
            req = req.header(header::AUTHORIZATION, a);
        }
        let app: Router = routes().with_state(crate::compat::tests::test_state());
        let resp = app
            .oneshot(req.body(Body::from("{}")).unwrap())
            .await
            .unwrap();
        let (status, ctype, body) = parts(resp).await;
        (status, ctype.unwrap_or_default(), body)
    }

    #[tokio::test]
    async fn custom_server_answers_an_empty_401_while_the_catalog_is_off() {
        let resp = custom_server_disabled();
        let (status, ctype, body) = parts(resp).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(ctype.is_none());
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn custom_server_route_fails_closed_without_a_database() {
        // The test pool is never reachable (each call waits out the pool's
        // acquire timeout, so one call only): the switch reads as its default
        // (off), and the caller gets the empty 401.
        let (status, _, body) = call(Method::POST, CUSTOM_SERVER, Some("Bearer x.y.z")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn unknown_ml_core_paths_answer_an_empty_404() {
        for path in [
            "/ml/core",
            "/ml/core/api/v1/shadow-ai",
            "/ml/core/api/v1/ep-unknown-path",
        ] {
            let (status, ctype, body) = call(Method::GET, path, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert!(ctype.is_empty(), "{path}: {ctype}");
            assert!(body.is_empty(), "{path}");
        }
    }

    #[tokio::test]
    async fn other_ml_paths_answer_the_router_404() {
        for path in [
            "/ml",
            "/ml/api/v1/models",
            "/ml/api/v1/feature-sets",
            "/ml/ep-unknown-path",
        ] {
            let (status, ctype, body) =
                call(Method::GET, path, Some("Basic YWRtaW46cGFzc3dvcmQ=")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert_eq!(ctype, "text/plain; charset=utf-8");
            assert_eq!(body, "404 page not found");
        }
    }
}
