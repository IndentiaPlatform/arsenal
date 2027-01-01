//! Xray service settings (plan task 9.1; REQ-XRAY-DATA-004, 103, 121).
//!
//! `GET|PUT /xray/api/v1/configuration/<setting>` for `workersCount`, `gc`,
//! `dbsync/time`, `systemParameters` and `impactPathsPurger`, admin only.
//! Each document lives in `compat_xr_settings`; a missing row reads as the
//! defaults below, and a stored value is overlaid on them ([`overlay`]).
//!
//! A `PUT` takes a body in the shape the `GET` answers. Keys we do not know
//! are ignored; a known key with a value of another JSON type is refused like
//! a body that is not JSON. The answers are the original's texts, including
//! "restart is needed" for `gc` and `workersCount` (REQ-XRAY-DATA-121 keeps
//! that text although nothing here needs a restart: these settings steer no
//! live worker of ours).
//!
//! `impactPathsPurger` has no route on the trial (router `404`) but the
//! shipped binary serves it (REQ-XRAY-DATA-121), so it is served here.

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::xray::wire::{info, XrayAdmin};

/// `400` of a `gc` or `workersCount` body that is not JSON.
pub const WRONG_JSON: &str = "Invalid input: wrong JSON format";
/// `415` of a `systemParameters` body that is not JSON.
pub const FAIL_PARSE: &str = "Fail to parse request";
/// `400` of a `dbsync/time` value that is not `HH:MM`.
pub const WRONG_TIME: &str = "Wrong format input, expected valid hour:minutes form";
pub const GC_UPDATED: &str = "Successfully updated garbage collector settings, restart is needed";
pub const WORKERS_UPDATED: &str = "Successfully updated workers count, restart is needed";
pub const PURGER_UPDATED: &str = "Successfully updated impact paths purger settings";

/// One settings document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    WorkersCount,
    Gc,
    DbSyncTime,
    SystemParameters,
    ImpactPathsPurger,
}

impl Setting {
    /// The `compat_xr_settings.name` key (the route suffix).
    pub fn key(self) -> &'static str {
        match self {
            Self::WorkersCount => "workersCount",
            Self::Gc => "gc",
            Self::DbSyncTime => "dbsync/time",
            Self::SystemParameters => "systemParameters",
            Self::ImpactPathsPurger => "impactPathsPurger",
        }
    }

    /// The document a fresh instance answers.
    pub fn defaults(self) -> Value {
        match self {
            // Lanes with both counts, plus the new-content-only lanes the
            // trial shows (REQ-XRAY-DATA-004/121).
            Self::WorkersCount => json!({
                "index": { "new_content": 8, "existing_content": 4 },
                "persist": { "new_content": 8, "existing_content": 4 },
                "analysis": { "new_content": 8, "existing_content": 4 },
                "policy_enforcer": { "new_content": 8, "existing_content": 4 },
                "sbom": { "new_content": 4, "existing_content": 2 },
                "usage_analysis": { "new_content": 2, "existing_content": 2 },
                "impact_analysis": { "new_content": 4 },
                "notification": { "new_content": 4 }
            }),
            Self::Gc => json!({
                "scheduler_enabled": true,
                "scheduler_period_minutes": 60,
                "max_duration_seconds": 600,
                "max_retry_count": 3,
                "idle_listener_enabled": true,
                "idle_listener_gc_duration_seconds": 300,
                "idle_listener_sampling_rate_seconds": 60
            }),
            Self::DbSyncTime => json!({ "db_sync_updates_time": "02:00" }),
            Self::SystemParameters => json!({
                "maxDiskDataUsage": 80,
                "monitorSamplingInterval": 300,
                "jobInterval": 43200,
                "allowSendingAnalytics": false,
                "httpsPort": 443,
                "jsFilesBatch": 100,
                "httpClientMaxConnections": 50,
                "httpClientMaxIdleConnections": 50
            }),
            Self::ImpactPathsPurger => json!({ "purge_from_start_enabled": false }),
        }
    }

    /// The error of a body that is not JSON or does not fit the shape.
    fn bad_body(self) -> XrayError {
        match self {
            Self::SystemParameters => {
                XrayError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, FAIL_PARSE)
            }
            Self::DbSyncTime => XrayError::new(StatusCode::BAD_REQUEST, WRONG_TIME),
            _ => XrayError::new(StatusCode::BAD_REQUEST, WRONG_JSON),
        }
    }
}

pub fn routes() -> Router<SharedState> {
    macro_rules! setting_route {
        ($s:expr) => {
            get(|st: State<SharedState>, _a: XrayAdmin| async move { read(st, $s).await }).put(
                |st: State<SharedState>, _a: XrayAdmin, body: Bytes| async move {
                    write(st, $s, body).await
                },
            )
        };
    }
    Router::new()
        .route(
            "/xray/api/v1/configuration/workersCount",
            setting_route!(Setting::WorkersCount),
        )
        .route("/xray/api/v1/configuration/gc", setting_route!(Setting::Gc))
        .route(
            "/xray/api/v1/configuration/dbsync/time",
            setting_route!(Setting::DbSyncTime),
        )
        .route(
            "/xray/api/v1/configuration/systemParameters",
            setting_route!(Setting::SystemParameters),
        )
        .route(
            "/xray/api/v1/configuration/impactPathsPurger",
            setting_route!(Setting::ImpactPathsPurger),
        )
}

/// Whether `a` and `b` are the same JSON kind (integers and other numbers
/// are told apart: a count never takes `1.5`).
fn same_kind(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.is_f64() == y.is_f64() || x.is_f64(),
        (Value::Bool(_), Value::Bool(_))
        | (Value::String(_), Value::String(_))
        | (Value::Object(_), Value::Object(_))
        | (Value::Array(_), Value::Array(_))
        | (Value::Null, Value::Null) => true,
        _ => false,
    }
}

/// `base` with every key of `patch` that `base` knows replaced; objects are
/// merged recursively, unknown keys are dropped. `Err` when a known key has
/// a value of another kind.
fn overlay(base: &Value, patch: &Map<String, Value>) -> Result<Value, ()> {
    let Value::Object(base) = base else {
        return Err(());
    };
    let mut out = base.clone();
    for (k, v) in patch {
        let Some(cur) = out.get_mut(k) else { continue };
        match (&*cur, v) {
            (Value::Object(_), Value::Object(p)) => *cur = overlay(cur, p)?,
            _ if same_kind(cur, v) => *cur = v.clone(),
            _ => return Err(()),
        }
    }
    Ok(Value::Object(out))
}

/// `HH:MM` with an hour below 24 and a minute below 60.
pub fn valid_time(s: &str) -> bool {
    let Some((h, m)) = s.split_once(':') else {
        return false;
    };
    let two_digits = |p: &str| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit());
    two_digits(h)
        && two_digits(m)
        && h.parse::<u8>().is_ok_and(|h| h < 24)
        && m.parse::<u8>().is_ok_and(|m| m < 60)
}

/// The document after a `PUT` of `body` onto `current`, or the error the
/// original answers.
pub fn apply(setting: Setting, current: &Value, body: &[u8]) -> Result<Value, XrayError> {
    let patch = match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => m,
        _ => return Err(setting.bad_body()),
    };
    if setting == Setting::DbSyncTime {
        match patch.get("db_sync_updates_time") {
            Some(Value::String(t)) if valid_time(t) => {}
            _ => return Err(setting.bad_body()),
        }
    }
    overlay(current, &patch).map_err(|()| setting.bad_body())
}

/// The success answer of a `PUT` that stored `doc`.
pub fn put_answer(setting: Setting, doc: &Value) -> Response {
    match setting {
        Setting::Gc => info(StatusCode::OK, GC_UPDATED),
        Setting::WorkersCount => info(StatusCode::OK, WORKERS_UPDATED),
        Setting::DbSyncTime => info(
            StatusCode::OK,
            format!(
                "Successfully updated db sync daily updates time to {}",
                doc["db_sync_updates_time"].as_str().unwrap_or_default()
            ),
        ),
        Setting::SystemParameters => Json(json!({})).into_response(),
        Setting::ImpactPathsPurger => info(StatusCode::OK, PURGER_UPDATED),
    }
}

fn db_error(e: arsenal_store::Error) -> XrayError {
    tracing::warn!(error = %e, "compat xray settings query failed");
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

/// The current document: the stored value over the defaults.
pub async fn load(db: &StorePool, setting: Setting) -> Result<Value, XrayError> {
    let stored: Option<Value> =
        arsenal_store::query_scalar("SELECT value FROM compat_xr_settings WHERE name = $1")
            .bind(setting.key())
            .fetch_optional(db)
            .await
            .map_err(db_error)?;
    let defaults = setting.defaults();
    Ok(match stored {
        Some(Value::Object(m)) => overlay(&defaults, &m).unwrap_or(defaults),
        _ => defaults,
    })
}

async fn store(db: &StorePool, setting: Setting, doc: &Value) -> Result<(), XrayError> {
    arsenal_store::query(
        "INSERT INTO compat_xr_settings (name, value) VALUES ($1, $2)
         ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(setting.key())
    .bind(doc)
    .execute(db)
    .await
    .map_err(db_error)?;
    Ok(())
}

async fn read(State(state): State<SharedState>, setting: Setting) -> Response {
    match load(&state.db, setting).await {
        Ok(doc) => Json(doc).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn write(State(state): State<SharedState>, setting: Setting, body: Bytes) -> Response {
    let run = async {
        let current = load(&state.db, setting).await?;
        let doc = apply(setting, &current, &body)?;
        store(&state.db, setting, &doc).await?;
        Ok::<_, XrayError>(put_answer(setting, &doc))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    async fn body_of(r: Response) -> Value {
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let b = axum::body::to_bytes(r.into_body(), 64 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&b).unwrap()
    }

    #[test]
    fn worker_lanes_have_the_observed_shapes() {
        let w = Setting::WorkersCount.defaults();
        for lane in ["index", "persist", "analysis", "policy_enforcer"] {
            assert!(w[lane]["new_content"].is_u64());
            assert!(w[lane]["existing_content"].is_u64());
        }
        for lane in ["impact_analysis", "notification"] {
            assert!(w[lane]["new_content"].is_u64());
            assert!(w[lane].get("existing_content").is_none());
        }
    }

    #[test]
    fn gc_and_system_parameters_carry_the_observed_fields() {
        let gc = Setting::Gc.defaults();
        for k in [
            "scheduler_period_minutes",
            "max_duration_seconds",
            "max_retry_count",
            "idle_listener_gc_duration_seconds",
            "idle_listener_sampling_rate_seconds",
        ] {
            assert!(gc[k].is_u64(), "{k}");
        }
        assert!(gc["scheduler_enabled"].is_boolean());
        assert!(gc["idle_listener_enabled"].is_boolean());
        let sp = Setting::SystemParameters.defaults();
        assert!(sp["allowSendingAnalytics"].is_boolean());
        for k in [
            "maxDiskDataUsage",
            "monitorSamplingInterval",
            "jobInterval",
            "httpsPort",
            "jsFilesBatch",
            "httpClientMaxConnections",
            "httpClientMaxIdleConnections",
        ] {
            assert!(sp[k].is_u64(), "{k}");
        }
        assert!(valid_time(
            Setting::DbSyncTime.defaults()["db_sync_updates_time"]
                .as_str()
                .unwrap()
        ));
    }

    #[test]
    fn times_must_be_hour_minutes() {
        for ok in ["00:00", "23:59", "02:07"] {
            assert!(valid_time(ok), "{ok}");
        }
        for bad in [
            "25:99", "24:00", "12:60", "2:00", "12:0", "1200", "ab:cd", "",
        ] {
            assert!(!valid_time(bad), "{bad}");
        }
    }

    #[test]
    fn overlay_replaces_known_keys_and_drops_unknown_ones() {
        let base = Setting::Gc.defaults();
        let patch = json!({"max_retry_count": 4, "nope": 1});
        let out = overlay(&base, patch.as_object().unwrap()).unwrap();
        assert_eq!(out["max_retry_count"], 4);
        assert!(out.get("nope").is_none());
        assert_eq!(out["scheduler_enabled"], true);
        let wrong = json!({"scheduler_enabled": "yes"});
        assert!(overlay(&base, wrong.as_object().unwrap()).is_err());
        let fraction = json!({"max_retry_count": 1.5});
        assert!(overlay(&base, fraction.as_object().unwrap()).is_err());
    }

    #[test]
    fn overlay_merges_worker_lanes() {
        let base = Setting::WorkersCount.defaults();
        let patch = json!({"index": {"new_content": 2}});
        let out = overlay(&base, patch.as_object().unwrap()).unwrap();
        assert_eq!(
            out["index"],
            json!({"new_content": 2, "existing_content": 4})
        );
        assert!(overlay(&base, json!({"index": 3}).as_object().unwrap()).is_err());
    }

    #[test]
    fn apply_reports_each_settings_error() {
        let e = |s: Setting, b: &str| apply(s, &s.defaults(), b.as_bytes()).unwrap_err();
        let gc = e(Setting::Gc, "notjson");
        assert_eq!(
            (gc.status, gc.message.as_str()),
            (StatusCode::BAD_REQUEST, WRONG_JSON)
        );
        let w = e(Setting::WorkersCount, "notjson");
        assert_eq!(
            (w.status, w.message.as_str()),
            (StatusCode::BAD_REQUEST, WRONG_JSON)
        );
        let sp = e(Setting::SystemParameters, "notjson");
        assert_eq!(
            (sp.status, sp.message.as_str()),
            (StatusCode::UNSUPPORTED_MEDIA_TYPE, FAIL_PARSE)
        );
        let t = e(Setting::DbSyncTime, r#"{"db_sync_updates_time":"25:99"}"#);
        assert_eq!(
            (t.status, t.message.as_str()),
            (StatusCode::BAD_REQUEST, WRONG_TIME)
        );
        let ok = apply(
            Setting::DbSyncTime,
            &Setting::DbSyncTime.defaults(),
            br#"{"db_sync_updates_time":"02:01","scheduled_time":"x"}"#,
        )
        .unwrap();
        assert_eq!(ok, json!({"db_sync_updates_time": "02:01"}));
    }

    #[tokio::test]
    async fn put_answers_use_the_original_texts() {
        let doc = json!({"db_sync_updates_time": "03:04"});
        assert_eq!(
            body_of(put_answer(Setting::DbSyncTime, &doc)).await,
            json!({"info": "Successfully updated db sync daily updates time to 03:04"})
        );
        assert_eq!(
            body_of(put_answer(Setting::Gc, &doc)).await["info"],
            GC_UPDATED
        );
        assert_eq!(
            body_of(put_answer(Setting::WorkersCount, &doc)).await["info"],
            WORKERS_UPDATED
        );
        assert_eq!(
            body_of(put_answer(Setting::SystemParameters, &doc)).await,
            json!({})
        );
    }

    #[test]
    fn every_setting_has_its_own_key() {
        let all = [
            Setting::WorkersCount,
            Setting::Gc,
            Setting::DbSyncTime,
            Setting::SystemParameters,
            Setting::ImpactPathsPurger,
        ];
        let keys: std::collections::HashSet<_> = all.iter().map(|s| s.key()).collect();
        assert_eq!(keys.len(), all.len());
        assert!(Setting::ImpactPathsPurger.defaults()["purge_from_start_enabled"].is_boolean());
    }
}
