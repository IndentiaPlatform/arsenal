//! `GET|POST /v1/system/eula`.
//!
//! Compatibility EULA acknowledgement endpoint. Arsenal has no onboarding
//! wizard, so a fresh install reports `accepted:true`. A POST is accepted when
//! the caller submits Arsenal's exact disclaimer text; any other text answers
//! with a 500 error and leaves the stored status unchanged. The status lives
//! in `nexus_settings`.

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde::Deserialize;

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json;

pub const EULA: &str = "/service/rest/v1/system/eula";

const SETTINGS_KEY: &str = "system.eula";

/// Arsenal's licence disclaimer text returned by the compatibility endpoint.
pub const DISCLAIMER: &str = "Use of Arsenal is governed by the Apache License, Version 2.0 \
(see LICENSE). By changing accepted from false to true, you acknowledge that you have read \
and accept the license terms.";

const INVALID: &str = "java.lang.IllegalArgumentException: Invalid EULA disclaimer";

#[derive(Debug, Deserialize)]
struct EulaInput {
    #[serde(default)]
    accepted: bool,
    #[serde(default)]
    disclaimer: Option<String>,
}

pub fn routes() -> Router<SharedState> {
    Router::new().route(EULA, get(get_eula).post(post_eula))
}

fn body(accepted: bool) -> serde_json::Value {
    serde_json::json!({ "accepted": accepted, "disclaimer": DISCLAIMER })
}

/// `Ok(accepted)` when the input carries the exact disclaimer.
fn accepted_from(input: &EulaInput) -> NexusResult<bool> {
    if input.disclaimer.as_deref() == Some(DISCLAIMER) {
        Ok(input.accepted)
    } else {
        Err(NexusError::server_text(INVALID))
    }
}

async fn load(db: &StorePool) -> Result<bool, arsenal_store::Error> {
    let row: Option<serde_json::Value> =
        arsenal_store::query_scalar("SELECT value FROM nexus_settings WHERE key = $1")
            .bind(SETTINGS_KEY)
            .fetch_optional(db)
            .await?;
    Ok(row
        .and_then(|v| v.get("accepted").and_then(|a| a.as_bool()))
        .unwrap_or(true))
}

async fn save(db: &StorePool, accepted: bool) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "INSERT INTO nexus_settings (key, value, updated_at) VALUES ($1, $2, NOW()) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(SETTINGS_KEY)
    .bind(serde_json::json!({ "accepted": accepted }))
    .execute(db)
    .await?;
    Ok(())
}

fn db_error(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

async fn get_eula(State(state): State<SharedState>) -> NexusResult<Response> {
    let accepted = load(&state.db).await.map_err(db_error)?;
    Ok(json::pretty(&body(accepted)))
}

async fn post_eula(State(state): State<SharedState>, raw: Bytes) -> NexusResult<Response> {
    let input: EulaInput = json::parse(&raw)?;
    let accepted = accepted_from(&input)?;
    save(&state.db, accepted).await.map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn input(accepted: bool, disclaimer: Option<&str>) -> EulaInput {
        EulaInput {
            accepted,
            disclaimer: disclaimer.map(str::to_string),
        }
    }

    #[test]
    fn disclaimer_is_arsenal_license_text() {
        assert!(DISCLAIMER.starts_with("Use of Arsenal is governed by the Apache License"));
        assert!(DISCLAIMER.contains("accepted from false to true"));
        assert!(!DISCLAIMER.contains("Sonatype"));
        assert!(!DISCLAIMER.contains("  "));
    }

    #[test]
    fn body_has_exactly_two_keys() {
        let v = body(true);
        let obj = v.as_object().unwrap();
        assert_eq!(obj.len(), 2);
        assert_eq!(obj["accepted"], true);
        assert_eq!(obj["disclaimer"], DISCLAIMER);
    }

    #[test]
    fn only_the_exact_disclaimer_is_taken() {
        assert!(accepted_from(&input(true, Some(DISCLAIMER))).unwrap());
        assert!(!accepted_from(&input(false, Some(DISCLAIMER))).unwrap());
        let extra = format!("{DISCLAIMER} ");
        for bad in [Some("something else"), Some(extra.as_str()), None] {
            let err = accepted_from(&input(true, bad)).unwrap_err();
            assert_eq!(err.status(), StatusCode::INTERNAL_SERVER_ERROR);
        }
    }

    #[test]
    fn input_parses_nexus_shape() {
        let i: EulaInput = json::parse(br#"{"accepted":true,"disclaimer":"x"}"#).unwrap();
        assert!(i.accepted);
        assert_eq!(i.disclaimer.as_deref(), Some("x"));
    }
}
