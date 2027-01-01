//! npm web login without a web login flow (REQ-LATER-MISC-042).
//!
//! `npm login --auth-type=web` starts with `POST <registry>/-/v1/login`. The
//! original offers no web login flow on its npm repositories: that call
//! answers `401` `{"errors":[{"status":401,"message":"Unauthorized"}]}`, even
//! with admin credentials, so the client falls back to the legacy
//! `PUT -/user/org.couchdb.user:<name>` login (served by the npm format).
//!
//! The route sits behind the compat auth layer and is static, so it wins over
//! the `/artifactory/*rest` content dispatch (which answered `405`).

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;

use crate::compat::error::ArtifactoryError;

/// The npm web login entry point under a repository.
pub const PATH: &str = "/artifactory/api/npm/{repo_key}/-/v1/login";

/// The refusal every web login attempt gets.
pub fn unauthorized() -> Response {
    ArtifactoryError::new(StatusCode::UNAUTHORIZED, "Unauthorized").into_response()
}

/// Routes behind the compat auth layer, merged by [`super::routes`].
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route(PATH, post(|| async { unauthorized() }))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::edge::tests::parts;
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use serde_json::Value;
    use tower::ServiceExt;

    async fn call(method: Method, path: &str, auth: Option<&str>) -> (StatusCode, String) {
        let mut req = Request::builder().method(method).uri(path);
        if let Some(a) = auth {
            req = req.header(header::AUTHORIZATION, a);
        }
        let resp = routes::<()>()
            .oneshot(req.body(Body::from(r#"{"hostname":"entrepot"}"#)).unwrap())
            .await
            .unwrap();
        let (status, _, body) = parts(resp).await;
        (status, body)
    }

    #[tokio::test]
    async fn web_login_answers_401_unauthorized_even_for_an_admin() {
        for auth in [None, Some("Basic YWRtaW46cGFzc3dvcmQ=")] {
            let (status, body) = call(
                Method::POST,
                "/artifactory/api/npm/npm-local/-/v1/login",
                auth,
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            let v: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["errors"][0]["status"], 401);
            assert_eq!(v["errors"][0]["message"], "Unauthorized");
        }
    }

    #[tokio::test]
    async fn neighbouring_npm_paths_are_not_claimed() {
        for p in [
            "/artifactory/api/npm/npm-local/-/v1/search",
            "/artifactory/api/npm/npm-local/-/v1/login/cli/abc",
            "/artifactory/api/npm/npm-local/lodash",
        ] {
            let (status, _) = call(Method::POST, p, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{p}");
        }
    }
}
