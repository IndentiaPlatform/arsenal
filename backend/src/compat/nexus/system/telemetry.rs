//! `GET|POST /v1/system/mandatory-telemetry-acknowledgement`
//! (REQ-NEXUS-SYSTEM-020).
//!
//! An administrator acknowledges the mandatory baseline telemetry once;
//! it cannot be withdrawn (`false` or a missing field is a 400 bean
//! validation). Until acknowledged the `Baseline Telemetry` status check
//! is unhealthy. Arsenal uploads nothing: the flag only records the
//! acknowledgement, in `nexus_settings`.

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

pub const ACK: &str = "/service/rest/v1/system/mandatory-telemetry-acknowledgement";

const SETTINGS_KEY: &str = "system.telemetry";

#[derive(Debug, Deserialize)]
struct AckInput {
    #[serde(default)]
    acknowledgement: Option<bool>,
}

pub fn routes() -> Router<SharedState> {
    Router::new().route(ACK, get(get_ack).post(post_ack))
}

fn body(acknowledged: bool) -> serde_json::Value {
    serde_json::json!({ "acknowledgement": acknowledged })
}

/// Only an explicit `true` is taken.
fn validate(input: &AckInput) -> NexusResult<()> {
    if input.acknowledgement == Some(true) {
        Ok(())
    } else {
        Err(NexusError::validation([(
            "acknowledgement",
            "Acknowledgement must be true",
        )]))
    }
}

/// Whether the acknowledgement has been recorded (fresh install: no).
pub async fn acknowledged(db: &StorePool) -> Result<bool, arsenal_store::Error> {
    let row: Option<serde_json::Value> =
        arsenal_store::query_scalar("SELECT value FROM nexus_settings WHERE key = $1")
            .bind(SETTINGS_KEY)
            .fetch_optional(db)
            .await?;
    Ok(row
        .and_then(|v| v.get("acknowledgement").and_then(|a| a.as_bool()))
        .unwrap_or(false))
}

async fn save(db: &StorePool) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "INSERT INTO nexus_settings (key, value, updated_at) VALUES ($1, $2, NOW()) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(SETTINGS_KEY)
    .bind(body(true))
    .execute(db)
    .await?;
    Ok(())
}

fn db_error(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

async fn get_ack(State(state): State<SharedState>) -> NexusResult<Response> {
    let ack = acknowledged(&state.db).await.map_err(db_error)?;
    Ok(json::pretty(&body(ack)))
}

async fn post_ack(State(state): State<SharedState>, raw: Bytes) -> NexusResult<Response> {
    let input: AckInput = json::parse(&raw)?;
    validate(&input)?;
    save(&state.db).await.map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_exactly_one_key() {
        let v = body(false);
        assert_eq!(v.as_object().unwrap().len(), 1);
        assert_eq!(v["acknowledgement"], false);
    }

    #[test]
    fn only_true_is_taken() {
        for (raw, ok) in [
            (&br#"{"acknowledgement":true}"#[..], true),
            (br#"{"acknowledgement":false}"#, false),
            (br#"{}"#, false),
            (br#"{"acknowledgement":null}"#, false),
        ] {
            let input: AckInput = json::parse(raw).unwrap();
            match validate(&input) {
                Ok(()) => assert!(ok),
                Err(e) => {
                    assert!(!ok);
                    assert_eq!(e.status(), StatusCode::BAD_REQUEST);
                    let entries = e.into_entries();
                    assert_eq!(entries.len(), 1);
                }
            }
        }
    }
}
