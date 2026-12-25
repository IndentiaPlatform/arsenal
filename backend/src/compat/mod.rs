//! Artifactory/Xray-compatible URL space (`/artifactory`, `/access`, `/xray`,
//! and the platform services `/event`, `/lifecycle`, `/onemodel`,
//! `/metadata`, `/evidence`).
//!
//! Everything the compatibility layer adds lives under this module tree; the
//! rest of the backend only mounts [`router`] (one `merge` in
//! `api::routes::create_router`). The module translates URLs, JSON shapes and
//! error envelopes onto the fork's existing services: it holds no
//! persistence or protocol logic of its own for things the fork already does.
//!
//! The prefixes are mounted explicitly so a request under them is
//! answered here and never falls through to the format routes, whose
//! repo-visibility middleware would read `artifactory` as an unknown
//! repository key and answer `404 Repository not found`.

use axum::{
    http::{StatusCode, Uri},
    middleware,
    response::Response,
    routing::any,
    Router,
};

use crate::api::SharedState;

pub mod access;
pub mod access_ext;
pub mod access_tokens;
pub mod aql;
pub mod auth;
pub mod bearer;
pub mod build_artifacts;
pub mod build_cleanup;
pub mod build_deploy;
pub mod build_runs;
pub mod builds;
pub mod builds_api;
pub mod builds_ui;
pub mod cache;
pub mod cleanup;
pub mod content;
pub mod digests;
pub mod error;
pub mod events;
pub mod federation;
pub mod formats;
pub mod formats_ext;
pub mod graphql;
pub mod harbor;
pub mod items;
pub mod later;
pub mod lifecycle;
pub mod maven;
pub mod maven_release;
pub mod nexus;
pub mod npm;
pub mod npm_api;
pub mod oci;
pub mod oci_storage;
pub mod oci_virtual;
pub mod platform;
pub mod pypi;
pub mod replication;
pub mod repos;
pub mod scan;
pub mod search;
pub mod security;
pub mod self_upstream;
pub(crate) mod spool;
pub mod storage;
pub mod storage_ext;
pub mod system;
pub mod system_repos;
pub mod tasks;
pub mod tokens;
pub mod ui;
pub mod workers;
pub mod xray;
pub mod yielded;

/// The URL prefixes owned by the compatibility layer itself. The platform
/// services' prefixes (`/event`, `/onemodel`, `/router`, `/ui`, ...) are
/// [`platform::PREFIXES`], `/lifecycle` and `/evidence` are
/// [`lifecycle::OWN_PREFIXES`]; `/metadata` (the deprecated metadata
/// GraphQL, [`graphql`]) is answered here.
pub const PREFIXES: [&str; 4] = ["/artifactory", "/access", "/xray", "/metadata"];

/// The compatibility router, merged into the main router before the format
/// routes. Every compat path runs behind [`auth::compat_auth_middleware`]
/// (and the fork's CSRF contract, since a session cookie can authenticate).
///
/// The federation, replication and storageinfo APIs are not registered here:
/// other waves serve them too, so [`content`] reaches them through
/// [`yielded`].
///
/// Repository content (`/artifactory/<repo>/<path>` and the package-client
/// APIs) is the exception: [`content`] forwards it to `native`, whose own
/// visibility middleware authenticates it.
pub fn router(state: &SharedState, native: content::Native) -> Router<SharedState> {
    let auth_state = auth::CompatAuthState::new(state);
    // The webhook delivery worker of the event subscriptions (tools wave).
    events::deliver::start(state);
    // The format client routes shadow the content dispatcher for their
    // segments; the requests wave core's `formats_ext` serves are handed back
    // to the dispatcher (`formats::api::CoreApi`).
    let format_clients = formats::client_routes(state, &native);
    let content_routes = content::routes(state, native);
    let core_api = formats::api::CoreApi(content_routes.clone().with_state(state.clone()));
    system::routes()
        .merge(repos::routes())
        .merge(storage::routes())
        .merge(events::routes())
        .merge(graphql::routes())
        .merge(aql::routes(auth_state.clone()))
        .merge(storage_ext::packages::routes(auth_state.clone()))
        .merge(search::routes(auth_state.clone()))
        .merge(builds_ui::routes(auth_state.clone()))
        .merge(maven::routes())
        .merge(security::routes())
        .merge(tokens::routes())
        .merge(access_tokens::routes())
        .merge(formats::rest_routes())
        .merge(lifecycle::routes(state))
        .merge(cleanup::routes())
        .merge(later::routes(state))
        .merge(xray::routes(state))
        .merge(workers::routes(state))
        .merge(tasks::routes())
        .merge(federation::attribute::routes())
        .merge(access::routes())
        .merge(platform::routes())
        .merge(federation::routes())
        .merge(ui::routes())
        // `/access/*rest` is the tools wave's Access extension (below);
        // `/xray/*rest` is `xray`'s router 404.
        .merge(placeholders(|prefix| {
            prefix != "/access" && prefix != "/xray"
        }))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            later::auditor::middleware,
        ))
        .layer(middleware::from_fn_with_state(
            auth_state,
            auth::compat_auth_middleware,
        ))
        // `/access/*rest`: the Access extension routes (AWS token, log
        // shipping) behind compat auth of their own, yielded to every
        // `/access` route `compat::access` registers.
        .merge(access_ext::yielded::routes(state))
        .merge(harbor::routes(state))
        .merge(format_clients.layer(axum::Extension(core_api)))
        .merge(federation::attribute::probe_routes())
        .merge(later::edge_routes())
        .merge(workers::edge_routes())
        .merge(content_routes)
        .layer(middleware::from_fn(
            crate::api::middleware::auth::csrf_middleware,
        ))
        // REQ-PLATFORM-002: `X-JFrog-Version` on every `/artifactory` answer.
        .layer(middleware::from_fn(platform::system::version_header))
        // REQ-ACCESS-031: reference tokens and `X-JFrog-Art-Api` become the
        // native credential before any layer reads it.
        .layer(middleware::from_fn(access::reference::rewrite_headers))
}

/// Every compat prefix, answered by [`not_implemented`] until a sub-module
/// takes over a path. Generic over the state so tests can build it bare.
/// `/artifactory/*rest` belongs to [`content`], which answers unknown
/// `/artifactory/api/...` paths itself.
#[cfg(test)]
fn placeholder_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    placeholders(|_| true)
}

/// [`placeholder_routes`], with the `<prefix>/*rest` wildcard only for the
/// prefixes `wildcard` admits (another router owns the others' wildcard).
fn placeholders<S: Clone + Send + Sync + 'static>(wildcard: impl Fn(&str) -> bool) -> Router<S> {
    PREFIXES.iter().fold(Router::new(), |r, prefix| {
        let r = r
            .route(prefix, any(not_implemented))
            .route(&format!("{prefix}/"), any(not_implemented));
        if *prefix == "/artifactory" || !wildcard(prefix) {
            r
        } else {
            r.route(&format!("{prefix}/{{*rest}}"), any(not_implemented))
        }
    })
}

/// Answer for a compat path no sub-module serves yet: `501`, in the
/// Artifactory error envelope, so a client can tell "this endpoint is not
/// implemented" apart from "this repository does not exist".
async fn not_implemented(uri: Uri) -> Response {
    not_implemented_response(uri.path())
}

pub(crate) fn not_implemented_response(path: &str) -> Response {
    error::error_for_path(
        path,
        StatusCode::NOT_IMPLEMENTED,
        format!("Not implemented: {path}"),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    async fn call(method: &str, path: &str) -> (StatusCode, serde_json::Value) {
        // The placeholder handlers never touch the state, so a router with
        // the state type erased is enough to exercise the routing table.
        // The platform and lifecycle prefixes have their owners' fallbacks.
        let app: Router = placeholder_routes()
            .merge(platform::fallback_routes(&platform::PREFIXES))
            .merge(lifecycle::fallbacks_without(&lifecycle::YIELDED_PREFIXES));
        let resp = app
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
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn every_prefix_is_answered_by_the_compat_layer() {
        for path in [
            "/artifactory",
            "/artifactory/",
            "/access/api/v1/projects/p",
            "/event/api/v1/subscriptions",
            "/lifecycle/api/v2/release_bundle",
            "/onemodel/api/v1/graphql",
            "/metadata/api/v1/other",
            "/evidence/api/v1/subject/x",
        ] {
            let (status, body) = call("PUT", path).await;
            assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{path}");
            let entry = &body["errors"][0];
            let message = entry.get("message").or_else(|| entry.get("detail"));
            assert!(
                entry["status"] == 501 || entry["code"] == "NOT_IMPLEMENTED",
                "{path}: {body}"
            );
            if path.starts_with("/artifactory") {
                assert_eq!(message.unwrap(), &format!("Not implemented: {path}"));
            }
        }
    }

    #[tokio::test]
    async fn access_answers_in_its_own_envelope() {
        let (status, body) = call("POST", "/access/api/v1/tokens").await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(body["errors"][0]["code"], "NOT_IMPLEMENTED");
        assert!(body["errors"][0]["detail"].is_null());
    }

    #[tokio::test]
    async fn platform_prefixes_answer_in_their_service_envelope() {
        // `/lifecycle` keeps the lifecycle wave's Artifactory envelope.
        for path in [
            "/event",
            "/event/api/v1/subscriptions",
            "/metadata/api/v1/other",
            "/lifecycle/",
            "/lifecycle/api/v2/promotion/records/b",
        ] {
            let (status, body) = call("POST", path).await;
            assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{path}");
            assert_eq!(body["errors"][0]["status"], 501, "{path}: {body}");
            assert_eq!(
                body["errors"][0]["message"],
                format!("Not implemented: {path}")
            );
        }
        for path in ["/onemodel/api/v1/graphql", "/evidence/api/v1/subject/x"] {
            let (status, body) = call("POST", path).await;
            assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{path}");
            assert_eq!(
                body["errors"][0]["code"], "NOT_IMPLEMENTED",
                "{path}: {body}"
            );
        }
    }

    #[tokio::test]
    async fn router_builds_with_shared_state_type() {
        // Route conflicts panic at construction time.
        let _ = router(&test_state(), test_native());
    }

    #[tokio::test]
    async fn anonymous_requests_pass_the_auth_layer_only_where_allowed() {
        let app: Router = router(&test_state(), test_native()).with_state(test_state());
        for (path, want) in [
            ("/artifactory/api/system/ping", StatusCode::OK),
            // Content is forwarded to the native routes (none here, and the
            // pool never connects), which answer in the Artifactory envelope.
            ("/artifactory/repo/a.txt", StatusCode::NOT_FOUND),
            ("/artifactory/api/not-yet", StatusCode::UNAUTHORIZED),
            ("/artifactory/api/repositories", StatusCode::UNAUTHORIZED),
            ("/access/api/v1/tokens", StatusCode::UNAUTHORIZED),
            // The wave prefixes are answered here, not by the format routes.
            ("/router/api/v1/unknown", StatusCode::UNAUTHORIZED),
            ("/ui/api/v1/unknown", StatusCode::UNAUTHORIZED),
            // An undeployed service answers the router 404 before any
            // authentication (R.1, REQ-OTHER-PRODUCTS-002).
            ("/pfed/api/v1/unknown", StatusCode::NOT_FOUND),
            ("/mc/api/v1/system/info", StatusCode::NOT_FOUND),
        ] {
            let resp = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), want, "{path}");
        }
    }

    #[tokio::test]
    async fn bearer_only_prefixes_refuse_basic_before_resolving_it() {
        // The pool never connects: a 401 proves the refusal happens before
        // the credential is looked up.
        let app: Router = router(&test_state(), test_native()).with_state(test_state());
        for path in [
            "/event/api/v1/subscriptions",
            "/onemodel/api/v1/graphql",
            "/access/api/v1/logshipping/config",
        ] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(path)
                        .header("Authorization", "Basic YWRtaW46cGFzc3dvcmQ=")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{path}");
        }
    }

    /// Native routes for router tests: none, and no upload budget.
    pub(crate) fn test_native() -> content::Native {
        content::Native {
            format_routes: Router::new(),
            upload_admission: crate::api::middleware::upload_guard::UploadAdmission::new(0),
            token_rate_limit: None,
        }
    }

    /// Shared state over a never-dialed pool: building the router must not
    /// touch the database.
    pub(crate) fn test_state() -> SharedState {
        let pool = arsenal_store::StorePool::connect_lazy("http://127.0.0.1:1")
            .expect("connect_lazy should not fail");
        test_state_with_pool(pool)
    }

    /// [`test_state`] over a real pool, for DB-backed handler tests.
    pub(crate) fn test_state_with_pool(pool: arsenal_store::StorePool) -> SharedState {
        use std::sync::Arc;
        let storage: Arc<dyn crate::storage::StorageBackend> = Arc::new(
            crate::storage::filesystem::FilesystemStorage::new("/tmp/test-compat"),
        );
        let registry = Arc::new(crate::storage::StorageRegistry::new(
            std::collections::HashMap::new(),
            "filesystem".to_string(),
        ));
        Arc::new(crate::api::AppState::new(
            crate::config::Config::test_config(),
            pool,
            storage,
            registry,
        ))
    }
}
