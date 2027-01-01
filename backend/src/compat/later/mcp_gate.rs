//! The platform MCP server while it is disabled (REQ-AI-001, REQ-AI-002).
//!
//! The original serves `/mcp` from its Wingman service. Until a platform
//! administrator provisions the MCP integration (the `mcp.integration`
//! setting here, unset by default):
//! - `/mcp`, every path below it and the OAuth discovery documents
//!   (`/.well-known/oauth-protected-resource[/mcp]`,
//!   `/.well-known/oauth-authorization-server`) answer the not-enabled `403`
//!   for any method and any credentials, without a `WWW-Authenticate`
//!   challenge and without a JSON-RPC envelope;
//! - the admin integration routes under `/mcp/admin/platform-integrations`
//!   are still served and answer `{"detail"}` errors (`405` for a method the
//!   route does not take, `401` on `current`, `404` on an anonymous
//!   `provision`).
//!
//! The enabled server (PLAN-rest 5.2) is [`super::mcp_server`]: an admin
//! bearer token on `provision` / `current` and every bearer or enabled-state
//! request go there; [`answer`] keeps the token-less answers.
//!
//! The fork's native MCP features live under `/api/v1/mcp/...` and
//! `/api/v1/admin/mcp/...`; nothing here shadows them.

use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode};
use axum::response::Response;
use axum::routing::any;
use axum::Router;

use super::edge::{detail, mcp_not_enabled, router_404};
use super::{mcp_server, settings};
use crate::api::SharedState;

/// Admin integration collection (`$MCPA` in the spec).
pub const ADMIN: &str = "/mcp/admin/platform-integrations";

const METHOD_NOT_ALLOWED: &str = "Method Not Allowed";
const UNAUTHORIZED: &str = "Unauthorized: No valid authentication credentials found";
const NOT_FOUND: &str = "Not found";

/// Which admin integration route a path names, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminRoute {
    Collection,
    Provision,
    Current,
}

impl AdminRoute {
    /// Exact match only: other paths below `/mcp/admin` are not admin routes.
    pub fn parse(path: &str) -> Option<Self> {
        match path.strip_prefix(ADMIN)? {
            "" => Some(Self::Collection),
            "/provision" => Some(Self::Provision),
            "/current" => Some(Self::Current),
            _ => None,
        }
    }
}

/// Answer of an admin integration route. Authenticated `POST provision` and
/// `PATCH current` would enable or change the integration organisation-wide;
/// no platform credential is accepted by these routes here (the original
/// refuses Basic auth and an admin access token alike on `current`), so they
/// answer the `401` too.
pub fn admin_answer(route: AdminRoute, method: &Method, has_credentials: bool) -> Response {
    let not_allowed = || detail(StatusCode::METHOD_NOT_ALLOWED, METHOD_NOT_ALLOWED);
    let unauthorized = || detail(StatusCode::UNAUTHORIZED, UNAUTHORIZED);
    match route {
        AdminRoute::Collection => not_allowed(),
        AdminRoute::Provision if *method == Method::POST => {
            if has_credentials {
                unauthorized()
            } else {
                detail(StatusCode::NOT_FOUND, NOT_FOUND)
            }
        }
        AdminRoute::Provision => not_allowed(),
        AdminRoute::Current if *method == Method::GET || *method == Method::PATCH => unauthorized(),
        AdminRoute::Current => not_allowed(),
    }
}

/// Answer of any `/mcp` path or discovery document for the integration state.
pub fn answer(enabled: bool, method: &Method, path: &str, has_credentials: bool) -> Response {
    if let Some(route) = AdminRoute::parse(path) {
        return admin_answer(route, method, has_credentials);
    }
    if enabled {
        router_404()
    } else {
        mcp_not_enabled()
    }
}

async fn gate(State(state): State<SharedState>, req: Request) -> Response {
    let integration = settings::mcp_integration(&state.db).await;
    let path = req.uri().path();
    let admin_route = AdminRoute::parse(path);
    let token = super::jfbus::bearer(req.headers()).map(str::to_owned);
    // A bearer token reaches the enabled server, and the admin routes that
    // act on the integration (provision enables it, so they are served in
    // both states); everything else keeps the pure disabled-state answers.
    let served = match admin_route {
        Some(route) => token.is_some() && mcp_server::admin_takes_token(route, req.method()),
        None => integration.is_some(),
    };
    if !served {
        let has_credentials = req.headers().contains_key(header::AUTHORIZATION);
        return answer(integration.is_some(), req.method(), path, has_credentials);
    }
    let user = match token.as_deref() {
        Some(t) => super::jfbus::verify(&state, t).await,
        None => None,
    };
    match (admin_route, integration) {
        (Some(route), current) => mcp_server::admin(&state, route, user, current, req).await,
        (None, Some(rec)) => mcp_server::serve(&state, &rec, user, req).await,
        (None, None) => mcp_not_enabled(),
    }
}

/// Routes merged into [`super::edge_routes`].
pub fn routes() -> Router<SharedState> {
    routes_to(gate)
}

/// The gate's paths. The fork's MCP registry format owns
/// `/mcp/:repo_key/{v0,v0.1}/...` (`api/handlers/mcp.rs`), so no
/// `/mcp/*rest` wildcard: one-segment paths share its `:repo_key` parameter,
/// and the admin tree is spelled out to depth so registry paths keep
/// reaching the native router.
pub const PATHS: &[&str] = &[
    "/mcp",
    "/mcp/",
    "/mcp/{repo_key}",
    "/mcp/admin/{sub}",
    "/mcp/admin/platform-integrations/{sub}",
    "/.well-known/oauth-protected-resource",
    "/.well-known/oauth-protected-resource/mcp",
    "/.well-known/oauth-authorization-server",
];

/// Whether `path` is one of [`PATHS`]. The gate's answers are the
/// original's, so two instance layers in `main.rs` leave these paths alone
/// (hooks): the CORS layer (it would answer every `OPTIONS` itself) and the
/// native MCP surface guard (it would re-render the `403`/`detail` errors as
/// problem+json). Registry-format paths (`/mcp/<repo>/<version>/...`) are
/// not matched.
pub fn owns_path(path: &str) -> bool {
    if path.starts_with("/.well-known/") {
        return PATHS.contains(&path);
    }
    let rest = match path.strip_prefix("/mcp") {
        Some("") => return true,
        Some(r) => match r.strip_prefix('/') {
            Some(r) => r,
            None => return false,
        },
        None => return false,
    };
    matches!(
        rest.split('/').collect::<Vec<_>>().as_slice(),
        [_] | ["admin", _] | ["admin", "platform-integrations", _]
    )
}

fn routes_to<H, T>(handler: H) -> Router<SharedState>
where
    H: axum::handler::Handler<T, SharedState>,
    T: 'static,
{
    PATHS
        .iter()
        .fold(Router::new(), |r, path| r.route(path, any(handler.clone())))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::edge::tests::parts;
    use crate::compat::later::edge::MCP_NOT_ENABLED;
    use axum::body::Body;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    async fn assert_not_enabled(resp: Response, what: &str) {
        assert!(
            !resp.headers().contains_key(header::WWW_AUTHENTICATE),
            "{what}"
        );
        let (status, ct, body) = parts(resp).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{what}");
        assert_eq!(ct.as_deref(), Some("text/plain; charset=utf-8"), "{what}");
        assert_eq!(body, MCP_NOT_ENABLED, "{what}");
    }

    async fn assert_detail(resp: Response, status: StatusCode, msg: &str, what: &str) {
        let (got, ct, body) = parts(resp).await;
        assert_eq!(got, status, "{what}");
        assert_eq!(ct.as_deref(), Some("application/json"), "{what}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v, json!({ "detail": msg }), "{what}");
    }

    #[tokio::test]
    async fn disabled_mcp_paths_answer_not_enabled_for_any_method_and_caller() {
        let paths = [
            "/mcp",
            "/mcp/",
            "/mcp/sse",
            "/mcp/health",
            "/mcp/admin",
            "/mcp/admin/ep-unknown",
            "/mcp/admin/platform-integrations/ep-unknown",
            "/mcp/ep-unknown-path",
            "/.well-known/oauth-protected-resource",
            "/.well-known/oauth-protected-resource/mcp",
            "/.well-known/oauth-authorization-server",
        ];
        for path in paths {
            for method in [Method::GET, Method::POST, Method::OPTIONS] {
                for creds in [false, true] {
                    let what = format!("{method} {path} creds={creds}");
                    assert_not_enabled(answer(false, &method, path, creds), &what).await;
                }
            }
        }
    }

    #[test]
    fn owns_exactly_the_gate_paths() {
        for p in [
            "/mcp",
            "/mcp/",
            "/mcp/sse",
            "/mcp/admin",
            "/mcp/admin/ep-unknown",
            "/mcp/admin/platform-integrations",
            "/mcp/admin/platform-integrations/current",
            "/.well-known/oauth-protected-resource",
            "/.well-known/oauth-protected-resource/mcp",
            "/.well-known/oauth-authorization-server",
        ] {
            assert!(owns_path(p), "{p}");
        }
        for p in [
            "/mcpx",
            "/mcp/repo/v0.1",
            "/mcp/repo/v0.1/servers",
            "/mcp/admin/v0.1/ping",
            "/mcp/admin/platform-integrations/current/x",
            "/.well-known/terraform.json",
            "/api/v1/mcp/pending-summary",
        ] {
            assert!(!owns_path(p), "{p}");
        }
    }

    #[test]
    fn admin_routes_parse_exactly() {
        assert_eq!(AdminRoute::parse(ADMIN), Some(AdminRoute::Collection));
        assert_eq!(
            AdminRoute::parse("/mcp/admin/platform-integrations/provision"),
            Some(AdminRoute::Provision)
        );
        assert_eq!(
            AdminRoute::parse("/mcp/admin/platform-integrations/current"),
            Some(AdminRoute::Current)
        );
        for p in [
            "/mcp/admin",
            "/mcp/admin/platform-integrations/",
            "/mcp/admin/platform-integrations/current/x",
            "/mcp/admin/platform-integrationsx",
        ] {
            assert_eq!(AdminRoute::parse(p), None, "{p}");
        }
    }

    #[tokio::test]
    async fn admin_routes_answer_detail_errors() {
        let cases: &[(&str, Method, bool, StatusCode, &str)] = &[
            (
                ADMIN,
                Method::GET,
                true,
                StatusCode::METHOD_NOT_ALLOWED,
                METHOD_NOT_ALLOWED,
            ),
            (
                ADMIN,
                Method::GET,
                false,
                StatusCode::METHOD_NOT_ALLOWED,
                METHOD_NOT_ALLOWED,
            ),
            (
                "/provision",
                Method::GET,
                true,
                StatusCode::METHOD_NOT_ALLOWED,
                METHOD_NOT_ALLOWED,
            ),
            (
                "/provision",
                Method::GET,
                false,
                StatusCode::METHOD_NOT_ALLOWED,
                METHOD_NOT_ALLOWED,
            ),
            (
                "/provision",
                Method::DELETE,
                false,
                StatusCode::METHOD_NOT_ALLOWED,
                METHOD_NOT_ALLOWED,
            ),
            (
                "/provision",
                Method::POST,
                false,
                StatusCode::NOT_FOUND,
                NOT_FOUND,
            ),
            (
                "/provision",
                Method::POST,
                true,
                StatusCode::UNAUTHORIZED,
                UNAUTHORIZED,
            ),
            (
                "/current",
                Method::PUT,
                false,
                StatusCode::METHOD_NOT_ALLOWED,
                METHOD_NOT_ALLOWED,
            ),
            (
                "/current",
                Method::DELETE,
                false,
                StatusCode::METHOD_NOT_ALLOWED,
                METHOD_NOT_ALLOWED,
            ),
            (
                "/current",
                Method::GET,
                false,
                StatusCode::UNAUTHORIZED,
                UNAUTHORIZED,
            ),
            (
                "/current",
                Method::GET,
                true,
                StatusCode::UNAUTHORIZED,
                UNAUTHORIZED,
            ),
            (
                "/current",
                Method::PATCH,
                false,
                StatusCode::UNAUTHORIZED,
                UNAUTHORIZED,
            ),
        ];
        for (sub, method, creds, status, msg) in cases {
            let path = if *sub == ADMIN {
                ADMIN.to_owned()
            } else {
                format!("{ADMIN}{sub}")
            };
            for enabled in [false, true] {
                let what = format!("{method} {path} creds={creds} enabled={enabled}");
                assert_detail(answer(enabled, method, &path, *creds), *status, msg, &what).await;
            }
        }
    }

    #[tokio::test]
    async fn token_less_answer_has_no_enabled_server() {
        let (status, _, body) = parts(answer(true, &Method::GET, "/mcp", false)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, "404 page not found");
    }

    #[tokio::test]
    async fn routed_request_fails_closed_to_the_disabled_state() {
        // The test pool is unreachable: the integration reads as unset.
        let app: Router = routes().with_state(crate::compat::tests::test_state());
        let req = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::AUTHORIZATION, "Bearer x.y.z")
            .body(Body::from("{}"))
            .unwrap();
        assert_not_enabled(app.oneshot(req).await.unwrap(), "routed POST /mcp").await;
    }

    #[tokio::test]
    async fn full_router_gates_mcp_without_shadowing_the_registry_format() {
        // The native registry format as `api/routes.rs` mounts it, next to
        // the gate (the full router's guest guard fails closed on the
        // unreachable test database, so it is left out here).
        let app: Router = Router::new()
            .nest(
                crate::api::handlers::mcp::MOUNT_PREFIX,
                crate::api::handlers::mcp::router(),
            )
            .merge(crate::api::handlers::mcp_edges::public_router())
            .merge(routes_to(|| async { StatusCode::ACCEPTED }))
            .with_state(crate::compat::tests::test_state());
        let status = |path: &'static str| {
            let app = app.clone();
            async move {
                let req = Request::builder().uri(path).body(Body::empty()).unwrap();
                app.oneshot(req).await.unwrap().status()
            }
        };
        for path in [
            "/mcp",
            "/mcp/",
            "/mcp/sse",
            "/mcp/health",
            "/mcp/admin",
            "/mcp/admin/ep-unknown",
            "/mcp/admin/platform-integrations",
            "/mcp/admin/platform-integrations/current",
            "/.well-known/oauth-authorization-server",
        ] {
            assert_eq!(status(path).await, StatusCode::ACCEPTED, "{path} not gated");
        }
        // Registry-format paths (repository key first) stay native, even for
        // a repository named `admin`.
        for path in ["/mcp/some-repo/v0.1/ping", "/mcp/admin/v0.1/ping"] {
            assert_ne!(status(path).await, StatusCode::ACCEPTED, "{path} was gated");
        }
    }

    #[test]
    fn native_mcp_routes_are_not_shadowed() {
        // The fork's MCP features are nested below /api/v1 (api/routes.rs);
        // the gate owns only root-level /mcp and the OAuth discovery docs,
        // and the host-level well-known route of the fork is Terraform's.
        let src = include_str!("../../api/routes.rs");
        assert!(src.contains("\"/.well-known/terraform.json\""));
        for doc in PATHS.iter().filter(|p| p.starts_with("/.well-known")) {
            assert!(!src.contains(&format!("\"{doc}\"")), "{doc}");
        }
    }
}
