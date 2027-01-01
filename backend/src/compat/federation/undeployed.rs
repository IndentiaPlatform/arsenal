//! Federation surfaces a single cloud JPD does not deploy (plan 11.8;
//! REQ-FEDERATION-025).
//!
//! - `/pfed`, `/mc` and `/bridge-client`: every path answers the platform
//!   router's `404` text `404 page not found` (the service is absent).
//! - `GET /rtfs/api/v1/metrics`: the edge proxy's `406` HTML page.
//! - `$AF/api/v1/unifiedevent/...`: the Artifactory `404` "Not Found".
//!
//! The cold-storage pairing refusal lives with the other pairing routes in
//! [`super::trust`]. Stateless: nothing is read or written.

use axum::{
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get},
    Router,
};

use crate::compat::error::ArtifactoryError;

/// Top-level prefixes of services this deployment does not run.
pub const PREFIXES: [&str; 3] = ["/pfed", "/mc", "/bridge-client"];

/// The router's answer for a service that is not deployed.
pub const PAGE_NOT_FOUND: &str = "404 page not found\n";

/// The edge proxy's `406` page.
pub const NOT_ACCEPTABLE_PAGE: &str = "<html>\r\n<head><title>406 Not Acceptable</title></head>\r\n\
<body>\r\n<center><h1>406 Not Acceptable</h1></center>\r\n<hr><center>nginx</center>\r\n</body>\r\n</html>\r\n";

/// The routes of this module. Generic over the state so tests can build it
/// bare.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    prefix_routes().merge(authenticated_routes())
}

/// The [`PREFIXES`] routes. The platform router answers them before any
/// authentication, so they are merged outside the compat auth layer
/// (`compat::later::absent`, R.1: anonymous gets the 404 too).
pub fn prefix_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    PREFIXES.iter().fold(Router::new(), |r, prefix| {
        r.route(prefix, any(page_not_found))
            .route(&format!("{prefix}/"), any(page_not_found))
            .route(&format!("{prefix}/{{*rest}}"), any(page_not_found))
    })
}

/// The routes behind the compat auth layer ([`super::routes`]).
pub fn authenticated_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/rtfs/api/v1/metrics", get(not_acceptable))
        .route(
            "/artifactory/api/v1/unifiedevent",
            any(unified_event_not_found),
        )
        .route(
            "/artifactory/api/v1/unifiedevent/{*rest}",
            any(unified_event_not_found),
        )
}

async fn page_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        PAGE_NOT_FOUND,
    )
        .into_response()
}

async fn not_acceptable() -> Response {
    (
        StatusCode::NOT_ACCEPTABLE,
        [(header::CONTENT_TYPE, "text/html")],
        NOT_ACCEPTABLE_PAGE,
    )
        .into_response()
}

async fn unified_event_not_found() -> ArtifactoryError {
    ArtifactoryError::not_found("Not Found")
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    async fn call(method: &str, path: &str) -> (StatusCode, String, String) {
        let app: Router = routes();
        let resp = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, ct, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn undeployed_services_answer_page_not_found() {
        for path in [
            "/pfed",
            "/pfed/",
            "/pfed/api/v1/federations",
            "/pfed/api/v1/jpd",
            "/pfed/api/v1/entity-status/summary",
            "/mc/api/v1/system/ping",
            "/mc/api/v1/jpds",
            "/mc/api/v1/buckets",
            "/bridge-client/api/v1/system/ping",
        ] {
            for method in ["GET", "POST", "DELETE"] {
                let (status, ct, body) = call(method, path).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
                assert!(ct.starts_with("text/plain"), "{path}: {ct}");
                assert_eq!(body.trim_end(), "404 page not found", "{path}");
            }
        }
    }

    #[tokio::test]
    async fn prefixes_match_whole_segments_only() {
        // `/mc` must not swallow the native `/mcp` routes.
        for path in ["/mcp/pending-summary", "/pfedx", "/bridge-clients/a"] {
            let (status, _, body) = call("GET", path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert_ne!(body.trim_end(), "404 page not found", "{path}");
        }
    }

    #[tokio::test]
    async fn rtfs_metrics_is_not_acceptable() {
        let (status, ct, body) = call("GET", "/rtfs/api/v1/metrics").await;
        assert_eq!(status, StatusCode::NOT_ACCEPTABLE);
        assert!(ct.starts_with("text/html"));
        assert!(body.contains("<title>406 Not Acceptable</title>"));
    }

    #[tokio::test]
    async fn unified_event_registration_is_not_found() {
        for (method, path) in [
            ("GET", "/artifactory/api/v1/unifiedevent/registration/ev/c"),
            (
                "DELETE",
                "/artifactory/api/v1/unifiedevent/registration/ev/c",
            ),
            ("POST", "/artifactory/api/v1/unifiedevent/registration"),
        ] {
            let (status, _, body) = call(method, path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["errors"][0]["status"], 404);
            assert_eq!(v["errors"][0]["message"], "Not Found");
        }
    }
}
