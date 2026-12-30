//! Plan task 9.5 (REQ-PLATFORM-043..045): the event service's own routes.
//!
//! - `GET /event/api/v1/system/ping`: text `OK`; `.../system/{liveness,
//!   readiness}`: `{code:"OK"}`. Anonymous or Bearer; Basic and API keys
//!   answer `401 AUTHENTICATION_REQUIRED` (the OneModel probe handlers).
//! - `GET /event/api/v1/system/caches/<name>`: the cache's state;
//!   `POST .../caches/<name>/refresh`: `204`. The only cache is `domains`
//!   (the static event domain catalogue, [`super::domains`]); any other name
//!   is `404` "cannot find this cache".
//! - `GET /event/api/v1/troubleshooting/status`: troubleshooting is off and
//!   its API disabled, so `.../troubleshooting/{count,subscriptions}` are
//!   `404`.
//!
//! Everything but the probes is Bearer + admin. The probes are on the
//! anonymous table (`../anonymous.rs`); nothing here touches the database.

use std::sync::atomic::{AtomicI64, Ordering};

use axum::{extract::Path, http::StatusCode, response::IntoResponse, routing::get, Json, Router};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::platform::auth::BearerOnly;
use crate::compat::platform::onemodel::{live, ping, ready};

use super::api::{admin, ApiResult};

const BASE: &str = "/event/api/v1";

/// The one cache the event service reports.
pub const DOMAINS_CACHE: &str = "domains";

/// Milliseconds of the last `domains` refresh; `0` until the first read.
static DOMAINS_REFRESHED_MS: AtomicI64 = AtomicI64::new(0);

/// The routes of the event service's system and troubleshooting API.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{BASE}/system/ping"), get(ping))
        .route(&format!("{BASE}/system/liveness"), get(live))
        .route(&format!("{BASE}/system/readiness"), get(ready))
        .route(&format!("{BASE}/system/caches/{{name}}"), get(cache_status))
        .route(
            &format!("{BASE}/system/caches/{{name}}/refresh"),
            axum::routing::post(cache_refresh),
        )
        .route(
            &format!("{BASE}/troubleshooting/status"),
            get(troubleshooting_status),
        )
        .route(
            &format!("{BASE}/troubleshooting/{{what}}"),
            get(troubleshooting_disabled),
        )
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn known_cache(name: &str) -> ApiResult<()> {
    if name == DOMAINS_CACHE {
        Ok(())
    } else {
        Err(ArtifactoryError::not_found(format!(
            "cannot find this cache: {name}"
        )))
    }
}

/// The state document of a cache refreshed at `refreshed_ms`. The domain
/// catalogue is compiled in, so a refresh always succeeds.
pub fn cache_doc(refreshed_ms: i64) -> Value {
    json!({
        "initialized": true,
        "error": "",
        "last_try": refreshed_ms,
        "last_success": refreshed_ms,
    })
}

/// The last refresh, set to now on first use.
fn refreshed_ms() -> i64 {
    let now = now_ms();
    match DOMAINS_REFRESHED_MS.compare_exchange(0, now, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => now,
        Err(previous) => previous,
    }
}

async fn cache_status(caller: BearerOnly, Path(name): Path<String>) -> ApiResult<Json<Value>> {
    admin(&caller)?;
    known_cache(&name)?;
    Ok(Json(cache_doc(refreshed_ms())))
}

async fn cache_refresh(caller: BearerOnly, Path(name): Path<String>) -> ApiResult<StatusCode> {
    admin(&caller)?;
    known_cache(&name)?;
    DOMAINS_REFRESHED_MS.store(now_ms(), Ordering::Release);
    Ok(StatusCode::NO_CONTENT)
}

/// Troubleshooting is not offered: both switches are off.
pub fn troubleshooting_doc() -> Value {
    json!({ "troubleshooting_enabled": false, "api_enabled": false })
}

async fn troubleshooting_status(caller: BearerOnly) -> ApiResult<Json<Value>> {
    admin(&caller)?;
    Ok(Json(troubleshooting_doc()))
}

/// `count`, `subscriptions` and anything else under troubleshooting: the
/// API is disabled.
async fn troubleshooting_disabled(
    caller: BearerOnly,
    Path(what): Path<String>,
) -> ApiResult<impl IntoResponse> {
    admin(&caller)?;
    Err::<(), _>(ArtifactoryError::not_found(format!(
        "troubleshooting API is disabled: {what}"
    )))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_domains_cache_is_known() {
        assert!(known_cache("domains").is_ok());
        let err = known_cache("nocache").unwrap_err();
        assert_eq!(err.status, StatusCode::NOT_FOUND);
        assert!(err.messages[0].contains("cannot find this cache"));
    }

    #[test]
    fn cache_doc_has_the_observed_types() {
        let doc = cache_doc(42);
        assert!(doc["initialized"].is_boolean());
        assert!(doc["error"].is_string());
        assert_eq!(doc["last_try"], 42);
        assert_eq!(doc["last_success"], 42);
    }

    #[test]
    fn refresh_time_is_stable_until_refreshed() {
        let first = refreshed_ms();
        assert!(first > 0);
        assert_eq!(refreshed_ms(), first);
    }

    #[test]
    fn troubleshooting_api_is_disabled() {
        let doc = troubleshooting_doc();
        assert_eq!(doc["api_enabled"], false);
        assert_eq!(doc["troubleshooting_enabled"], false);
    }
}
