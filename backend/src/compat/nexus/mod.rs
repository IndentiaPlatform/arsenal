//! Sonatype Nexus Repository 3 compatible URL space (`/service/rest`,
//! `/repository`).
//!
//! A sibling of the Artifactory layer: own router, own envelopes, no
//! persistence of its own for anything the fork already stores. The rest of
//! the backend only mounts [`router`] (one `merge` in
//! `api::routes::create_router`, ahead of the Artifactory layer and the
//! format routes).
//!
//! Both prefixes are mounted explicitly so a request under them is answered
//! here and never falls through to the format routes, whose repo-visibility
//! middleware would read `service` / `repository` as an unknown repository
//! key and answer `404 Repository not found` in the native envelope.

use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Router,
};

pub mod auth;
pub mod authz;
pub mod base_url;
pub mod beta;
pub mod content;
pub mod cors;
pub mod docker;
pub mod error;
pub mod format;
pub mod head;
pub mod ids;
pub mod json;
pub mod legacy;
pub mod projection;
pub mod repos;
pub mod sealed;
pub mod security;
pub mod ssrf;
pub mod system;

use crate::api::middleware::upload_guard::UploadAdmission;
use crate::api::SharedState;

/// The REST API prefix (`/service/rest/{v1,beta,internal}/...`).
pub const REST_PREFIX: &str = "/service/rest";
/// The repository content prefix (`/repository/<name>/<path>`).
pub const CONTENT_PREFIX: &str = "/repository";
/// The `Server` header production sends on every REST and content response
/// (`Nexus/<x.y.z>-<build> (<EDITION>)`); load balancers and clients sniff it.
pub const SERVER_HEADER: &str = "Nexus/3.97.2-02 (COMMUNITY)";

/// What the Nexus layer needs from the native router: the format routes the
/// content dispatcher forwards `/repository/<name>/...` to, and the upload
/// budget those routes are admitted under.
#[derive(Clone)]
pub struct Native {
    pub format_routes: Router<SharedState>,
    pub upload_admission: std::sync::Arc<UploadAdmission>,
    /// The `/v2/token` login limiter shared with the native and Artifactory
    /// token endpoints.
    pub token_rate_limit: Option<crate::api::middleware::rate_limit::LoginRateLimitState>,
}

/// The two literal error-page paths Nexus serves anonymously for every
/// method (REQ-NEXUS-SYSTEM-054).
pub const ERROR_PAGE_PATH: &str = "/error.html";
pub const THROW_PAGE_PATH: &str = "/throw.html";
/// The UI login/logout endpoint (REQ-NEXUS-SECURITY-041/042).
pub const RAPTURE_SESSION_PATH: &str = security::session::SESSION_PATH;

/// True when `path` belongs to the Nexus URL space (a whole segment match,
/// so `/repository-deletions` or `/service/restx` stay native, plus the two
/// error-page paths and the UI session endpoint).
pub fn owns_path(path: &str) -> bool {
    if path == ERROR_PAGE_PATH || path == THROW_PAGE_PATH || path == RAPTURE_SESSION_PATH {
        return true;
    }
    if legacy::owns_path(path) || system::metrics::owns_path(path) {
        return true;
    }
    [REST_PREFIX, CONTENT_PREFIX].iter().any(|prefix| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// The Nexus router, merged into the main router before the Artifactory
/// layer and the format routes. Area sub-routers are merged in here as they
/// land; every other path under the two prefixes gets the answer Nexus gives
/// for a path it does not know. Every route runs behind
/// [`auth::nexus_auth_middleware`], so an unknown path without credentials is
/// a `401` challenge first, as on Nexus, and then behind
/// [`authz::nexus_authz_middleware`], which gates the endpoints of
/// [`authz::ENDPOINTS`] (a caller lacking the privilege gets `403` even
/// before the endpoint exists, as on Nexus).
pub fn router(state: &SharedState, native: Native) -> Router<SharedState> {
    let native = crate::compat::content::native_router(
        state,
        crate::compat::content::Native {
            format_routes: native.format_routes,
            upload_admission: native.upload_admission,
            token_rate_limit: native.token_rate_limit,
        },
    );
    let auth_state = auth::NexusAuthState::new(
        state,
        security::settings::StoredAnonymous::new(state.db.clone()),
    );
    let sessions = security::session::routes(auth_state.auth_service.clone());
    security::realm_tokens::install(auth_state.auth_service.clone());
    ssrf::spawn_refresher(state.db.clone());
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        let db = state.db.clone();
        handle.spawn(async move { sealed::reseal_legacy(&db).await });
        // Re-project the Nexus grants at boot: a release that changes how
        // they are computed (the built-in anonymous user's role) applies
        // without waiting for the next role or user change.
        let projected = state.clone();
        handle.spawn(async move { security::reproject(&projected).await });
    }
    system::tasks::install(state);
    system::webhooks::install(state.db.clone());
    security::truststore::spawn_refresher(state.db.clone());
    // Layers run outermost-last: authentication resolves the principal,
    // then the privilege engine gates the endpoint.
    let routes = system::routes()
        .merge(security::routes())
        .merge(repos::routes())
        .merge(ssrf::routes())
        .merge(rest_skeleton_routes())
        .merge(content::api_routes(native.clone()))
        .merge(content::routes(native))
        .layer(axum::middleware::from_fn(system::webhooks::audit_layer))
        .layer(axum::middleware::from_fn_with_state(
            authz::Authz::native(state.db.clone()),
            authz::nexus_authz_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            auth_state,
            auth::nexus_auth_middleware,
        ));
    // The beta aliases re-enter the authenticated router with the v1 path
    // (or a fault marker), so they sit outside the layers: authentication
    // and the privilege gate run once, on what the v1 route sees.
    let v1 = routes.clone().with_state(state.clone());
    let routes = routes
        .merge(beta::routes(v1.clone()))
        // The NXRM2 URLs re-enter it at `/repository/...` (or answer the
        // HTML 404 while the capability is off, before authentication).
        .merge(legacy::routes(state.db.clone(), v1))
        // The error pages answer before (without) authentication; the UI
        // session endpoint reads its form or cookie itself.
        .merge(error_page_routes())
        // The legacy metrics URLs redirect without authentication.
        .merge(system::metrics::legacy_routes())
        .merge(sessions);
    with_server_header(routes)
}

/// `/error.html` (404 page) and `/throw.html` (500), anonymous, any method.
/// `/throw.html` renders the page for GET, POST and HEAD only; the other
/// methods get a bare 500, as on Nexus.
fn error_page_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(ERROR_PAGE_PATH, any(error_page))
        .route(THROW_PAGE_PATH, any(throw_page))
}

async fn error_page() -> Response {
    error::NexusError::html(StatusCode::NOT_FOUND).into_response()
}

async fn throw_page(method: axum::http::Method) -> Response {
    use axum::http::Method;
    if [Method::GET, Method::POST, Method::HEAD].contains(&method) {
        error::NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response()
    } else {
        error::NexusError::empty(StatusCode::INTERNAL_SERVER_ERROR).into_response()
    }
}

/// Stamps [`SERVER_HEADER`] on every response of the Nexus routes (the layer
/// only wraps this router's routes, so the native and Artifactory URL spaces
/// keep their own `Server`).
fn with_server_header<S: Clone + Send + Sync + 'static>(routes: Router<S>) -> Router<S> {
    routes.layer(axum::middleware::map_response(set_server_header))
}

async fn set_server_header(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert(header::SERVER, HeaderValue::from_static(SERVER_HEADER));
    resp
}

/// The catch-alls of both prefixes. Generic over the state so tests can
/// build it bare. More specific routes merged next to them win (axum matches
/// static segments before wildcards).
#[cfg(test)]
fn skeleton_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    rest_skeleton_routes()
        .route(CONTENT_PREFIX, any(content_not_found))
        .route(&format!("{CONTENT_PREFIX}/*rest"), any(content_not_found))
}

fn rest_skeleton_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(REST_PREFIX, any(rest_not_found))
        .route(&format!("{REST_PREFIX}/*rest"), any(rest_not_found))
}

/// An unknown `/service/rest/...` path: the Siesta generic 404, or the
/// fault a beta route resolved to (marked by the beta forwarder after it
/// passed authentication).
async fn rest_not_found(fault: Option<axum::Extension<beta::BetaFault>>) -> Response {
    match fault {
        Some(axum::Extension(fault)) => fault.into_response(),
        None => siesta_fault(StatusCode::NOT_FOUND),
    }
}

/// `/repository/...` in the bare test router: the answer for a
/// repository Nexus does not have.
#[cfg(test)]
async fn content_not_found() -> Response {
    content::dispatch::not_found().await
}

/// Siesta's generic fault body:
/// `{"status-code":N,"status-message":"<REASON>","siesta-faultid":"<uuid>"}`.
pub(crate) fn siesta_fault(status: StatusCode) -> Response {
    error::NexusError::siesta(status).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    async fn call(method: &str, path: &str) -> (StatusCode, Option<String>, Vec<u8>) {
        let (status, headers, body) = call_full(method, path).await;
        let ctype = headers
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string());
        (status, ctype, body)
    }

    async fn call_full(method: &str, path: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let app: Router = with_server_header(skeleton_routes().merge(error_page_routes()));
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
        let headers = resp.headers().clone();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, headers, body.to_vec())
    }

    #[test]
    fn server_header_has_the_nexus_shape() {
        // `Nexus/<x.y.z>-<build> (<EDITION>)`, as REQ-NEXUS-SYSTEM-001 checks it.
        let (product, rest) = SERVER_HEADER.split_once('/').unwrap();
        assert_eq!(product, "Nexus");
        let (version, edition) = rest.split_once(' ').unwrap();
        let (semver, build) = version.split_once('-').unwrap();
        assert_eq!(semver.split('.').count(), 3);
        assert!(semver
            .split('.')
            .chain([build])
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
        let edition = edition
            .strip_prefix('(')
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        assert!(edition.bytes().all(|b| b.is_ascii_uppercase()));
        assert!(HeaderValue::from_str(SERVER_HEADER).is_ok());
    }

    #[tokio::test]
    async fn every_nexus_response_carries_the_server_header() {
        for (method, path) in [
            ("GET", "/service/rest/v1/status"),
            ("POST", "/service/rest/v1/nope"),
            ("GET", "/repository/raw/a.txt"),
            ("PUT", "/repository"),
        ] {
            let (_, headers, _) = call_full(method, path).await;
            assert_eq!(
                headers.get(header::SERVER).and_then(|v| v.to_str().ok()),
                Some(SERVER_HEADER),
                "{method} {path}"
            );
        }
    }

    #[test]
    fn owns_path_matches_whole_segments_only() {
        for p in [
            "/service/rest",
            "/service/rest/",
            "/service/rest/v1/status",
            "/repository",
            "/repository/raw/a/b.txt",
            "/error.html",
            "/throw.html",
            "/service/rapture/session",
            "/content/repositories/r/a.txt",
            "/service/local/repositories/r/a.txt",
        ] {
            assert!(owns_path(p), "{p}");
        }
        for p in [
            "/service",
            "/service/restx",
            "/repository-deletions",
            "/repositoryx/a",
            "/api/v1/repositories",
            "/v2/",
            "/error.htmlx",
            "/x/error.html",
            "/service/rapture",
            "/service/rapture/sessionx",
        ] {
            assert!(!owns_path(p), "{p}");
        }
    }

    #[tokio::test]
    async fn error_pages_answer_every_method() {
        for m in ["GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS", "PATCH"] {
            let (status, headers, body) = call_full(m, ERROR_PAGE_PATH).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{m}");
            assert!(headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/html"));
            assert!(headers[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .contains("no-store"));
            assert_eq!(headers[header::SERVER], SERVER_HEADER);
            let body = String::from_utf8(body).unwrap();
            if m != "HEAD" {
                assert!(body.contains("<title>404 - "), "{m}");
            }

            let (status, headers, body) = call_full(m, THROW_PAGE_PATH).await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{m}");
            let paged = matches!(m, "GET" | "POST" | "HEAD");
            assert_eq!(headers.contains_key(header::CACHE_CONTROL), paged, "{m}");
            if matches!(m, "GET" | "POST") {
                assert!(String::from_utf8(body).unwrap().contains("<title>500 - "));
            }
        }
    }

    #[tokio::test]
    async fn siesta_fault_has_exactly_the_three_keys() {
        for (status, reason) in [
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            (StatusCode::BAD_REQUEST, "BAD_REQUEST"),
            (StatusCode::UNPROCESSABLE_ENTITY, "UNPROCESSABLE_ENTITY"),
        ] {
            let resp = siesta_fault(status);
            assert_eq!(resp.status(), status);
            #[allow(clippy::disallowed_methods)]
            // STREAMING-EXEMPT: test reads a small, bounded error body
            let body = to_bytes(resp.into_body(), 4096).await.unwrap();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let obj = v.as_object().unwrap();
            let mut keys: Vec<_> = obj.keys().cloned().collect();
            keys.sort();
            assert_eq!(keys, ["siesta-faultid", "status-code", "status-message"]);
            assert_eq!(v["status-code"], status.as_u16());
            assert_eq!(v["status-message"], reason);
            assert!(uuid::Uuid::parse_str(v["siesta-faultid"].as_str().unwrap()).is_ok());
        }
    }

    #[tokio::test]
    async fn unknown_rest_paths_get_the_siesta_404() {
        for (method, path) in [
            ("GET", "/service/rest"),
            ("GET", "/service/rest/v1/nope"),
            ("POST", "/service/rest/v1/repositories/raw/hosted"),
            ("DELETE", "/service/rest/internal/x/y"),
        ] {
            let (status, ctype, body) = call(method, path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert_eq!(ctype.as_deref(), Some("application/json"), "{path}");
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(v["status-message"], "NOT_FOUND", "{path}");
            assert!(!String::from_utf8_lossy(&body).contains("Repository not found"));
        }
    }

    #[tokio::test]
    async fn content_paths_answer_repository_not_found_in_text() {
        for path in ["/repository", "/repository/raw/a.txt"] {
            let (status, ctype, body) = call("GET", path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert_eq!(ctype.as_deref(), Some("text/plain"), "{path}");
            assert_eq!(body, b"Repository not found", "{path}");
        }
    }

    #[tokio::test]
    async fn router_builds_with_shared_state_type() {
        // Route conflicts panic at construction time.
        let native = Native {
            format_routes: Router::new(),
            upload_admission: UploadAdmission::new(0),
            token_rate_limit: None,
        };
        let _ = router(&crate::compat::tests::test_state(), native);
    }
}
