//! Access log shipping configuration (REQ-INTEGRATIONS-019, 038):
//! `GET|POST /access/api/v1/logshipping/config`.
//!
//! The document is exactly `{"enabled":<bool>}`: a write keeps only
//! `enabled` and drops every other key (`target`, `credentials`, ...), since
//! destinations are deployment configuration. A body that is not JSON, or
//! whose `enabled` is not a boolean, answers `400` "Error occurred when
//! parsing the json input". Admin only; the path is Bearer-only
//! ([`crate::compat::bearer`] refuses Basic in the auth middleware). Stored
//! in `compat_settings` (migration 1109) under [`SETTING_KEY`]; without a
//! row log shipping is disabled. Nothing ships logs: the flag is recorded.

use arsenal_store::{Row, StorePool};
use axum::{
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::bearer::BearerOnly;
use crate::compat::error::access_code;

/// The configuration endpoint.
pub const CONFIG_ENDPOINT: &str = "/access/api/v1/logshipping/config";
/// The `compat_settings` key of the document.
pub const SETTING_KEY: &str = "logshipping";
/// Message of a body that is not the configuration document (observed).
pub const PARSE_ERROR: &str = "Error occurred when parsing the json input";

/// The log shipping route, mounted by [`super::routes`].
pub fn routes() -> Router<SharedState> {
    Router::new().route(CONFIG_ENDPOINT, get(get_config).post(set_config))
}

/// The stored document for `enabled`.
pub fn document(enabled: bool) -> Value {
    json!({ "enabled": enabled })
}

/// The `enabled` flag of a written body, or `None` when the body is not a
/// JSON object with a boolean `enabled`.
pub fn parse_enabled(body: &[u8]) -> Option<bool> {
    let v: Value = serde_json::from_slice(body).ok()?;
    v.as_object()?.get("enabled")?.as_bool()
}

/// The `enabled` flag of a stored document (`false` when unreadable).
fn stored_enabled(doc: &Value) -> bool {
    doc.get("enabled").and_then(Value::as_bool).unwrap_or(false)
}

fn error(status: StatusCode, message: &str) -> Response {
    (
        status,
        Json(json!({ "errors": [{ "code": access_code(status), "message": message }] })),
    )
        .into_response()
}

fn db_err(e: arsenal_store::Error) -> Response {
    tracing::error!(error = %e, "compat logshipping: database error");
    error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

/// The stored `enabled` flag (`false` without a row).
pub async fn load(db: &StorePool) -> Result<bool, arsenal_store::Error> {
    let row = arsenal_store::query("SELECT document FROM compat_settings WHERE key = $1")
        .bind(SETTING_KEY)
        .fetch_optional(db)
        .await?;
    Ok(row
        .map(|r| stored_enabled(&r.get::<Value, _>("document")))
        .unwrap_or(false))
}

/// Store `enabled`.
pub async fn store(db: &StorePool, enabled: bool) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "INSERT INTO compat_settings (key, document) VALUES ($1, $2) \
         ON CONFLICT (key) DO UPDATE SET document = EXCLUDED.document, updated_at = NOW()",
    )
    .bind(SETTING_KEY)
    .bind(document(enabled))
    .execute(db)
    .await?;
    Ok(())
}

async fn get_config(_: BearerOnly, _: CompatAdmin, State(state): State<SharedState>) -> Response {
    match load(&state.db).await {
        Ok(enabled) => Json(document(enabled)).into_response(),
        Err(e) => db_err(e),
    }
}

async fn set_config(
    _: BearerOnly,
    _: CompatAdmin,
    State(state): State<SharedState>,
    body: Bytes,
) -> Response {
    let Some(enabled) = parse_enabled(&body) else {
        return error(StatusCode::BAD_REQUEST, PARSE_ERROR);
    };
    match store(&state.db, enabled).await {
        Ok(()) => Json(document(enabled)).into_response(),
        Err(e) => db_err(e),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_boolean_enabled_parses() {
        assert_eq!(parse_enabled(br#"{"enabled":true}"#), Some(true));
        assert_eq!(parse_enabled(br#"{"enabled":false}"#), Some(false));
        assert_eq!(
            parse_enabled(br#"{"enabled":true,"target":"https://x","credentials":{"t":1}}"#),
            Some(true)
        );
        for bad in [
            &b"not-json"[..],
            br#"{"enabled":"maybe"}"#,
            br#"{"enabled":null}"#,
            br#"{"enabled":1}"#,
            br#"{}"#,
            br#"[true]"#,
            b"",
        ] {
            assert_eq!(parse_enabled(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn document_is_exactly_enabled() {
        assert_eq!(document(true).to_string(), r#"{"enabled":true}"#);
        assert!(!stored_enabled(&json!({})));
        assert!(stored_enabled(&json!({"enabled": true})));
    }

    #[tokio::test]
    async fn parse_error_uses_the_access_envelope() {
        let resp = error(StatusCode::BAD_REQUEST, PARSE_ERROR);
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            v,
            json!({"errors":[{"code":"BAD_REQUEST","message":PARSE_ERROR}]})
        );
    }

    #[tokio::test]
    async fn store_and_load_round_trip() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let before = load(&db).await.unwrap();
        store(&db, !before).await.unwrap();
        assert_eq!(load(&db).await.unwrap(), !before);
        store(&db, before).await.unwrap();
        assert_eq!(load(&db).await.unwrap(), before);
    }
}
