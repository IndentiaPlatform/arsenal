//! Leftover compat features (wave `rest`): `later-misc`, `jf-cli-later`,
//! `ai` and `other-products`.
//!
//! Two routers, both registered in [`super::router`]:
//! - [`routes`]: behind the compat auth layer, for `/artifactory/api/...` and
//!   `/access/api/...` paths. Static routes win over the `/artifactory/*rest`
//!   content dispatch, so content needs no hook for them.
//! - [`edge_routes`]: outside the compat auth layer, for absent services and
//!   the endpoints that authenticate themselves (`/pipelines`, `/jfbus`,
//!   `/mcp`, `/ml`, ...).
//!
//! New code of this wave lives only here and in [`super::workers`]; existing
//! files get one-line hooks (see `compat/PLAN-rest.md`, "Hooks").

pub mod absent;
pub mod access_backup;
pub mod access_rules;
pub mod admin;
pub mod ansible_galaxy;
pub mod aql_conan;
pub mod aql_ext;
pub mod aql_repos;
pub mod auditor;
pub mod build_perms;
pub mod edge;
pub mod format_ops;
pub mod hf_tree;
pub mod jfbus;
pub mod keypairs_ext;
pub mod license_studio;
pub mod mcp_gate;
pub mod mcp_registry;
pub mod mcp_server;
pub mod misc;
pub mod ml;
pub mod npm_layout;
pub mod npm_web_login;
pub mod package_reroute;
pub mod paths;
pub mod perm_v1;
pub mod pipeline_actions;
pub mod plugins;
pub mod project_builds;
pub mod propertysets;
pub mod replication_budget;
pub mod repo_rules;
pub mod settings;
pub mod signed_url;
pub mod system_repos;
pub mod webdav;

use axum::Router;

use crate::api::SharedState;

/// Paths of this wave the instance CORS layer must not see (hook H12 in
/// `compat/nexus/cors.rs`): it answers every `OPTIONS` itself, so these
/// routes could never give their own `OPTIONS` answer.
pub fn bypasses_cors(path: &str) -> bool {
    mcp_gate::owns_path(path) || package_reroute::owns_path(path)
}

/// Routes behind the compat auth layer.
pub fn routes(_state: &SharedState) -> Router<SharedState> {
    Router::new()
        .merge(license_studio::routes())
        .merge(package_reroute::routes())
        .merge(npm_web_login::routes())
        .merge(plugins::routes())
        .merge(admin::routes())
        .merge(access_backup::routes())
        .merge(signed_url::routes())
        .merge(keypairs_ext::routes())
        .merge(propertysets::routes())
        .merge(perm_v1::routes())
        .merge(npm_layout::routes())
        .merge(misc::routes())
        .merge(format_ops::routes())
}

/// Routes outside the compat auth layer (absent services, self-authenticating
/// endpoints). Handlers that read switches take the state as an extractor.
pub fn edge_routes() -> Router<SharedState> {
    Router::new()
        .merge(absent::routes())
        .merge(ml::routes())
        .merge(mcp_gate::routes())
        .merge(jfbus::routes())
        .merge(misc::edge_routes())
}

#[cfg(ak_test_shard = "router")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::{test_native, test_state};
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::any;
    use tower::ServiceExt;

    async fn status(app: Router, path: &str) -> StatusCode {
        app.oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn later_routes_win_over_the_content_wildcard() {
        // Mirrors the compat router: content owns `/artifactory/*rest`, and a
        // static `/artifactory/api/...` route merged from this module wins.
        let state = test_state();
        let app: Router = routes(&state)
            .route(
                "/artifactory/api/compat-later-probe",
                any(|| async { StatusCode::ACCEPTED }),
            )
            .merge(Router::new().route(
                "/artifactory/{*rest}",
                any(|| async { StatusCode::IM_A_TEAPOT }),
            ))
            .merge(edge_routes())
            .with_state(state);
        assert_eq!(
            status(app.clone(), "/artifactory/api/compat-later-probe").await,
            StatusCode::ACCEPTED
        );
        assert_eq!(
            status(app, "/artifactory/repo/a.txt").await,
            StatusCode::IM_A_TEAPOT
        );
    }

    #[test]
    fn cors_bypass_covers_mcp_and_package_reroute_only() {
        assert!(bypasses_cors("/mcp"));
        assert!(bypasses_cors("/artifactory/api/package-reroute"));
        assert!(bypasses_cors("/package-reroute/config"));
        assert!(!bypasses_cors("/artifactory/api/repositories"));
        assert!(!bypasses_cors("/package-rerouted"));
    }

    #[tokio::test]
    async fn compat_router_with_later_and_workers_builds() {
        // axum panics on a duplicate route at construction: this is the
        // merge-time collision detector for the other waves (PLAN R.2).
        let _ = crate::compat::router(&test_state(), test_native());
    }

    #[tokio::test]
    async fn full_router_builds_without_route_collisions() {
        let _ = crate::api::routes::create_router(test_state());
    }
}
