//! Paths this wave serves that other waves also serve (review C4).
//!
//! The replication API (`api/replication[s]/...`) and `api/storageinfo` are
//! implemented here for the af-repos and af-storage REQs. Other waves serve
//! the same URLs: wave-tools (replications, storageinfo) and wave-lifecycle
//! (replications). (The federation API was here too; it now has one owner,
//! `compat::federation`, review finding A3.) If two waves register the
//! same axum route, the merged binary panics at startup. So this wave
//! registers none of these routes. [`super::content`]'s `/artifactory/*rest`
//! dispatcher hands a request on these paths to [`router`] instead.
//!
//! With only this wave, every such request reaches [`router`]. After a
//! merge, a route another wave registers wins over the wildcard: matchit
//! prefers a static or parameter segment to a catch-all. That wave serves the
//! request, and this router answers only the paths nobody else registers.
//! Keeping one implementation per feature is still the merge's job; for this
//! wave that means dropping a prefix from [`PREFIXES`] and its module.

use axum::{extract::Request, middleware, response::Response, Router};
use tower::ServiceExt;

use crate::api::SharedState;

use super::auth::{compat_auth_middleware, CompatAuthState};

/// The `/artifactory/`-relative path prefixes [`router`] answers.
pub const PREFIXES: [&str; 3] = ["api/replications", "api/replication/", "api/storageinfo"];

/// Whether `rest` (the path after `/artifactory/`) belongs to [`router`].
/// `api/replications` and `api/storageinfo` match as whole segments only.
pub fn claims(rest: &str) -> bool {
    PREFIXES.iter().any(|p| {
        rest.strip_prefix(p)
            .is_some_and(|tail| p.ends_with('/') || tail.is_empty() || tail.starts_with('/'))
    })
}

/// The yielded routes, fully stated and behind compat auth, like the rest
/// of the compat REST API.
#[derive(Clone)]
pub struct Yielded(Router);

impl Yielded {
    pub fn new(state: &SharedState) -> Self {
        Self(
            routes()
                .layer(middleware::from_fn_with_state(
                    CompatAuthState::new(state),
                    compat_auth_middleware,
                ))
                .with_state(state.clone()),
        )
    }

    /// Serve `request`; it never fails.
    pub async fn serve(self, request: Request) -> Response {
        match self.0.oneshot(request).await {
            Ok(r) => r,
            Err(never) => match never {},
        }
    }
}

/// Every route behind [`PREFIXES`].
pub fn routes() -> Router<SharedState> {
    super::replication::routes().merge(super::storage_ext::summary::storageinfo_routes())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::StatusCode, routing::any, routing::get};

    #[test]
    fn claims_whole_segments() {
        for p in [
            "api/replications",
            "api/replications/k",
            "api/replications/multiple/k",
            "api/replication/k",
            "api/replication/execute/k",
            "api/replication/replicate/file/streaming/a/b",
            "api/storageinfo",
            "api/storageinfo/calculate",
        ] {
            assert!(claims(p), "{p}");
        }
        for p in [
            "api/federation",
            "api/federation/rtfs",
            "api/federation/migrate/k",
            "api/replicationsx",
            "api/storageinfox",
            "api/storage/k/p",
            "api/repositories/existence",
            "repo/api/replications",
        ] {
            assert!(!claims(p), "{p}");
        }
    }

    async fn who(app: Router, method: &str, path: &str) -> (StatusCode, String) {
        let req = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        // a stub handler's few bytes, bounded
        #[allow(clippy::disallowed_methods)]
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    /// A merge of this wave with one that registers some of the same paths
    /// explicitly: building the router does not panic, the other wave's
    /// routes win, and the wildcard still answers the rest.
    #[tokio::test]
    async fn another_waves_routes_win_over_the_wildcard() {
        let app: Router = Router::new()
            .route("/artifactory/{*rest}", any(|| async { "core" }))
            .route(
                "/artifactory/api/storage/{*path}",
                get(|| async { "storage" }),
            )
            .route(
                "/artifactory/api/repositories/existence",
                get(|| async { "existence" }),
            )
            // what wave-access / wave-tools / wave-lifecycle register
            .route(
                "/artifactory/api/federation/rtfs",
                get(|| async { "other" }),
            )
            .route(
                "/artifactory/api/federation/migrate/{key}",
                any(|| async { "other" }),
            )
            .route(
                "/artifactory/api/replications/{key}",
                any(|| async { "other" }),
            )
            .route(
                "/artifactory/api/replications/multiple/{key}",
                any(|| async { "other" }),
            )
            .route(
                "/artifactory/api/replication/{key}",
                get(|| async { "other" }),
            )
            .route("/artifactory/api/storageinfo", get(|| async { "other" }));
        for (m, p, want) in [
            ("GET", "/artifactory/api/federation/rtfs", "other"),
            ("POST", "/artifactory/api/federation/migrate/k", "other"),
            ("PUT", "/artifactory/api/replications/k", "other"),
            ("PUT", "/artifactory/api/replications/multiple/k", "other"),
            ("GET", "/artifactory/api/replication/k", "other"),
            ("GET", "/artifactory/api/storageinfo", "other"),
            (
                "GET",
                "/artifactory/api/federation/status/stateList",
                "core",
            ),
            ("GET", "/artifactory/api/replications", "core"),
            ("GET", "/artifactory/api/replications/channels/k", "core"),
            ("POST", "/artifactory/api/replication/execute/k", "core"),
            ("POST", "/artifactory/api/storageinfo/calculate", "core"),
            ("GET", "/artifactory/api/storage/r/p", "storage"),
            ("GET", "/artifactory/r/p", "core"),
        ] {
            let (s, body) = who(app.clone(), m, p).await;
            assert_eq!((s, body.as_str()), (StatusCode::OK, want), "{m} {p}");
        }
    }

    /// Forwarded from the wildcard the way the dispatcher does it, a route
    /// with its own `Path` parameter sees only that parameter.
    #[tokio::test]
    async fn forwarded_requests_carry_only_their_own_path_params() {
        use axum::extract::Path;
        let inner: Router = Router::new().route(
            "/artifactory/api/replications/{key}",
            get(|Path(k): Path<String>| async move { k }),
        );
        let outer: Router = Router::new().route(
            "/artifactory/{*rest}",
            any(move |req: Request| {
                let inner = inner.clone();
                async move {
                    let path = req.uri().path().to_string();
                    let req = super::super::content::rebuild(req, &path).unwrap();
                    Yielded(inner).serve(req).await
                }
            }),
        );
        let (s, body) = who(outer, "GET", "/artifactory/api/replications/k1?x=1").await;
        assert_eq!((s, body.as_str()), (StatusCode::OK, "k1"));
    }

    /// None of the yielded routes is registered explicitly by this wave: the
    /// rest of the compat router builds next to an explicit copy of them.
    #[test]
    fn this_wave_registers_none_of_them_explicitly() {
        let _: Router<SharedState> = super::super::storage::routes()
            .merge(super::super::federation::attribute::routes())
            .route("/artifactory/api/storageinfo", get(|| async { "" }))
            .route(
                "/artifactory/api/storageinfo/calculate",
                any(|| async { "" }),
            )
            .route("/artifactory/api/federation/rtfs", get(|| async { "" }))
            .route("/artifactory/api/replications/{key}", any(|| async { "" }));
        // and they are all reachable through `routes()`
        let _ = routes();
    }
}
