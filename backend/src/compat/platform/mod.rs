//! JFrog platform services of the Access wave (`compat/PLAN-access.md`):
//! router health, the event service, JFConnect, OneModel, the event bus,
//! Mission Control, RTFS and the web-UI gateway.
//!
//! Each prefix the platform owns is answered here: a path no task serves
//! yet gets `501` instead of falling through to the format routes, whose
//! repository-visibility middleware would read the first segment as an
//! unknown repository key and answer `404 Repository not found`.

use axum::{routing::any, Router};

use crate::api::SharedState;

pub mod anonymous;
pub mod api_reads;
pub mod auth;
pub mod bus;
pub mod certificates;
pub mod client_api;
pub mod connect;
pub mod dashboard;
pub mod events;
pub mod gateway;
pub mod maintenance;
pub mod onemodel;
pub mod ops;
pub mod options;
pub mod readouts;
pub mod system;
pub mod ui;

/// Top-level URL prefixes owned by the platform services.
/// `/jfbus` is owned whole by [`bus`]; `/mc` is not deployed (see
/// `federation::undeployed`).
pub const PREFIXES: [&str; 6] = [
    "/router",
    "/ui",
    "/event",
    "/jfconnect",
    "/onemodel",
    "/rtfs",
];

/// An audit row for an admin write of the platform APIs (review m16), as
/// the native webhook and settings APIs write one.
pub(crate) async fn audit_admin_write(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    resource: &str,
    details: serde_json::Value,
) {
    use crate::services::audit_service::{
        audit_fire_and_forget, AuditAction, AuditEntry, ResourceType,
    };
    audit_fire_and_forget(
        state.db.clone(),
        AuditEntry::for_principal(AuditAction::SettingChanged, ResourceType::Setting, user)
            .resource_name(resource)
            .details(details),
    )
    .await;
}

/// The platform routes, merged inside the compat auth layer.
pub fn routes() -> Router<SharedState> {
    options::with_allow(
        system::routes()
            .merge(connect::routes())
            .merge(onemodel::routes())
            .merge(readouts::routes())
            .merge(certificates::routes())
            .merge(ops::routes())
            .merge(maintenance::routes())
            .merge(gateway::routes())
            .merge(gateway::stateful_routes())
            .merge(dashboard::routes())
            .merge(events::api::routes())
            .merge(events::service::routes())
            .merge(bus::routes())
            .merge(ui::routes())
            .merge(api_reads::routes())
            .merge(fallback_routes(&PREFIXES)),
    )
}

/// `P`, `P/` and `P/*rest` for every prefix, answered by the compat
/// layer's `501`. Generic over the state so tests can build it bare;
/// shared with the federation module.
pub(crate) fn fallback_routes<S: Clone + Send + Sync + 'static>(prefixes: &[&str]) -> Router<S> {
    prefixes.iter().fold(Router::new(), |r, prefix| {
        r.route(prefix, any(super::not_implemented))
            .route(&format!("{prefix}/"), any(super::not_implemented))
            .route(&format!("{prefix}/{{*rest}}"), any(super::not_implemented))
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    /// Status of `method path` against a bare router.
    pub(crate) async fn status_of(app: Router, method: &str, path: &str) -> StatusCode {
        app.oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
    }

    #[tokio::test]
    async fn every_platform_prefix_answers_not_implemented() {
        let app: Router = fallback_routes(&PREFIXES);
        for prefix in PREFIXES {
            for path in [
                prefix.to_string(),
                format!("{prefix}/"),
                format!("{prefix}/api/v1/unknown"),
            ] {
                for method in ["GET", "POST", "DELETE"] {
                    assert_eq!(
                        status_of(app.clone(), method, &path).await,
                        StatusCode::NOT_IMPLEMENTED,
                        "{method} {path}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn prefixes_match_whole_segments_only() {
        // `/mc` must not swallow the native `/mcp` routes, nor `/ui` a
        // repository called `uix`.
        let app: Router = fallback_routes(&PREFIXES);
        for path in ["/mcp/pending-summary", "/uix/a.txt", "/eventstream"] {
            assert_eq!(
                status_of(app.clone(), "GET", path).await,
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
    }
}
