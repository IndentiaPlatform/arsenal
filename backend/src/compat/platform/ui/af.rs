//! Artifactory web-UI routes (plan task 12.3): the `/artifactory/ui/...`
//! base, its gateway mirror and the UI's flat error body.
//!
//! The original's web UI reaches Artifactory's UI API at
//! `/ui/api/v1/ui/<view>` through the gateway, and the same views answer
//! directly at `/artifactory/ui/<view>`. [`af_route`] registers one method
//! router under both, as [`super::ui_route`] does for the Access views.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::MethodRouter,
    Json, Router,
};
use serde_json::json;

use super::GATEWAY;

/// The Artifactory UI base.
pub const AF_UI: &str = "/artifactory/ui";

/// The answer of a view the fork registers but does not serve: the Set-Me-Up
/// and info-tab helpers for an existing repository.
pub const NOT_SERVED: &str = "Not implemented: this web-UI view is not served";

/// Register `method_router` at `/artifactory/ui<path>` and at the gateway's
/// `/ui/api/v1/ui<path>`.
pub(crate) fn af_route<S: Clone + Send + Sync + 'static>(
    router: Router<S>,
    path: &str,
    method_router: MethodRouter<S>,
) -> Router<S> {
    debug_assert!(path.starts_with('/'));
    router
        .route(&format!("{AF_UI}{path}"), method_router.clone())
        .route(&format!("{GATEWAY}/ui{path}"), method_router)
}

/// The UI's flat error `{"error": message}`.
pub fn flat(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::platform::tests::status_of;
    use axum::routing::get;

    #[tokio::test]
    async fn af_route_answers_under_both_bases() {
        let app: Router = af_route(Router::new(), "/x", get(|| async { "x" }));
        for path in ["/artifactory/ui/x", "/ui/api/v1/ui/x"] {
            assert_eq!(status_of(app.clone(), "GET", path).await, StatusCode::OK);
        }
        assert_eq!(
            status_of(app, "GET", "/ui/api/v1/x").await,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn flat_is_a_single_error_field() {
        let r = flat(StatusCode::BAD_REQUEST, "m");
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        #[allow(clippy::disallowed_methods)]
        let b = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        assert_eq!(b.as_ref(), br#"{"error":"m"}"#);
    }
}
