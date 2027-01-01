//! Plan task 10.5 (REQ-PLATFORM-058, 067, 075, 078): signed-URL limits and
//! the routes that only a cloud dashboard identity may use.
//!
//! - `POST .../api/signed/url`: the limits of REQ-PLATFORM-058. The caller
//!   must be an authenticated admin (anonymous `401`; any other user `403`
//!   "This operation is only allowed for users with manage permissions",
//!   the original's text). A body without `repo_path` answers `400`
//!   "Path cannot be empty."; `valid_for_secs` above [`MAX_VALID_FOR_SECS`]
//!   `400` "URL maximum validity period is 31536000 seconds". The minting
//!   itself is REQ-LATER-MISC-001 and not built: a valid request answers
//!   `501`, so nothing is ever minted.
//! - Load healer and the two trigger routes (`GET`, and the dashboard's
//!   `POST`/`PUT`): the fork has no dashboard identity, so an admin gets
//!   `403` "Only dashboard users can ..." (REQ-PLATFORM-067).
//! - `PUT .../system/property/update` and `DELETE .../system/property/delete`:
//!   an admin gets `403`; the fork offers no property mutation
//!   (REQ-PLATFORM-075).
//! - `POST .../system/service/registry` ([`register_service`], wired next to
//!   the `GET` read-out in `readouts.rs`): non-admin `403` (REQ-PLATFORM-078).
//!   The fork has no platform service registry, so an admin gets `400`
//!   instead of the original's empty `200` (REQ-PLATFORM-084, not tested):
//!   answering success would claim a registration that never happens.
//!
//! Every route needs an admin ([`CompatAdmin`]) except the signed-URL route,
//! which carries its own refusal text. Nothing here reads or writes the
//! database.

use axum::{
    routing::{delete, get, put},
    Router,
};
use serde_json::Value;

use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;

const API: &str = "/artifactory/api";

/// The configured maximum signed-URL validity (the original's default).
pub const MAX_VALID_FOR_SECS: i64 = 31_536_000;

/// Refusal of a signed-URL request by a caller without manage permission.
pub const SIGNED_URL_MANAGE_ONLY: &str =
    "This operation is only allowed for users with manage permissions";

/// Refusal of a signed-URL request without a path.
pub const SIGNED_URL_NO_PATH: &str = "Path cannot be empty.";

/// Refusal of property mutation.
pub const PROPERTY_RELOAD_REFUSED: &str =
    "This server does not support reload of properties: system properties are not mutable over the API";

/// Refusal of a legacy service registration by an admin.
pub const SERVICE_REGISTRY_UNSUPPORTED: &str =
    "Service registration is not supported: this server has no platform service registry";

/// The routes of plan task 10.5 (the registry `POST` lives in `readouts.rs`).
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let p = |s: &str| format!("{API}/{s}");
    Router::new()
        // `POST signed/url` is `compat::later::signed_url` (R.2), which
        // applies [`signed_url_refusal`].
        .route(
            &p("system/loadhealer"),
            get(load_healer_view).post(load_healer_update),
        )
        .route(
            &p("system/inboundRequestGuardTriggers"),
            get(guard_triggers_view).put(guard_triggers_update),
        )
        .route(
            &p("system/remoteRepoOfflineTriggers"),
            get(offline_triggers_view).put(offline_triggers_update),
        )
        .route(&p("system/property/update"), put(property_refused))
        .route(&p("system/property/delete"), delete(property_refused))
}

/// The validation refusal of a signed-URL body, if any: a missing or empty
/// `repo_path` first, then a validity above [`MAX_VALID_FOR_SECS`]. A body
/// that is not a JSON object has no path.
pub fn signed_url_refusal(body: &[u8]) -> Option<String> {
    let doc = serde_json::from_slice::<Value>(body).unwrap_or(Value::Null);
    let path = doc.get("repo_path").and_then(Value::as_str).unwrap_or("");
    if path.trim().is_empty() {
        return Some(SIGNED_URL_NO_PATH.to_owned());
    }
    let too_long = match doc.get("valid_for_secs") {
        Some(Value::Number(n)) => n
            .as_i64()
            .map(|v| v > MAX_VALID_FOR_SECS)
            // above i64 (u64 or float): over the limit unless it fits
            .unwrap_or_else(|| n.as_f64().is_some_and(|f| f > MAX_VALID_FOR_SECS as f64)),
        _ => false,
    };
    too_long.then(|| format!("URL maximum validity period is {MAX_VALID_FOR_SECS} seconds"))
}

fn dashboard_only(what: &str) -> ArtifactoryError {
    ArtifactoryError::forbidden(format!("Only dashboard users can {what}"))
}

async fn load_healer_view(_a: CompatAdmin) -> ArtifactoryError {
    dashboard_only("view the load healer mode")
}

async fn load_healer_update(_a: CompatAdmin) -> ArtifactoryError {
    dashboard_only("update the load healer mode")
}

async fn guard_triggers_view(_a: CompatAdmin) -> ArtifactoryError {
    dashboard_only("view the inbound request guard triggers")
}

async fn guard_triggers_update(_a: CompatAdmin) -> ArtifactoryError {
    dashboard_only("update the inbound request guard triggers")
}

async fn offline_triggers_view(_a: CompatAdmin) -> ArtifactoryError {
    dashboard_only("view the remote repository offline triggers")
}

async fn offline_triggers_update(_a: CompatAdmin) -> ArtifactoryError {
    dashboard_only("update the remote repository offline triggers")
}

async fn property_refused(_a: CompatAdmin) -> ArtifactoryError {
    ArtifactoryError::forbidden(PROPERTY_RELOAD_REFUSED)
}

/// `POST .../system/service/registry`: admin only; nothing is registered.
pub async fn register_service(_a: CompatAdmin) -> ArtifactoryError {
    ArtifactoryError::bad_request(SERVICE_REGISTRY_UNSUPPORTED)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use crate::compat::auth::CompatPrincipal;
    use crate::models::access_scope::AccessScope;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use axum::{http::StatusCode, routing::post};
    use tower::ServiceExt;

    fn app(auth: Option<AuthExtension>) -> Router {
        let r: Router = routes().route(
            "/artifactory/api/system/service/registry",
            post(register_service),
        );
        r.layer(axum::middleware::from_fn(
            move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                let auth = auth.clone();
                async move {
                    if let Some(a) = auth {
                        req.extensions_mut().insert(CompatPrincipal::User(a));
                    }
                    next.run(req).await
                }
            },
        ))
    }

    fn user(is_admin: bool) -> AuthExtension {
        AuthExtension {
            username: "u1".into(),
            is_admin,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        }
    }

    async fn call(app: Router, method: &str, path: &str, body: &str) -> (StatusCode, Value) {
        let res = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(res.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn message(v: &Value) -> &str {
        v["errors"][0]["message"].as_str().unwrap_or("")
    }

    #[test]
    fn signed_url_validation() {
        let max = "URL maximum validity period is 31536000 seconds";
        assert_eq!(
            signed_url_refusal(br#"{"valid_for_secs":60}"#).as_deref(),
            Some(SIGNED_URL_NO_PATH)
        );
        assert_eq!(
            signed_url_refusal(br#"{"repo_path":" "}"#).as_deref(),
            Some(SIGNED_URL_NO_PATH)
        );
        assert_eq!(
            signed_url_refusal(b"not json").as_deref(),
            Some(SIGNED_URL_NO_PATH)
        );
        assert_eq!(
            signed_url_refusal(br#"{"repo_path":"r/f","valid_for_secs":31536001}"#).as_deref(),
            Some(max)
        );
        assert_eq!(
            signed_url_refusal(br#"{"repo_path":"r/f","valid_for_secs":1e20}"#).as_deref(),
            Some(max)
        );
        assert_eq!(
            signed_url_refusal(br#"{"repo_path":"r/f","valid_for_secs":18446744073709551615}"#)
                .as_deref(),
            Some(max)
        );
        assert_eq!(
            signed_url_refusal(br#"{"repo_path":"r/f","valid_for_secs":31536000}"#),
            None
        );
        assert_eq!(signed_url_refusal(br#"{"repo_path":"r/f"}"#), None);
    }

    #[tokio::test]
    async fn dashboard_routes_refuse_an_admin() {
        for (m, p) in [
            ("GET", "loadhealer"),
            ("POST", "loadhealer"),
            ("GET", "inboundRequestGuardTriggers"),
            ("PUT", "inboundRequestGuardTriggers"),
            ("GET", "remoteRepoOfflineTriggers"),
            ("PUT", "remoteRepoOfflineTriggers"),
        ] {
            let path = format!("/artifactory/api/system/{p}");
            let (s, v) = call(app(Some(user(true))), m, &path, "{}").await;
            assert_eq!(s, StatusCode::FORBIDDEN, "{m} {p}");
            assert_eq!(v["errors"][0]["status"], 403, "{m} {p}");
            assert!(message(&v).contains("dashboard users"), "{m} {p}");
        }
        for (m, p) in [("PUT", "update"), ("DELETE", "delete")] {
            let path = format!("/artifactory/api/system/property/{p}");
            let (s, v) = call(app(Some(user(true))), m, &path, "{}").await;
            assert_eq!(s, StatusCode::FORBIDDEN, "{m} {p}");
            assert_eq!(message(&v), PROPERTY_RELOAD_REFUSED);
        }
    }

    #[tokio::test]
    async fn service_registration() {
        let p = "/artifactory/api/system/service/registry";
        let (s, v) = call(app(Some(user(false))), "POST", p, "{}").await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        assert_eq!(v["errors"][0]["status"], 403);
        let (s, v) = call(app(Some(user(true))), "POST", p, "{}").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(message(&v), SERVICE_REGISTRY_UNSUPPORTED);
    }

    #[tokio::test]
    async fn anonymous_401_and_non_admin_403() {
        for (m, p) in [
            ("GET", "/artifactory/api/system/loadhealer"),
            ("PUT", "/artifactory/api/system/property/update"),
            ("DELETE", "/artifactory/api/system/property/delete"),
            ("POST", "/artifactory/api/system/service/registry"),
        ] {
            let (s, _) = call(app(None), m, p, "{}").await;
            assert_eq!(s, StatusCode::UNAUTHORIZED, "anonymous {m} {p}");
            let (s, _) = call(app(Some(user(false))), m, p, "{}").await;
            assert_eq!(s, StatusCode::FORBIDDEN, "non-admin {m} {p}");
        }
    }
}
