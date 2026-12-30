//! Xray system and licence reads (plan task 1.1; REQ-SCAN-001/002,
//! REQ-XRAY-DATA-001).
//!
//! - `GET /xray/api/v1/system/ping` → `{"status":"pong"}` (anonymous);
//!   `user_ping` is the same answer behind the auth layer.
//! - `liveness` / `readiness` → `{"code":"OK","status":"OK"}`: the original
//!   sends `code`, its docs show `status`, we send both. Readiness checks the
//!   database and answers `503` when it is down.
//! - `version` → `{"xray_version","xray_revision"}`. The CLI refuses servers
//!   older than the release it was built for, so we report the reference's
//!   `3.159.7`; the revision names our own build.
//! - `instanceinformation`, `GET /xray/api/v2/internal/system/health` and
//!   `license/status|details`.
//!
//! `GET /xray/api/v1/xsc/system/version` is left to the `/xray/*rest`
//! router 404: the CLI then skips the security-centre calls.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::platform::ops::LICENSE_TYPE;

/// The Xray version we report: the reference's, which every supported `jf`
/// release accepts (REQ-SCAN-002).
pub const XRAY_VERSION: &str = "3.159.7";
/// The instance id `instanceinformation` reports.
pub const XRAY_ID: &str = "jfxr@arsenal";
/// The deployment type `instanceinformation` reports.
pub const XRAY_TYPE: &str = "self-hosted";
/// `licensed_to` of `license/details`.
pub const LICENSED_TO: &str = "arsenal";
/// `valid_until` of `license/details`: the open-source licence does not
/// expire.
pub const VALID_UNTIL: &str = "2099-12-31T23:59:59Z";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/system/ping", get(ping))
        .route("/xray/api/v1/system/user_ping", get(ping))
        .route("/xray/api/v1/system/liveness", get(liveness))
        .route("/xray/api/v1/system/readiness", get(readiness))
        .route("/xray/api/v1/system/version", get(version))
        .route(
            "/xray/api/v1/system/instanceinformation",
            get(instance_information),
        )
        .route("/xray/api/v2/internal/system/health", get(health))
        .route("/xray/api/v1/license/status", get(license_status))
        .route("/xray/api/v1/license/details", get(license_details))
}

/// `arsenal-<short sha>`, the revision of this build.
pub fn revision() -> String {
    format!("arsenal-{}", crate::build_info::short_sha())
}

pub fn version_doc() -> Value {
    json!({ "xray_version": XRAY_VERSION, "xray_revision": revision() })
}

/// The probe body: `OK` under both keys, or `ERROR` when unhealthy.
pub fn probe_doc(healthy: bool) -> Value {
    let s = if healthy { "OK" } else { "ERROR" };
    json!({ "code": s, "status": s })
}

/// The health document. `database` is the one component we check;
/// `rabbitmq` is not deployed and reads `null`, as on the trial.
pub fn health_doc(db_ok: bool) -> Value {
    let status = if db_ok { "pass" } else { "fail" };
    json!({
        "status": status,
        "version": XRAY_VERSION,
        "checks": {
            "database": { "status": status },
            "router": { "status": "pass" },
            "rabbitmq": null,
        }
    })
}

pub fn instance_doc() -> Value {
    json!({ "xray_type": XRAY_TYPE, "xray_version": XRAY_VERSION, "xray_id": XRAY_ID })
}

pub fn license_details_doc() -> Value {
    json!({
        "status": "valid",
        "license_type": LICENSE_TYPE,
        "valid_until": VALID_UNTIL,
        "licensed_to": LICENSED_TO,
    })
}

async fn db_ok(state: &SharedState) -> bool {
    arsenal_store::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.db)
        .await
        .is_ok()
}

async fn ping() -> Json<Value> {
    Json(json!({ "status": "pong" }))
}

async fn liveness() -> Json<Value> {
    Json(probe_doc(true))
}

async fn readiness(State(state): State<SharedState>) -> Response {
    let ok = db_ok(&state).await;
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (status, Json(probe_doc(ok))).into_response()
}

async fn version() -> Json<Value> {
    Json(version_doc())
}

async fn instance_information() -> Json<Value> {
    Json(instance_doc())
}

async fn health(State(state): State<SharedState>) -> Json<Value> {
    Json(health_doc(db_ok(&state).await))
}

async fn license_status() -> Json<Value> {
    Json(json!({ "status": LICENSE_TYPE }))
}

async fn license_details() -> Json<Value> {
    Json(license_details_doc())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_semver_with_our_revision() {
        let v = version_doc();
        assert_eq!(v["xray_version"], XRAY_VERSION);
        let parts: Vec<_> = XRAY_VERSION.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()));
        assert!(v["xray_revision"].as_str().unwrap().starts_with("arsenal-"));
    }

    #[test]
    fn probes_send_code_and_status() {
        assert_eq!(probe_doc(true), json!({"code":"OK","status":"OK"}));
        assert_eq!(probe_doc(false)["code"], "ERROR");
    }

    #[test]
    fn health_reports_checks_and_the_version() {
        let h = health_doc(true);
        assert_eq!(h["status"], "pass");
        assert_eq!(h["version"], XRAY_VERSION);
        assert!(h["checks"]["rabbitmq"].is_null());
        assert_eq!(h["checks"]["database"]["status"], "pass");
        let h = health_doc(false);
        assert_eq!(h["status"], "fail");
        assert_eq!(h["checks"]["database"]["status"], "fail");
    }

    #[test]
    fn instance_and_licence_docs_are_non_empty_strings() {
        let i = instance_doc();
        assert_eq!(i["xray_version"], XRAY_VERSION);
        for k in ["xray_type", "xray_id"] {
            assert!(!i[k].as_str().unwrap().is_empty(), "{k}");
        }
        let d = license_details_doc();
        for k in ["status", "license_type", "valid_until", "licensed_to"] {
            assert!(!d[k].as_str().unwrap().is_empty(), "{k}");
        }
    }
}
