//! Plan task 8.2 (REQ-PLATFORM-003): the JFConnect service probes.
//!
//! - `GET /jfconnect/api/v1/system/{liveness,readiness}`: `{code:"OK"}`,
//!   anonymous or Bearer (on the anonymous table, PLATFORM-043).
//! - `GET .../system/service_id`: text `jfcon@artifact-keeper`, Bearer only.
//! - `GET .../system/jpd_id`: text, the platform deployment id: a UUID
//!   generated on first use and kept in `system_settings` under
//!   [`JPD_ID_KEY`], Bearer only.
//!
//! Basic and API-key callers get `401 AUTHENTICATION_REQUIRED` everywhere.

use arsenal_store::StorePool;
use axum::{extract::State, response::Response, routing::get, Router};
use serde_json::Value;

use crate::api::SharedState;
use crate::compat::error::AccessError;

use super::auth::BearerOnly;
use super::onemodel::{live, ready, text};

/// The JFConnect service id.
pub const SERVICE_ID: &str = "jfcon@artifact-keeper";

/// The `system_settings` key of the platform deployment id.
pub const JPD_ID_KEY: &str = "compat.platform.jpd_id";

const SYS: &str = "/jfconnect/api/v1/system";

/// The routes of the JFConnect service.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{SYS}/liveness"), get(live))
        .route(&format!("{SYS}/readiness"), get(ready))
        .route(&format!("{SYS}/service_id"), get(service_id))
        .route(&format!("{SYS}/jpd_id"), get(jpd_id))
}

async fn service_id(_: BearerOnly) -> Response {
    text(SERVICE_ID)
}

async fn jpd_id(_: BearerOnly, State(state): State<SharedState>) -> Result<Response, AccessError> {
    Ok(text(platform_id(&state.db).await?))
}

/// A stored id if it is a UUID (a hand-edited row is regenerated).
fn stored_uuid(v: &Value) -> Option<String> {
    v.as_str()
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .map(|u| u.hyphenated().to_string())
}

fn internal(e: impl std::fmt::Display) -> AccessError {
    AccessError::internal(e)
}

/// The platform deployment id, created on first use; a racing first
/// caller's id wins.
pub async fn platform_id(db: &StorePool) -> Result<String, AccessError> {
    let read = || async {
        arsenal_store::query_scalar::<_, Value>("SELECT value FROM system_settings WHERE key = $1")
            .bind(JPD_ID_KEY)
            .fetch_optional(db)
            .await
            .map_err(internal)
    };
    if let Some(id) = read().await?.as_ref().and_then(stored_uuid) {
        return Ok(id);
    }
    arsenal_store::query(
        "INSERT INTO system_settings (key, value) VALUES ($1, $2) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW() \
         WHERE jsonb_typeof(system_settings.value) <> 'string'",
    )
    .bind(JPD_ID_KEY)
    .bind(Value::String(uuid::Uuid::new_v4().to_string()))
    .execute(db)
    .await
    .map_err(internal)?;
    read()
        .await?
        .as_ref()
        .and_then(stored_uuid)
        .ok_or_else(|| internal("platform deployment id is not a UUID"))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn service_id_is_a_jfcon_id() {
        assert!(SERVICE_ID.starts_with("jfcon@"));
    }

    #[test]
    fn only_uuids_are_taken_from_the_store() {
        let id = "3F2504E0-4F89-11D3-9A0C-0305E82C3301";
        assert_eq!(
            stored_uuid(&json!(id)).as_deref(),
            Some("3f2504e0-4f89-11d3-9a0c-0305e82c3301")
        );
        assert_eq!(stored_uuid(&json!("nope")), None);
        assert_eq!(stored_uuid(&json!(5)), None);
        assert_eq!(stored_uuid(&Value::Null), None);
    }

    #[test]
    fn the_id_routes_are_not_anonymous() {
        use super::super::anonymous::may_reach;
        use axum::http::Method;
        assert!(!may_reach(&Method::GET, &format!("{SYS}/service_id")));
        assert!(!may_reach(&Method::GET, &format!("{SYS}/jpd_id")));
        assert!(may_reach(&Method::GET, &format!("{SYS}/liveness")));
    }

    #[tokio::test]
    async fn the_platform_id_is_stable() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let a = platform_id(&db).await.unwrap();
        let b = platform_id(&db).await.unwrap();
        assert_eq!(a, b);
        assert!(uuid::Uuid::parse_str(&a).is_ok());
    }
}
