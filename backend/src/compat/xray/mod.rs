//! The Xray-compatible HTTP surface (`/xray/...`, wave scan).
//!
//! [`routes`] sits behind the compat auth layer and owns the `/xray/*rest`
//! wildcard: a path no Xray route serves answers the original router's plain
//! `404 page not found`, not the compat placeholder's `501`. Static `/xray`
//! routes other modules register (the License Studio of
//! [`crate::compat::later::license_studio`]) win over the wildcard.
//!
//! The scanning engine lives in [`crate::compat::scan`]; this module only
//! shapes the wire.

pub mod af_security;
pub mod artifact_info;
pub mod audit;
pub mod binmgr;
pub mod builds;
pub mod bundles;
pub mod components;
pub mod config_io;
pub mod cwe;
pub mod events;
pub mod export;
pub mod graph;
pub mod ignore_model;
pub mod ignore_rules;
pub mod impact;
pub mod index_lists;
pub mod indexer;
pub mod instance;
pub mod licenses;
pub mod policies;
pub mod policy_model;
pub mod projects;
pub mod report_model;
pub mod report_rows;
pub mod reports;
pub mod sbom_search;
pub mod scan_graph;
pub mod scan_jobs;
pub mod scan_status;
pub mod settings;
pub mod summary;
pub mod system;
pub mod technologies;
pub mod updates;
pub mod violations;
pub mod watch_model;
pub mod watches;
pub mod webhook_model;
pub mod webhooks;
pub mod wire;

use axum::routing::any;
use axum::Router;

use crate::api::SharedState;
use crate::compat::later::edge::router_404;

/// The Xray routes, merged into the auth-layered compat chain by
/// [`crate::compat::router`].
pub fn routes(state: &SharedState) -> Router<SharedState> {
    std::sync::LazyLock::force(&crate::compat::scan::research::CATALOG);
    // The scan worker that watches native scan results (plan 0.3).
    crate::compat::scan::worker::start(state);
    // Licence overrides behind the License Studio write routes (plan 3.4).
    licenses::install(state);
    // Report jobs a restart interrupted (plan 6.1).
    reports::install(state);
    system::routes()
        .merge(binmgr::routes())
        .merge(builds::routes())
        .merge(bundles::routes())
        .merge(index_lists::routes())
        .merge(policies::routes())
        .merge(watches::routes())
        .merge(webhooks::routes())
        .merge(scan_status::routes())
        .merge(artifact_info::routes())
        .merge(summary::routes())
        .merge(graph::routes())
        .merge(components::routes())
        .merge(licenses::routes())
        .merge(events::routes())
        .merge(export::routes())
        .merge(technologies::routes())
        .merge(violations::routes())
        .merge(scan_jobs::routes())
        .merge(scan_graph::routes())
        .merge(ignore_rules::routes())
        .merge(reports::routes())
        .merge(sbom_search::routes())
        .merge(impact::routes())
        .merge(settings::routes())
        .merge(updates::routes())
        .merge(audit::routes())
        .merge(config_io::routes())
        .merge(af_security::routes())
        .merge(instance::routes())
        .merge(indexer::routes())
        .merge(surface())
}

/// The routing table, generic over the state so tests can build it bare.
fn surface<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route("/xray/{*rest}", any(|| async { router_404() }))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::{test_native, test_state};
    use axum::body::Body;
    use axum::http::{header, Method, Request, StatusCode};
    use axum::response::Response;
    use tower::ServiceExt;

    async fn send(app: &Router, method: Method, path: &str) -> (StatusCode, String, String) {
        let resp: Response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_owned())
            .unwrap_or_default();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        (status, ct, String::from_utf8_lossy(&body).into_owned())
    }

    fn full_router() -> Router {
        crate::compat::router(&test_state(), test_native()).with_state(test_state())
    }

    #[tokio::test]
    async fn unknown_xray_paths_answer_the_router_404() {
        let app: Router = surface();
        for (m, p) in [
            (Method::GET, "/xray/api/v1/nope"),
            (Method::POST, "/xray/api/v2/internal/unknown"),
            (Method::DELETE, "/xray/ui/whatever/x"),
        ] {
            let (status, ct, body) = send(&app, m.clone(), p).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{m} {p}");
            assert_eq!(ct, "text/plain; charset=utf-8", "{m} {p}");
            assert_eq!(body, "404 page not found", "{m} {p}");
        }
    }

    #[tokio::test]
    async fn anonymous_system_probes_reach_the_xray_router() {
        // Admitted by the auth layer and answered by `xray`, not by the
        // `501` placeholder or the content dispatcher.
        let app = full_router();
        for p in [
            "/xray/api/v1/system/ping",
            "/xray/api/v1/system/version",
            "/xray/api/v1/system/liveness",
            "/xray/api/v1/system/readiness",
        ] {
            let (status, _, body) = send(&app, Method::GET, p).await;
            assert_ne!(status, StatusCode::UNAUTHORIZED, "{p}");
            assert_ne!(status, StatusCode::NOT_IMPLEMENTED, "{p}: {body}");
        }
    }

    #[tokio::test]
    async fn system_reads_answer_their_documents() {
        let app = full_router();
        let (status, _, body) = send(&app, Method::GET, "/xray/api/v1/system/ping").await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::OK, r#"{"status":"pong"}"#)
        );
        let (status, _, body) = send(&app, Method::GET, "/xray/api/v1/system/version").await;
        assert_eq!(status, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v, system::version_doc());
        let (status, _, body) = send(&app, Method::GET, "/xray/api/v1/system/liveness").await;
        assert_eq!(status, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v, system::probe_doc(true));
        // The security centre is not offered: the CLI skips it on `404`.
        let app: Router = surface();
        let (status, _, _) = send(&app, Method::GET, "/xray/api/v1/xsc/system/version").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn authenticated_system_reads_need_credentials() {
        let app = full_router();
        for p in [
            "/xray/api/v1/system/user_ping",
            "/xray/api/v1/system/instanceinformation",
            "/xray/api/v2/internal/system/health",
            "/xray/api/v1/license/status",
            "/xray/api/v1/license/details",
        ] {
            let (status, _, _) = send(&app, Method::GET, p).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{p}");
        }
    }

    #[tokio::test]
    async fn other_xray_paths_need_credentials() {
        let app = full_router();
        for (m, p) in [
            (Method::GET, "/xray/api/v1/watches"),
            (Method::GET, "/xray/api/v2/policies"),
            (Method::GET, "/xray/api/v1/system/info"),
            (Method::GET, "/xray/api/v1/unknown"),
            (Method::POST, "/xray/api/v1/artifact/status"),
            (Method::POST, "/xray/api/v1/stats/indexStatus"),
            (Method::POST, "/xray/api/v2/index"),
            (Method::POST, "/xray/api/v1/forceReindex"),
        ] {
            let (status, _, body) = send(&app, m.clone(), p).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{m} {p}");
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["error"], crate::compat::auth::AUTH_REQUIRED, "{m} {p}");
        }
    }

    #[tokio::test]
    async fn license_studio_routes_win_over_the_wildcard() {
        let app: Router = crate::compat::later::license_studio::routes().merge(surface());
        // The License Studio handler runs (its extractor refuses the missing
        // principal); the wildcard would have answered `404`.
        let (status, _, _) = send(&app, Method::DELETE, "/xray/api/v1/licenses/assign").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        // Its own router-404 routes are unchanged.
        let (status, _, body) = send(&app, Method::POST, "/xray/api/v1/licenses").await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::NOT_FOUND, "404 page not found")
        );
    }
}
