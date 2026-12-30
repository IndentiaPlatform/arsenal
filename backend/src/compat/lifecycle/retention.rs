//! Release bundle (v1) retention settings (task 2.6, REQ-LIFECYCLE-036):
//! `GET /artifactory/api/v1/bundle/retention/config` and `.../config/enable`.
//!
//! Changing them is a global setting the original does not exercise, so this
//! instance answers its static defaults, read-only.

use axum::{routing::get, Json, Router};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;

/// The retention config path.
pub const CONFIG_PATH: &str = "/artifactory/api/v1/bundle/retention/config";

/// Whether automatic retention runs.
pub const AUTOMATIC: bool = false;
/// Versions kept per release bundle when retention runs.
pub const VERSIONS_TO_KEEP: u64 = 10;
/// Days a version is kept when retention runs.
pub const MAX_DAYS_TO_KEEP: u64 = 365;
/// When retention runs (Quartz cron: daily at 02:00).
pub const CRON_PATTERN: &str = "0 0 2 * * ?";

/// `GET config`.
pub fn config_body() -> Value {
    json!({
        "automatic": AUTOMATIC,
        "num_of_versions_to_keep_per_release_bundle": VERSIONS_TO_KEEP,
        "max_days_to_keep": MAX_DAYS_TO_KEEP,
        "cron_pattern": CRON_PATTERN,
    })
}

/// `GET config/enable`.
pub fn enable_body() -> Value {
    json!({ "enable": AUTOMATIC })
}

/// The retention routes.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(CONFIG_PATH, get(config))
        .route(&format!("{CONFIG_PATH}/enable"), get(enable))
}

async fn config(CompatUser(_user): CompatUser) -> Json<Value> {
    Json(config_body())
}

async fn enable(CompatUser(_user): CompatUser) -> Json<Value> {
    Json(enable_body())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_has_the_typed_fields() {
        let b = config_body();
        assert!(b["automatic"].is_boolean());
        assert!(b["num_of_versions_to_keep_per_release_bundle"].is_number());
        assert!(b["max_days_to_keep"].is_number());
        assert!(b["cron_pattern"].is_string());
    }

    #[test]
    fn enable_mirrors_automatic() {
        assert_eq!(enable_body(), json!({ "enable": false }));
        assert_eq!(enable_body()["enable"], config_body()["automatic"]);
    }

    #[test]
    fn routes_build() {
        let _: Router<SharedState> = routes();
    }
}
