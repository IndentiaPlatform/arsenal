//! Plan task 7.1 (REQ-ACCESS-052, REQ-ACCESS-064): the Access service
//! information routes.
//!
//! - `GET /access/api/v1/system/ping`: `text/plain` `OK`, anonymous allowed
//!   (the compat auth layer's exact allowlist already names this path).
//! - `GET .../system/version`: `{name, revision}`; `name` is the reported
//!   Access version, `revision` the fork's build.
//! - `GET .../system/liveness` and `.../readiness`: `{code:"OK"}`; readiness
//!   probes the database and answers `503 {code:"ERROR"}` when it is down.
//! - `GET .../system/service_id`: text `jfac@artifact-keeper`, the same id
//!   the Access tokens carry as their issuer.
//! - `GET .../system/feature_flags`, `.../system/connection_info`: static
//!   documents (no flags are switched on, no gRPC endpoint is served).
//! - `GET .../system/security/password_policy`: the native password policy
//!   in the Access shape (counts of required character classes).
//! - `GET .../cert/trusted`, `.../cert/token_trusted_certs`: the fork has no
//!   trusted-certificate store, so both lists are empty.
//! - `GET .../metrics/application`: admin only, `200` with an empty body (as
//!   on the cloud; the fork's metrics live on its own `/metrics`).
//! - `GET .../users/last_login`: the caller's last login as epoch millis
//!   (falling back to the account's creation for a caller that has only used
//!   Basic or token credentials, which do not stamp a login).
//! - `GET /access/api/coffee`: `418` `I'm a teapot`.
//!
//! Nothing here writes. Ping, version, liveness and readiness are on the
//! anonymous table (`compat/platform/anonymous.rs`); the rest need an
//! authenticated caller.

use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::AccessError;
use crate::services::password_policy::PasswordPolicyConfig;

use super::common::require_admin;

/// The Access version the layer reports. It must be at least 7.155.0: the
/// `jfrog/platform` provider's `platform_lifecycle_stage` refuses to plan
/// below it ("This resource is only supported by Access version 7.155.0 or
/// later", REQ-TF-117). 7.161.0 is the original the spec was observed on.
pub const ACCESS_VERSION: &str = "7.161.0";

/// The Access service id (also the issuer of the Access tokens).
pub const SERVICE_ID: &str = "jfac@artifact-keeper";

/// The teapot text of `GET /access/api/coffee`.
pub const TEAPOT: &str = "I'm a teapot";

const SYS: &str = "/access/api/v1/system";

/// The routes of plan task 7.1.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{SYS}/ping"), get(ping))
        .route(&format!("{SYS}/version"), get(version))
        .route(&format!("{SYS}/liveness"), get(liveness))
        .route(&format!("{SYS}/readiness"), get(readiness))
        .route(&format!("{SYS}/service_id"), get(service_id))
        .route(&format!("{SYS}/feature_flags"), get(feature_flags))
        .route(&format!("{SYS}/connection_info"), get(connection_info))
        .route(
            &format!("{SYS}/security/password_policy"),
            get(password_policy),
        )
        .route("/access/api/v1/cert/trusted", get(empty_cert_list))
        .route(
            "/access/api/v1/cert/token_trusted_certs",
            get(empty_cert_list),
        )
        .route("/access/api/v1/metrics/application", get(metrics))
        .route("/access/api/v1/users/last_login", get(last_login))
        .route("/access/api/coffee", get(coffee))
}

fn text(status: StatusCode, body: &'static str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body,
    )
        .into_response()
}

/// The version document.
pub fn version_doc() -> Value {
    json!({
        "name": ACCESS_VERSION,
        "revision": crate::build_info::short_sha(),
        "artifactKeeperVersion": crate::build_info::VERSION,
    })
}

/// The password policy document of the native policy.
pub fn password_policy_doc(p: &PasswordPolicyConfig) -> Value {
    json!({
        "length": p.min_length,
        "max_length": p.max_length,
        "uppercase": u32::from(p.require_uppercase),
        "lowercase": u32::from(p.require_lowercase),
        "digit": u32::from(p.require_digit),
        "special_char": u32::from(p.require_special),
    })
}

/// The feature-flag document: no Access feature flag is switched on.
pub fn feature_flags_doc() -> Value {
    json!({ "featureFlags": {} })
}

/// The connection-info document: no gRPC endpoint is served.
pub fn connection_info_doc() -> Value {
    json!({ "grpcInfo": { "enabled": false, "port": 0, "tls": false } })
}

async fn ping() -> Response {
    text(StatusCode::OK, "OK")
}

async fn version() -> Json<Value> {
    Json(version_doc())
}

pub(crate) async fn liveness() -> Json<Value> {
    Json(json!({ "code": "OK" }))
}

pub(crate) async fn readiness(State(state): State<SharedState>) -> Response {
    match sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.db)
        .await
    {
        Ok(_) => Json(json!({ "code": "OK" })).into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "code": "ERROR" })),
        )
            .into_response(),
    }
}

async fn service_id(_user: CompatUser) -> Response {
    text(StatusCode::OK, SERVICE_ID)
}

async fn feature_flags(_user: CompatUser) -> Json<Value> {
    Json(feature_flags_doc())
}

async fn connection_info(_user: CompatUser) -> Json<Value> {
    Json(connection_info_doc())
}

async fn password_policy(State(state): State<SharedState>, _user: CompatUser) -> Json<Value> {
    Json(password_policy_doc(&PasswordPolicyConfig::from_config(
        &state.config,
    )))
}

async fn empty_cert_list(_user: CompatUser) -> Json<Value> {
    Json(json!([]))
}

async fn metrics(CompatUser(user): CompatUser) -> Result<StatusCode, AccessError> {
    require_admin(&user)?;
    Ok(StatusCode::OK)
}

async fn last_login(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
) -> Result<Json<Value>, AccessError> {
    let at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT COALESCE(last_login_at, created_at) FROM users WHERE id = $1")
            .bind(user.user_id)
            .fetch_optional(&state.db)
            .await
            .map_err(AccessError::internal)?
            .flatten();
    Ok(Json(json!(last_login_millis(at))))
}

/// Epoch millis of a login time; a principal without a user row (or a
/// timestamp) reports `now`, so the answer is always a positive number.
pub fn last_login_millis(at: Option<chrono::DateTime<chrono::Utc>>) -> i64 {
    at.unwrap_or_else(chrono::Utc::now).timestamp_millis()
}

async fn coffee() -> Response {
    text(StatusCode::IM_A_TEAPOT, TEAPOT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_doc_has_a_dotted_name_and_revision() {
        let d = version_doc();
        let name = d["name"].as_str().unwrap();
        let mut parts = name.split('.');
        assert!(parts.next().unwrap().parse::<u32>().is_ok());
        assert!(parts.next().unwrap().parse::<u32>().is_ok());
        assert!(d.get("revision").is_some());
    }

    #[test]
    fn access_version_satisfies_the_platform_provider() {
        // REQ-TF-117: platform_lifecycle_stage needs Access 7.155.0+.
        let v: Vec<u32> = ACCESS_VERSION
            .split('.')
            .map(|p| p.parse().unwrap())
            .collect();
        assert!(v.as_slice() >= [7, 155, 0].as_slice(), "{ACCESS_VERSION}");
    }

    #[test]
    fn service_id_is_a_jfac_id() {
        assert!(SERVICE_ID.starts_with("jfac@"));
    }

    #[test]
    fn password_policy_counts_required_classes() {
        let p = PasswordPolicyConfig {
            require_uppercase: true,
            require_digit: true,
            ..PasswordPolicyConfig::default()
        };
        let d = password_policy_doc(&p);
        assert_eq!(d["uppercase"], 1);
        assert_eq!(d["lowercase"], 0);
        assert_eq!(d["digit"], 1);
        assert_eq!(d["special_char"], 0);
        assert_eq!(d["length"], 8);
    }

    #[test]
    fn static_documents_carry_their_keys() {
        assert!(feature_flags_doc()["featureFlags"].is_object());
        assert!(connection_info_doc().get("grpcInfo").is_some());
    }

    #[test]
    fn last_login_is_positive_millis() {
        let t = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        assert_eq!(last_login_millis(Some(t)), 1_700_000_000_000);
        assert!(last_login_millis(None) > 0);
    }

    #[tokio::test]
    async fn ping_and_coffee_answer_text() {
        let r = ping().await;
        assert_eq!(r.status(), StatusCode::OK);
        let r = coffee().await;
        assert_eq!(r.status(), StatusCode::IM_A_TEAPOT);
        assert!(TEAPOT.contains("teapot"));
    }
}
