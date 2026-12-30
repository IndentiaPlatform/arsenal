//! Package reroute (PTC) without the entitlement (REQ-LATER-MISC-023).
//!
//! The original trial lacks the package-reroute entitlement, so every call to
//! the reroute entry point (`/artifactory/api/package-reroute`, its router
//! alias `/package-reroute`) and to its registry configuration
//! (`.../package-reroute/config[/<type>]`) answers `403` with the entitlement
//! message, whatever the method and query. The 024/025/028 probes see that
//! `403` and SKIP, as on the original; AF-CLEANUP-013 skips on it too.
//!
//! These routes sit behind the compat auth layer: an anonymous caller gets
//! the layer's `401` (REQ-ACCESS-120) before the entitlement check.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;

use crate::compat::error::ArtifactoryError;

pub const NOT_ENTITLED: &str =
    "Package reroute is not available under the current license or entitlement.";

/// The entitlement refusal every package-reroute call gets.
pub fn not_entitled() -> Response {
    ArtifactoryError::new(StatusCode::FORBIDDEN, NOT_ENTITLED).into_response()
}

/// The paths of the reroute service: entry point and configuration, under
/// `/artifactory/api` and the router alias.
pub const PATHS: &[&str] = &[
    "/artifactory/api/package-reroute",
    "/artifactory/api/package-reroute/{*rest}",
    "/package-reroute",
    "/package-reroute/{*rest}",
];

/// Whether `path` belongs to the reroute service. These paths skip the
/// instance CORS layer (see [`super::bypasses_cors`]), which would answer
/// `OPTIONS` itself: the original refuses `OPTIONS` with the same `403`.
pub fn owns_path(path: &str) -> bool {
    ["/artifactory/api/package-reroute", "/package-reroute"]
        .iter()
        .any(|base| match path.strip_prefix(base) {
            Some(rest) => rest.is_empty() || rest.starts_with('/'),
            None => false,
        })
}

/// Routes behind the compat auth layer, merged by [`super::routes`].
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    PATHS.iter().fold(Router::new(), |r, p| {
        r.route(p, any(|| async { not_entitled() }))
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::edge::tests::parts;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use serde_json::Value;
    use tower::ServiceExt;

    async fn call(method: Method, path: &str) -> (StatusCode, String) {
        let resp = routes::<()>()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let (status, _, body) = parts(resp).await;
        (status, body)
    }

    #[tokio::test]
    async fn every_reroute_call_answers_the_entitlement_403() {
        let lodash = "?url=https%3A%2F%2Fregistry.npmjs.org%2Flodash";
        let paths = [
            "/artifactory/api/package-reroute".to_owned(),
            format!("/artifactory/api/package-reroute{lodash}"),
            "/artifactory/api/package-reroute/config".to_owned(),
            "/artifactory/api/package-reroute/config/npm".to_owned(),
            "/package-reroute".to_owned(),
            format!("/package-reroute{lodash}"),
        ];
        for path in &paths {
            for m in [
                Method::GET,
                Method::HEAD,
                Method::POST,
                Method::PUT,
                Method::DELETE,
                Method::OPTIONS,
            ] {
                let (status, body) = call(m.clone(), path).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{m} {path}");
                if m == Method::HEAD {
                    // A HEAD answer carries no body; axum 0.8 strips it in the
                    // router, as hyper always did on the wire.
                    assert!(body.is_empty(), "{m} {path}: {body}");
                    continue;
                }
                let v: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(v["errors"][0]["status"], 403);
                assert_eq!(v["errors"][0]["message"], NOT_ENTITLED);
            }
        }
    }

    #[test]
    fn owns_exactly_the_reroute_paths() {
        for p in [
            "/artifactory/api/package-reroute",
            "/artifactory/api/package-reroute/config/npm",
            "/package-reroute",
            "/package-reroute/",
        ] {
            assert!(owns_path(p), "{p}");
        }
        for p in [
            "/artifactory/api/package-rerouted",
            "/package-reroutex",
            "/artifactory/api/repositories",
        ] {
            assert!(!owns_path(p), "{p}");
        }
    }

    #[tokio::test]
    async fn neighbouring_paths_are_not_claimed() {
        let (status, _) = call(Method::GET, "/artifactory/api/package-rerouted").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
