//! Release lifecycle (wave `lifecycle`): release bundles v2, stages and
//! lifecycles, promotions, evidence and event subscriptions.
//!
//! The module owns three URL spaces that are not compat [`super::PREFIXES`]:
//! `/lifecycle`, `/evidence` and `/event`. Each gets a `501` fallback here so
//! an unimplemented path answers "not implemented" instead of falling through
//! to the format routes' `404 Repository not found`. Its `/artifactory/api/..`
//! and `/access/api/..` routes are static, so axum prefers them over the
//! `/artifactory/*rest` content dispatch and the `/access/*rest` placeholder.

pub mod auth;
pub mod authz;
pub mod bundles;
pub mod error;
pub mod events;
pub mod evidence;
pub mod gated;
pub mod guard;
pub mod lifecycles;
pub mod projects;
pub mod promotion;
pub mod repo;
pub mod retention;
pub mod stages;
pub mod target_ui;

use axum::{http::Uri, response::Response, routing::any, Router};

use crate::api::SharedState;

/// The URL prefixes this module owns outright.
pub const OWN_PREFIXES: [&str; 3] = ["/lifecycle", "/evidence", "/event"];

/// Prefixes of [`OWN_PREFIXES`] another module serves in the merged router:
/// `/event` belongs to the access wave's `platform` module (its fallback and
/// the subscriptions API, whose domain registry includes this module's
/// release-bundle domains).
pub const YIELDED_PREFIXES: [&str; 1] = ["/event"];

/// The Artifactory-side paths this module owns: answered here (not by the
/// content dispatch) until the concrete handlers land.
const ARTIFACTORY_PATHS: [&str; 2] = [
    "/artifactory/api/v2/release_bundle",
    "/artifactory/api/v2/promotion",
];

/// The lifecycle routes, mounted inside the authenticated chain of
/// [`super::router`].
pub fn routes(state: &SharedState) -> Router<SharedState> {
    fallbacks_without(&YIELDED_PREFIXES)
        .merge(bundles::routes(state))
        // `/access/api/v1/projects` is served by the access wave
        // (`compat::access::projects`); `projects` keeps the lookups the
        // stages and bundle repositories use.
        .merge(stages::routes())
        .merge(lifecycles::routes())
        .merge(retention::routes())
        .merge(promotion::routes())
        .merge(evidence::routes())
        .merge(target_ui::routes())
        // `/event/api/v1/subscriptions` is served by the access wave
        // (`compat::platform::events`).
        .merge(gated::routes())
}

/// The `501` placeholders of the owned URL spaces. Generic over the state so
/// tests can build it bare.
pub fn fallbacks<S: Clone + Send + Sync + 'static>() -> Router<S> {
    fallbacks_without(&[])
}

/// [`fallbacks`] without the prefixes in `skip`.
pub fn fallbacks_without<S: Clone + Send + Sync + 'static>(skip: &[&str]) -> Router<S> {
    let own = OWN_PREFIXES.iter().filter(|p| !skip.contains(p));
    let r = own.fold(Router::new(), |r, prefix| {
        // `P/` too: a catch-all does not match an empty rest.
        r.route(prefix, any(not_implemented))
            .route(&format!("{prefix}/"), any(not_implemented))
            .route(&format!("{prefix}/*rest"), any(not_implemented))
    });
    ARTIFACTORY_PATHS.iter().fold(r, |r, path| {
        // the bundle collection path and its `*rest` belong to
        // `bundles::routes()` (draft finalize is dispatched from there); the
        // promotion `*rest` to `promotion::routes()` (`$PR/<repo>/<path>`)
        if bundles::PREFIXES.contains(path) {
            r
        } else if promotion::PREFIXES.contains(path) {
            r.route(path, any(not_implemented))
        } else {
            r.route(path, any(not_implemented))
                .route(&format!("{path}/*rest"), any(not_implemented))
        }
    })
}

pub(crate) async fn not_implemented(uri: Uri) -> Response {
    super::not_implemented_response(uri.path())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    async fn status(app: Router, path: &str) -> StatusCode {
        app.oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn own_prefixes_answer_501_not_404() {
        for path in [
            "/lifecycle",
            "/lifecycle/api/v2/x",
            "/evidence/api/v1/evidence",
            "/event/api/v1/subscriptions",
        ] {
            assert_eq!(
                status(fallbacks(), path).await,
                StatusCode::NOT_IMPLEMENTED,
                "{path}"
            );
        }
    }

    #[tokio::test]
    async fn static_routes_win_over_the_content_wildcard() {
        // Mirrors the compat router: content owns `/artifactory/*rest`.
        let app: Router = fallbacks().merge(Router::new().route(
            "/artifactory/*rest",
            any(|| async { StatusCode::IM_A_TEAPOT }),
        ));
        assert_eq!(
            status(app.clone(), "/artifactory/api/v2/promotion").await,
            StatusCode::NOT_IMPLEMENTED
        );
        assert_eq!(
            status(app, "/artifactory/repo/a.txt").await,
            StatusCode::IM_A_TEAPOT
        );
    }

    /// Task 0.4: the wave's schema lives in one 8xx migration and every table
    /// carries the `compat_lc_` prefix, so it cannot collide with the MVP's.
    #[test]
    fn migration_800_creates_the_lifecycle_tables_and_seeds_global_stages() {
        let sql = include_str!("../../../migrations/800_compat_lifecycle.sql");
        for table in [
            "compat_lc_stages",
            "compat_lc_lifecycles",
            "compat_lc_bundles",
            "compat_lc_bundle_artifacts",
            "compat_lc_promotions",
            "compat_lc_promoted_files",
            "compat_lc_evidence",
            "compat_lc_event_subscriptions",
        ] {
            assert!(
                sql.contains(&format!("CREATE TABLE IF NOT EXISTS {table} (")),
                "{table}"
            );
        }
        let created = sql.matches("CREATE TABLE IF NOT EXISTS ").count();
        let prefixed = sql.matches("CREATE TABLE IF NOT EXISTS compat_lc_").count();
        assert_eq!(created, prefixed, "every new table is compat_lc_-prefixed");
        assert!(sql.contains("('DEV', 'promote'), ('PROD', 'release')"));
        assert!(sql.contains("WHERE deleted_at IS NULL"));
    }
}
