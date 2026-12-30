//! `POST|DELETE /v1/recovery-mode` (REQ-NEXUS-SYSTEM-026).
//!
//! Nexus's recovery mode only pauses its own blob-store reconciliation
//! tasks; the server stays readable and writable. The fork has no such
//! task to pause, so the switch is a process-wide flag that changes no
//! behaviour: both calls are idempotent 204s.

use std::sync::atomic::{AtomicBool, Ordering};

use axum::{http::StatusCode, routing::post, Router};

use crate::api::SharedState;

pub const RECOVERY_MODE: &str = "/service/rest/v1/recovery-mode";

static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn routes() -> Router<SharedState> {
    Router::new().route(RECOVERY_MODE, post(enable).delete(disable))
}

/// Whether recovery mode is currently switched on.
pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

async fn enable() -> StatusCode {
    ENABLED.store(true, Ordering::Relaxed);
    StatusCode::NO_CONTENT
}

async fn disable() -> StatusCode {
    ENABLED.store(false, Ordering::Relaxed);
    StatusCode::NO_CONTENT
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn switching_is_idempotent_no_content() {
        assert_eq!(enable().await, StatusCode::NO_CONTENT);
        assert_eq!(enable().await, StatusCode::NO_CONTENT);
        assert!(is_enabled());
        assert_eq!(disable().await, StatusCode::NO_CONTENT);
        assert_eq!(disable().await, StatusCode::NO_CONTENT);
        assert!(!is_enabled());
    }

    #[test]
    fn both_methods_need_nexus_admin() {
        use crate::compat::nexus::authz::ENDPOINTS;
        for m in ["POST", "DELETE"] {
            let row = ENDPOINTS
                .iter()
                .find(|e| e.method == m && e.pattern == RECOVERY_MODE)
                .expect("authz row");
            assert_eq!(row.permission, Some("nexus:*"));
        }
    }
}
