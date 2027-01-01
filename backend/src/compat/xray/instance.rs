//! Instance administration: SBOM data migration and the instance licence
//! (plan task 9.6; best effort for REQ-XRAY-DATA-124 and 131).
//!
//! **SBOM migration.** The original moves its scan data into a separate SBOM
//! store. Ours lives in the same tables the SBOM routes read, so there is
//! nothing to migrate: a run starts and ends in the request.
//! - `GET sbomMigration/status` → `{"finished_state":"FinishedSuccessful",
//!   "count_all_migrations":0,"count_failed":0,"count_succeeded":0}`. A start
//!   clears the history on the original, and every run here is empty, so the
//!   counts are always zero.
//! - `POST sbomMigration/{start,stop,pause,resume}` → an empty `200`. A run
//!   never stays active, so a second start is never `409`, and
//!   `only_failures` has no failures to retry.
//!
//! **Licence.** `PUT license` stores `{"key",..}` in `compat_xr_settings`
//! under [`LICENSE_KEY_ROW`]; `GET` answers it with the key masked, or `{}`
//! when none is installed (as on the trial); `DELETE` removes it and answers
//! the status of the built-in licence. The licence changes no behaviour.

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::platform::ops::LICENSE_TYPE;
use crate::compat::xray::wire::{parse_object, BodyError, XrayAdmin};

/// The `compat_xr_settings` row holding an installed licence.
pub const LICENSE_KEY_ROW: &str = "license";
/// The state of a finished migration run, as the trial reports it.
pub const FINISHED: &str = "FinishedSuccessful";
/// The error for a licence body without a usable `key`.
pub const MISSING_KEY: &str = "License key is missing";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/sbomMigration/status", get(migration_status))
        .route("/xray/api/v1/sbomMigration/start", post(migration_action))
        .route("/xray/api/v1/sbomMigration/stop", post(migration_action))
        .route("/xray/api/v1/sbomMigration/pause", post(migration_action))
        .route("/xray/api/v1/sbomMigration/resume", post(migration_action))
        .route(
            "/xray/api/v1/license",
            get(license_get).put(license_put).delete(license_delete),
        )
}

/// The status of the (always empty) last migration run.
pub fn migration_doc() -> Value {
    json!({
        "finished_state": FINISHED,
        "count_all_migrations": 0,
        "count_failed": 0,
        "count_succeeded": 0,
    })
}

/// Validate a licence body: an object with a non-empty string `key`.
pub fn license_config(body: &[u8]) -> Result<Map<String, Value>, XrayError> {
    let obj = parse_object(body, BodyError::Json)?;
    match obj.get("key").and_then(Value::as_str) {
        Some(k) if !k.trim().is_empty() => Ok(obj),
        _ => Err(XrayError::new(StatusCode::BAD_REQUEST, MISSING_KEY)),
    }
}

/// The stored configuration as `GET` answers it: the key masked down to its
/// last four characters.
pub fn masked(mut config: Value) -> Value {
    if let Some(k) = config.get("key").and_then(Value::as_str) {
        let tail: String = k
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        config["key"] = Value::String(format!("****{tail}"));
    }
    config
}

/// The status after a delete: the built-in licence.
pub fn deleted_doc() -> Value {
    json!({ "status": LICENSE_TYPE })
}

fn db_error(e: arsenal_store::Error) -> XrayError {
    tracing::warn!(error = %e, "compat xray licence query failed");
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

async fn load_license(db: &StorePool) -> Result<Option<Value>, XrayError> {
    arsenal_store::query_scalar("SELECT value FROM compat_xr_settings WHERE name = $1")
        .bind(LICENSE_KEY_ROW)
        .fetch_optional(db)
        .await
        .map_err(db_error)
}

async fn migration_status(_admin: XrayAdmin) -> Json<Value> {
    Json(migration_doc())
}

async fn migration_action(_admin: XrayAdmin) -> StatusCode {
    StatusCode::OK
}

async fn license_get(_admin: XrayAdmin, State(state): State<SharedState>) -> Response {
    match load_license(&state.db).await {
        Ok(Some(c)) => Json(masked(c)).into_response(),
        Ok(None) => Json(json!({})).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn license_put(_admin: XrayAdmin, State(state): State<SharedState>, body: Bytes) -> Response {
    let run = async {
        let config = Value::Object(license_config(&body)?);
        arsenal_store::query(
            "INSERT INTO compat_xr_settings (name, value) VALUES ($1, $2)
             ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
        )
        .bind(LICENSE_KEY_ROW)
        .bind(&config)
        .execute(&state.db)
        .await
        .map_err(db_error)?;
        Ok::<_, XrayError>(Json(masked(config)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn license_delete(_admin: XrayAdmin, State(state): State<SharedState>) -> Response {
    let res = arsenal_store::query("DELETE FROM compat_xr_settings WHERE name = $1")
        .bind(LICENSE_KEY_ROW)
        .execute(&state.db)
        .await;
    match res {
        Ok(_) => Json(deleted_doc()).into_response(),
        Err(e) => db_error(e).into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_status_has_the_observed_fields() {
        let s = migration_doc();
        assert_eq!(s["finished_state"], FINISHED);
        assert!(FINISHED.starts_with("Finished"));
        for k in ["count_all_migrations", "count_failed", "count_succeeded"] {
            assert_eq!(s[k], 0, "{k}");
        }
    }

    #[test]
    fn licence_bodies_need_a_key() {
        assert!(license_config(br#"{"key":"abc","id":"x"}"#).is_ok());
        for bad in [&br#"{}"#[..], br#"{"key":""}"#, br#"{"key":5}"#] {
            assert_eq!(
                license_config(bad).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(
            license_config(b"not json").unwrap_err().status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
    }

    #[test]
    fn the_key_is_masked_to_its_tail() {
        let m = masked(json!({"key": "ABCDEFGH", "id": "x"}));
        assert_eq!(m, json!({"key": "****EFGH", "id": "x"}));
        assert_eq!(masked(json!({"key": "ab"}))["key"], "****ab");
        assert_eq!(masked(json!({})), json!({}));
    }

    #[test]
    fn delete_answers_the_built_in_status() {
        assert_eq!(deleted_doc()["status"], LICENSE_TYPE);
    }
}
