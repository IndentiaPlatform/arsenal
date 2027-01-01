//! Token default expiry (plan task 4.7, REQ-ACCESS-037):
//! `GET/PUT /access/api/v1/config/token/default_expiry`.
//!
//! The value lives in `system_settings` under [`SETTING_KEY`] as a JSON
//! number of seconds; without a row it is [`MAX_TTL_SECS`] (one year), which
//! is what a token without `expires_in` already got. A token created through
//! `/access/api/v1/tokens` without `expires_in` asks for this lifetime
//! ([`default_expiry`]); `0` means "no expiry" and, like an explicit
//! `expires_in: 0`, gets the maximum lifetime. Every other bound (policy
//! maximum, credential expiry) still applies in `effective_ttl`, so the
//! setting can never lengthen a token past what an explicit request could get.
//! Both routes are instance-wide admin only.

use arsenal_store::StorePool;
use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::access_tokens::MAX_TTL_SECS;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;

/// The route of this module.
pub const DEFAULT_EXPIRY_PATH: &str = "/access/api/v1/config/token/default_expiry";

/// The `system_settings` key holding the default expiry in seconds.
pub const SETTING_KEY: &str = "compat.access.default_token_expiration";

/// The JSON field of the body, both ways.
pub const FIELD: &str = "default_token_expiration";

/// The stored value as a lifetime: a non-negative whole number, else none.
fn from_stored(value: &Value) -> Option<i64> {
    value.as_i64().filter(|v| *v >= 0)
}

/// The default expiry in seconds (`0` = no expiry); [`MAX_TTL_SECS`] when
/// unset or unreadable.
pub async fn default_expiry(db: &StorePool) -> i64 {
    arsenal_store::query_scalar::<_, Value>("SELECT value FROM system_settings WHERE key = $1")
        .bind(SETTING_KEY)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .as_ref()
        .and_then(from_stored)
        .unwrap_or(MAX_TTL_SECS)
}

/// Parse a `PUT` body: `{"default_token_expiration": <seconds >= 0>}`.
pub fn parse_body(body: &Value) -> Result<i64, AccessError> {
    let bad = |m: &str| AccessError::new(StatusCode::BAD_REQUEST, m.to_string());
    let v = body
        .get(FIELD)
        .ok_or_else(|| bad("Missing default_token_expiration"))?;
    match v.as_i64() {
        Some(n) if n >= 0 => Ok(n),
        _ => Err(bad(
            "default_token_expiration must be a non-negative number of seconds",
        )),
    }
}

fn body(seconds: i64) -> Json<Value> {
    Json(json!({ FIELD: seconds }))
}

async fn read(State(state): State<SharedState>, CompatAdmin(_): CompatAdmin) -> Json<Value> {
    body(default_expiry(&state.db).await)
}

async fn write(
    State(state): State<SharedState>,
    CompatAdmin(admin): CompatAdmin,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, AccessError> {
    let seconds = parse_body(&payload)?;
    store(&state.db, seconds, admin.user_id).await?;
    Ok(body(seconds))
}

/// Store a validated default expiry (also used by the configuration
/// document, `config.rs`).
pub async fn store(db: &StorePool, seconds: i64, by: uuid::Uuid) -> Result<(), AccessError> {
    arsenal_store::query(
        "INSERT INTO system_settings (key, value, updated_by) VALUES ($1, $2, $3) \
         ON CONFLICT (key) DO UPDATE SET value = $2, updated_by = $3, updated_at = NOW()",
    )
    .bind(SETTING_KEY)
    .bind(json!(seconds))
    .bind(by)
    .execute(db)
    .await
    .map_err(AccessError::internal)?;
    Ok(())
}

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new().route(DEFAULT_EXPIRY_PATH, get(read).put(write))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_values_outside_the_domain_fall_back() {
        assert_eq!(from_stored(&json!(3600)), Some(3600));
        assert_eq!(from_stored(&json!(0)), Some(0));
        assert_eq!(from_stored(&json!(-1)), None);
        assert_eq!(from_stored(&json!("3600")), None);
        assert_eq!(from_stored(&json!(1.5)), None);
    }

    #[test]
    fn put_body_needs_a_non_negative_whole_number() {
        assert_eq!(parse_body(&json!({FIELD: 7200})).unwrap(), 7200);
        assert_eq!(parse_body(&json!({FIELD: 0})).unwrap(), 0);
        for bad in [
            json!({}),
            json!({FIELD: -5}),
            json!({FIELD: "7200"}),
            json!({FIELD: 1.5}),
            json!({FIELD: null}),
        ] {
            assert!(parse_body(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn get_body_has_the_spec_field() {
        assert_eq!(body(MAX_TTL_SECS).0[FIELD], MAX_TTL_SECS);
    }

    #[test]
    fn route_is_under_the_access_config_prefix() {
        assert!(DEFAULT_EXPIRY_PATH.starts_with("/access/api/v1/config/token/"));
    }
}
