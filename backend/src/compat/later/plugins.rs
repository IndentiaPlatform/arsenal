//! User plugins switched off (REQ-WORKERS-011, REQ-LATER-MISC-027).
//!
//! The original runs with the user plugin infrastructure disabled: every
//! plugin route answers `400` with one error entry, "Plugin infrastructure is
//! disabled.". Two routes validate their input first:
//! - `GET /api/plugins/build/staging/<strategy>` refuses a missing
//!   `buildName` with "Build name cannot be empty." (only `GET` is routed, so
//!   `POST` answers `405`);
//! - `POST /api/plugins/build/promote/<promotion>/<build>/<number>` looks the
//!   build up first and answers `403` "User is not authorized to access build
//!   info" for a build that does not exist (also for an admin). For an
//!   existing build it reaches the disabled infrastructure (`400`), which the
//!   original could not show because its probe build never existed.
//!
//! All routes sit behind the compat auth layer (anonymous callers get its
//! `401`). The plugin list and download are the access wave's
//! `platform/maintenance.rs` (merged at PLAN R.2).

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;

/// Message of every plugin route while the infrastructure is off.
pub const DISABLED: &str = "Plugin infrastructure is disabled.";
/// Staging without a build name.
pub const NO_BUILD_NAME: &str = "Build name cannot be empty.";
/// Promotion of a build the caller cannot see (or that does not exist).
pub const NO_BUILD_ACCESS: &str = "User is not authorized to access build info";

/// `400` "Plugin infrastructure is disabled.".
pub fn disabled() -> Response {
    ArtifactoryError::bad_request(DISABLED).into_response()
}

/// Answer of the build staging route for its query string.
pub fn staging_answer(query: &HashMap<String, String>) -> Response {
    match query.get("buildName").map(|s| s.trim()) {
        Some(name) if !name.is_empty() => disabled(),
        _ => ArtifactoryError::bad_request(NO_BUILD_NAME).into_response(),
    }
}

/// Answer of a promotion plugin call, given whether the build exists.
pub fn promote_answer(build_exists: bool) -> Response {
    if build_exists {
        disabled()
    } else {
        ArtifactoryError::forbidden(NO_BUILD_ACCESS).into_response()
    }
}

async fn staging(Query(query): Query<HashMap<String, String>>) -> Response {
    staging_answer(&query)
}

async fn promote(
    State(state): State<SharedState>,
    Path((_promotion, build, number)): Path<(String, String, String)>,
) -> Response {
    let found: Result<Option<i32>, arsenal_store::Error> = arsenal_store::query_scalar(
        "SELECT 1 FROM compat_build_info WHERE name = $1 AND number = $2",
    )
    .bind(&build)
    .bind(&number)
    .fetch_optional(&state.db)
    .await;
    match found {
        Ok(row) => promote_answer(row.is_some()),
        Err(e) => {
            tracing::error!("plugin promote build lookup failed: {e}");
            ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
                .into_response()
        }
    }
}

/// Routes behind the compat auth layer, merged by [`super::routes`].
pub fn routes() -> Router<SharedState> {
    let off = || async { disabled() };
    Router::new()
        // `GET plugins` and `plugins/download/:name` are the access wave's
        // `platform/maintenance.rs` (same 400, admin only; R.2).
        .route("/artifactory/api/plugins/build/promote", get(off))
        .route(
            "/artifactory/api/plugins/build/staging/{strategy}",
            get(staging),
        )
        .route(
            "/artifactory/api/plugins/build/promote/{promotion}/{build}/{number}",
            post(promote),
        )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::edge::tests::parts;
    use crate::compat::tests::test_state;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use serde_json::Value;
    use tower::ServiceExt;

    async fn call(method: Method, path: &str) -> (StatusCode, Value) {
        let app: Router = routes().with_state(test_state());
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
        let (status, _, body) = parts(resp).await;
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    fn assert_one_error(v: &Value, status: u16, message: &str) {
        let errors = v["errors"].as_array().expect("errors array");
        assert_eq!(errors.len(), 1, "{v}");
        assert_eq!(errors[0]["status"], status);
        assert_eq!(errors[0]["message"], message);
    }

    #[tokio::test]
    async fn plugin_routes_answer_disabled_with_one_error() {
        for p in ["/artifactory/api/plugins/build/promote"] {
            let (status, v) = call(Method::GET, p).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{p}");
            assert_one_error(&v, 400, DISABLED);
        }
    }

    #[tokio::test]
    async fn staging_checks_the_build_name_first() {
        let base = "/artifactory/api/plugins/build/staging/strategy-x";
        for q in [
            "",
            "?buildNumber=1",
            "?buildName=&buildNumber=1",
            "?buildName=%20",
        ] {
            let (status, v) = call(Method::GET, &format!("{base}{q}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{q}");
            assert_one_error(&v, 400, NO_BUILD_NAME);
        }
        let (status, v) = call(Method::GET, &format!("{base}?buildName=b&buildNumber=1")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_one_error(&v, 400, DISABLED);
    }

    #[tokio::test]
    async fn staging_is_get_only() {
        let (status, _) = call(
            Method::POST,
            "/artifactory/api/plugins/build/staging/s?buildName=b&buildNumber=1",
        )
        .await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    }

    #[test]
    fn promote_refuses_an_unknown_build_and_reaches_the_switch_otherwise() {
        assert_eq!(promote_answer(false).status(), StatusCode::FORBIDDEN);
        assert_eq!(promote_answer(true).status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn promote_body_names_the_build_info_refusal() {
        let resp = promote_answer(false);
        let (_, _, body) = parts(resp).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_one_error(&v, 403, NO_BUILD_ACCESS);
    }
}
