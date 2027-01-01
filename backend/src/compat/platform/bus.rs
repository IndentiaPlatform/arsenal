//! Plan task 9.5 (REQ-PLATFORM-046, 047, 055, 056): the event bus.
//!
//! This server runs no broker; the bus is service-to-service only and no
//! service token exists, so every route but the two health probes refuses.
//!
//! - `GET /jfbus/system/health/{liveness,readiness}`: `{"status":"UP"}` as
//!   a Spring Boot actuator document, without credentials (anonymous table).
//!   Served here.
//! - Every other `/jfbus` path is the token gate of
//!   [`crate::compat::later::jfbus`] (merged at R.2: it was registered twice):
//!   no token or Basic `401 AUTH_001`, metrics with a user token
//!   `401 AUTH_005`, any other route `403 AUTH_002` with the request path and
//!   the token's scopes.

use axum::{
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::json;

/// The prefix of the event bus.
pub const PREFIX: &str = "/jfbus";

const ACTUATOR_JSON: &str = "application/vnd.spring-boot.actuator.v3+json";

/// The health probes of the event bus.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/jfbus/system/health/liveness", get(health))
        .route("/jfbus/system/health/readiness", get(health))
}

async fn health() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, ACTUATOR_JSON)],
        Json(json!({ "status": "UP" })),
    )
        .into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    #[tokio::test]
    async fn health_probes_are_up_without_credentials() {
        for p in ["liveness", "readiness"] {
            let app: Router = routes();
            let req = Request::get(format!("/jfbus/system/health/{p}"))
                .body(Body::empty())
                .unwrap();
            let resp = app.oneshot(req).await.unwrap();
            assert_eq!(resp.headers()[header::CONTENT_TYPE], ACTUATOR_JSON);
            let status = resp.status();
            #[allow(clippy::disallowed_methods)]
            // STREAMING-EXEMPT: test reads a small, bounded body
            let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
            let doc: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(status, StatusCode::OK);
            assert_eq!(doc["status"], "UP");
        }
    }
}
