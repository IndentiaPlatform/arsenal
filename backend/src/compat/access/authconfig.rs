//! Authentication switches (plan task 5.1, REQ-ACCESS-040), admin reads:
//!
//! - `GET /access/api/v1/config/security/authentication/basic_authentication_enabled`
//!   → `{"enabled": true}`: the fork always accepts HTTP Basic credentials on
//!   the compat prefixes, and has no switch to turn them off.
//! - `GET /access/api/v1/crowd` → the Crowd integration settings. The fork has
//!   no Crowd integration, so it reports it disabled with the default values.
//! - `GET /access/api/v1/saml/general_settings` → `{"enable": <bool>,
//!   "certificateIsPresent": <bool>}`, derived from the native `saml_configs`
//!   table: enabled when at least one enabled provider exists.
//!
//! The lock policy (`.../config/security/user_lock_policy`) is served by
//! `users.rs` (plan 1.2). The write forms are LATER in the spec; they are not
//! offered, because none of these switches can be changed in the fork and a
//! stored-but-ignored flag would misreport the instance's security posture.

use axum::{extract::State, routing::get, Json, Router};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;

/// Basic-authentication switch.
pub const BASIC_AUTH_PATH: &str =
    "/access/api/v1/config/security/authentication/basic_authentication_enabled";
/// Crowd integration settings.
pub const CROWD_PATH: &str = "/access/api/v1/crowd";
/// SAML general settings.
pub const SAML_GENERAL_PATH: &str = "/access/api/v1/saml/general_settings";

/// The basic-authentication document: always enabled in the fork.
pub fn basic_auth_doc() -> Value {
    json!({ "enabled": true })
}

/// The Crowd settings document: no Crowd integration in the fork.
pub fn crowd_doc() -> Value {
    json!({
        "enable_integration": false,
        "server_url": "",
        "application_name": "",
        "session_validation_interval": 0,
        "use_default_proxy": false,
        "auto_user_creation": true,
        "direct_authentication": false,
        "override_all_groups_upon_login": false,
        "custom_groups": [],
    })
}

/// The SAML general-settings document from (enabled providers, providers
/// with a certificate).
pub fn saml_general_doc(enabled: i64, with_certificate: i64) -> Value {
    json!({
        "enable": enabled > 0,
        "certificateIsPresent": with_certificate > 0,
    })
}

async fn basic_auth(CompatAdmin(_): CompatAdmin) -> Json<Value> {
    Json(basic_auth_doc())
}

async fn crowd(CompatAdmin(_): CompatAdmin) -> Json<Value> {
    Json(crowd_doc())
}

pub(crate) async fn saml_general(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> Result<Json<Value>, AccessError> {
    let (enabled, with_cert): (i64, i64) = arsenal_store::query_as(
        "SELECT COUNT(*) FILTER (WHERE is_enabled), \
                COUNT(*) FILTER (WHERE certificate <> '') \
         FROM saml_configs",
    )
    .fetch_one(&state.db)
    .await
    .map_err(AccessError::internal)?;
    Ok(Json(saml_general_doc(enabled, with_cert)))
}

/// The routes of this module (reads only).
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(BASIC_AUTH_PATH, get(basic_auth))
        .route(CROWD_PATH, get(crowd))
        .route(SAML_GENERAL_PATH, get(saml_general))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_auth_reports_a_boolean() {
        assert_eq!(basic_auth_doc()["enabled"], json!(true));
    }

    #[test]
    fn crowd_is_reported_disabled_with_the_spec_fields() {
        let d = crowd_doc();
        assert_eq!(d["enable_integration"], json!(false));
        assert!(d.get("session_validation_interval").is_some());
        assert!(d.get("auto_user_creation").is_some());
    }

    #[test]
    fn saml_general_follows_the_native_providers() {
        assert_eq!(
            saml_general_doc(0, 0),
            json!({"enable": false, "certificateIsPresent": false})
        );
        assert_eq!(
            saml_general_doc(1, 2),
            json!({"enable": true, "certificateIsPresent": true})
        );
    }

    #[test]
    fn routes_are_under_the_access_v1_prefix() {
        for p in [BASIC_AUTH_PATH, CROWD_PATH, SAML_GENERAL_PATH] {
            assert!(p.starts_with("/access/api/v1/"), "{p}");
        }
    }
}
