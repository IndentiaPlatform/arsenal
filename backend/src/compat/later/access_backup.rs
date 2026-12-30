//! Access configuration backup (REQ-LATER-MISC-039).
//!
//! The hosted original refuses the Access backup export to everyone, admin
//! tokens included: `POST /access/api/v1/system/backup/export` answers `403`
//! `{"errors":[{"code":"FORBIDDEN","message":"Forbidden"}]}`, and any other
//! method on the route answers `405` `METHOD_NOT_ALLOWED`. The import
//! counterpart is not served (it needs a dedicated instance).
//!
//! Anonymous callers never get here: the compat auth layer answers them.

use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use serde_json::json;

use crate::compat::error::AccessError;

/// The export route.
pub const PATH: &str = "/access/api/v1/system/backup/export";

/// The answer for `method` on [`PATH`].
pub fn answer(method: &Method) -> Response {
    if method == Method::POST {
        // Exactly `{code, message}`: the original sends no `detail` here.
        (
            StatusCode::FORBIDDEN,
            Json(json!({"errors": [{"code": "FORBIDDEN", "message": "Forbidden"}]})),
        )
            .into_response()
    } else {
        AccessError::new(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").into_response()
    }
}

async fn handler(method: Method) -> Response {
    answer(&method)
}

/// Routes behind the compat auth layer.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route(PATH, any(handler))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    async fn call(method: Method) -> (StatusCode, Value) {
        let app: Router = routes();
        let resp = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(PATH)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)] // test: tiny bounded body
        let body = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn export_is_forbidden() {
        let (s, v) = call(Method::POST).await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        assert_eq!(
            v,
            json!({"errors":[{"code":"FORBIDDEN","message":"Forbidden"}]})
        );
    }

    #[tokio::test]
    async fn other_methods_are_not_allowed() {
        for m in [Method::GET, Method::PUT, Method::DELETE] {
            let (s, v) = call(m).await;
            assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
            assert_eq!(v["errors"][0]["code"], "METHOD_NOT_ALLOWED");
        }
    }
}
