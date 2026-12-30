//! Answers for platform services the original trial does not run.
//!
//! These routes sit outside the compat auth layer: the original's router
//! answers them before any service authenticates, so credentials (none,
//! Basic or bearer) never change the answer.
//!
//! - Pipelines (REQ-OTHER-PRODUCTS-001): the platform routes
//!   `/pipelines/api/v1/...` to a service that is not deployed, so nginx
//!   answers `502 Bad Gateway`; every other `/pipelines` path gets the
//!   router 404.
//! - Insight, Mission Control, Grid and Bridge (REQ-OTHER-PRODUCTS-002):
//!   none of them runs, so every path under their prefixes gets the router
//!   404 (never `401`). The Grid/Bridge [LATER] probes see that 404 and SKIP.
//! - Debug routes (REQ-LATER-MISC-029): service-internal profiling (pprof)
//!   and swagger/docs UIs, at the root or under `/runtime`, are never
//!   reachable through the platform router: the router 404 for anonymous and
//!   authenticated callers alike.

use axum::routing::any;
use axum::Router;

use super::edge::{nginx_502, router_404};

/// Service prefixes the platform router knows but no service answers.
pub const ROUTER_404_PREFIXES: &[&str] = &[
    "/pipelines",
    "/insight",
    "/insight-scheduler",
    "/grid",
    // `/mc` and `/bridge-client` are `compat::federation::undeployed` (same
    // router 404), merged in [`routes`].
    "/bridge-server",
    // debug routes (REQ-LATER-MISC-029)
    "/profiling",
    "/docs/swagger",
    "/docs/ui",
    "/runtime/profiling",
    "/runtime/docs",
];

/// Routes for the absent services, merged into [`super::edge_routes`].
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let router = Router::new()
        .route("/pipelines/api/v1", any(|| async { nginx_502() }))
        .route("/pipelines/api/v1/{*rest}", any(|| async { nginx_502() }));
    // `/pfed`, `/mc`, `/bridge-client`: the federation wave's page, outside
    // the compat auth layer like every absent service (R.1).
    let router = router.merge(crate::compat::federation::undeployed::prefix_routes());
    ROUTER_404_PREFIXES.iter().fold(router, |r, prefix| {
        r.route(prefix, any(|| async { router_404() }))
            .route(&format!("{prefix}/"), any(|| async { router_404() }))
            .route(
                &format!("{prefix}/{{*rest}}"),
                any(|| async { router_404() }),
            )
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::edge::tests::parts;
    use axum::body::Body;
    use axum::http::{header, Method, Request, StatusCode};
    use tower::ServiceExt;

    async fn call(method: Method, path: &str, auth: Option<&str>) -> (StatusCode, String, String) {
        let mut req = Request::builder().method(method).uri(path);
        if let Some(a) = auth {
            req = req.header(header::AUTHORIZATION, a);
        }
        let resp = routes::<()>()
            .oneshot(req.body(Body::from("{\"files\":[]}")).unwrap())
            .await
            .unwrap();
        let (status, ctype, body) = parts(resp).await;
        (status, ctype.unwrap_or_default(), body)
    }

    #[tokio::test]
    async fn pipelines_api_answers_nginx_502_for_any_method_and_credentials() {
        for path in [
            "/pipelines/api/v1",
            "/pipelines/api/v1/system/info",
            "/pipelines/api/v1/pipelineSources/1",
        ] {
            for method in [Method::GET, Method::POST, Method::DELETE, Method::PUT] {
                for auth in [
                    None,
                    Some("Basic YWRtaW46cGFzc3dvcmQ="),
                    Some("Bearer x.y.z"),
                ] {
                    let (status, ctype, body) = call(method.clone(), path, auth).await;
                    assert_eq!(status, StatusCode::BAD_GATEWAY, "{method} {path}");
                    assert!(ctype.starts_with("text/html"), "{ctype}");
                    assert!(body.contains("502 Bad Gateway"));
                    assert!(serde_json::from_str::<serde_json::Value>(&body).is_err());
                }
            }
        }
    }

    #[tokio::test]
    async fn other_pipelines_paths_answer_the_router_404() {
        for path in [
            "/pipelines",
            "/pipelines/",
            "/pipelines/no-such-page",
            "/pipelines/api/v2/x",
        ] {
            let (status, ctype, body) = call(Method::GET, path, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert_eq!(ctype, "text/plain; charset=utf-8");
            assert_eq!(body, "404 page not found");
        }
    }

    #[tokio::test]
    async fn insight_mc_grid_bridge_answer_the_router_404_for_any_credentials() {
        let calls = [
            (Method::GET, None),
            (Method::GET, Some("Basic YWRtaW46cGFzc3dvcmQ=")),
            (Method::GET, Some("Bearer x.y.z")),
            (Method::DELETE, None),
            (Method::POST, Some("Bearer x.y.z")),
            (Method::PUT, Some("Basic YWRtaW46cGFzc3dvcmQ=")),
        ];
        for path in [
            "/insight",
            "/insight/api/v1/metrics/pipelines/projects/testreports",
            "/insight-scheduler/api/v1/x",
            "/grid/api/v1/sites",
            "/bridge-server/api/v1/bridges/b1",
        ] {
            for (method, auth) in calls.iter().cloned() {
                let (status, ctype, body) = call(method.clone(), path, auth).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
                assert_eq!(ctype, "text/plain; charset=utf-8");
                assert_eq!(body, "404 page not found");
            }
        }
    }

    #[tokio::test]
    async fn debug_routes_answer_the_router_404_for_any_credentials() {
        for path in [
            "/profiling/debug/pprof/",
            "/profiling/debug/pprof/heap",
            "/runtime/profiling/debug/pprof/",
            "/docs/swagger/index.html",
            "/docs/ui/index.html",
            "/runtime/docs/swagger/index.html",
        ] {
            for auth in [
                None,
                Some("Basic YWRtaW46cGFzc3dvcmQ="),
                Some("Bearer x.y.z"),
            ] {
                let (status, ctype, body) = call(Method::GET, path, auth).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
                assert_eq!(ctype, "text/plain; charset=utf-8");
                assert_eq!(body, "404 page not found");
            }
        }
    }
}
