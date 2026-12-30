//! `OPTIONS` → `Allow` for the wave's routers (`compat/PLAN-access.md`
//! task 0.6).
//!
//! The original answers a plain `OPTIONS` on a registered route with `200`
//! and an `Allow` header listing the route's methods. axum answers it with
//! `405` and the same `Allow` header when the path matched but no `OPTIONS`
//! handler is registered. This layer turns exactly that answer into `200`;
//! axum then sets the route's `Allow` on it (it does so for every answer of
//! a method router's fallback that has no `Allow` yet, after the per-route
//! layers ran, so the layer itself never sees the header). A path that
//! matches nothing keeps its `404`/`501`, a route that answers `OPTIONS`
//! itself (an `any` catch-all) keeps its answer, and every other method
//! passes through untouched.
//!
//! tower-http's `CorsLayer` answers *every* `OPTIONS` itself (`200`, no
//! `Allow`), so a plain `OPTIONS` would never reach a router. The instance
//! CORS layer in `main.rs` is therefore wrapped in [`PreflightOnly`]: a real
//! preflight (`OPTIONS` + `Access-Control-Request-Method`, Fetch spec) still
//! goes to CORS unchanged; a plain `OPTIONS` skips it and is answered by the
//! routers (no CORS headers, so a cross-origin page cannot read it).

use std::task::{Context, Poll};

use axum::{
    body::Body,
    extract::Request,
    http::{
        header::{ACCESS_CONTROL_REQUEST_METHOD, ALLOW},
        Method, StatusCode,
    },
    middleware::{self, Next},
    response::Response,
    Router,
};
use futures::future::Either;
use tower::{Layer, Service};

/// Wraps a CORS layer so that only real preflights reach it; see the
/// module docs. `PreflightOnly(cors)` is a drop-in `.layer(...)` argument.
#[derive(Clone)]
pub struct PreflightOnly<L>(pub L);

impl<L: Layer<S>, S: Clone> Layer<S> for PreflightOnly<L> {
    type Service = PreflightOnlyService<L::Service, S>;

    fn layer(&self, inner: S) -> Self::Service {
        PreflightOnlyService {
            cors: self.0.layer(inner.clone()),
            plain: inner,
        }
    }
}

/// Service of [`PreflightOnly`].
#[derive(Clone)]
pub struct PreflightOnlyService<C, S> {
    cors: C,
    plain: S,
}

impl<C, S, B, R> Service<axum::http::Request<B>> for PreflightOnlyService<C, S>
where
    C: Service<axum::http::Request<B>, Response = R>,
    S: Service<axum::http::Request<B>, Response = R, Error = C::Error>,
{
    type Response = R;
    type Error = C::Error;
    type Future = Either<C::Future, S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        match self.cors.poll_ready(cx) {
            Poll::Ready(Ok(())) => self.plain.poll_ready(cx),
            other => other,
        }
    }

    fn call(&mut self, req: axum::http::Request<B>) -> Self::Future {
        if is_plain_options(req.method(), req.headers()) {
            Either::Right(self.plain.call(req))
        } else {
            Either::Left(self.cors.call(req))
        }
    }
}

/// `OPTIONS` that is not a CORS preflight (no `Access-Control-Request-Method`).
fn is_plain_options(method: &Method, headers: &axum::http::HeaderMap) -> bool {
    method == Method::OPTIONS && !headers.contains_key(ACCESS_CONTROL_REQUEST_METHOD)
}

/// Wrap `router` so that a plain `OPTIONS` on one of its routes answers
/// `200` with `Allow`. Apply it to the wave's routers only, before they
/// are merged into the compat router.
pub(crate) fn with_allow<S: Clone + Send + Sync + 'static>(router: Router<S>) -> Router<S> {
    router.layer(middleware::from_fn(options_allow))
}

async fn options_allow(req: Request, next: Next) -> Response {
    if req.method() != Method::OPTIONS {
        return next.run(req).await;
    }
    let res = next.run(req).await;
    if res.status() != StatusCode::METHOD_NOT_ALLOWED || res.headers().contains_key(ALLOW) {
        return res;
    }
    // The method router's own 405 (path matched, no OPTIONS handler). axum
    // adds the route's `Allow` to this response after the layer returns,
    // because it carries no `Allow` of its own.
    Response::new(Body::empty())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{any, get, post};
    use tower::ServiceExt;

    fn app() -> Router {
        with_allow(
            Router::new()
                .route("/w/upload", post(|| async { "posted" }))
                .route("/w/item", get(|| async { "got" }).put(|| async { "put" }))
                .route("/w/own", any(|| async { StatusCode::NOT_IMPLEMENTED })),
        )
    }

    async fn call(method: &str, path: &str) -> Response {
        app()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    fn allow_of(res: &Response) -> Vec<String> {
        res.headers()
            .get(ALLOW)
            .map(|v| v.to_str().unwrap())
            .unwrap_or("")
            .split(',')
            .map(|m| m.trim().to_string())
            .collect()
    }

    #[tokio::test]
    async fn options_on_a_post_only_route_answers_200_with_allow() {
        let res = call("OPTIONS", "/w/upload").await;
        assert_eq!(res.status(), StatusCode::OK);
        let allow = allow_of(&res);
        assert!(allow.contains(&"POST".to_string()), "{allow:?}");
        assert!(!allow.contains(&"GET".to_string()), "{allow:?}");
    }

    #[tokio::test]
    async fn options_lists_every_registered_method() {
        let res = call("OPTIONS", "/w/item").await;
        assert_eq!(res.status(), StatusCode::OK);
        let allow = allow_of(&res);
        for m in ["GET", "PUT"] {
            assert!(allow.contains(&m.to_string()), "{m} in {allow:?}");
        }
    }

    #[tokio::test]
    async fn options_on_an_unknown_path_keeps_404() {
        let res = call("OPTIONS", "/w/nothing").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        assert!(res.headers().get(ALLOW).is_none());
    }

    #[tokio::test]
    async fn options_answered_by_the_route_itself_is_untouched() {
        // A catch-all (`any`) answers OPTIONS itself: its 501 stays.
        assert_eq!(
            call("OPTIONS", "/w/own").await.status(),
            StatusCode::NOT_IMPLEMENTED
        );
    }

    #[tokio::test]
    async fn other_methods_pass_through() {
        assert_eq!(call("GET", "/w/item").await.status(), StatusCode::OK);
        // A wrong non-OPTIONS method still gets axum's 405.
        assert_eq!(
            call("DELETE", "/w/upload").await.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }

    /// `app()` behind the instance CORS layer as `main.rs` installs it.
    fn behind_cors() -> Router {
        app().layer(PreflightOnly(
            tower_http::cors::CorsLayer::new()
                .allow_origin(tower_http::cors::AllowOrigin::list(["http://ui.example"
                    .parse()
                    .unwrap()]))
                .allow_methods([Method::GET, Method::POST]),
        ))
    }

    async fn send(app: Router, req: Request) -> Response {
        app.oneshot(req).await.unwrap()
    }

    #[tokio::test]
    async fn plain_options_passes_the_cors_layer_to_the_router() {
        let res = send(
            behind_cors(),
            Request::builder()
                .method("OPTIONS")
                .uri("/w/upload")
                .header("Origin", "http://ui.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(allow_of(&res).contains(&"POST".to_string()));
        // Answered by the router, not by CORS.
        assert!(res.headers().get("access-control-allow-methods").is_none());
        let res = send(
            behind_cors(),
            Request::builder()
                .method("OPTIONS")
                .uri("/w/nothing")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn real_preflights_still_go_to_cors() {
        let res = send(
            behind_cors(),
            Request::builder()
                .method("OPTIONS")
                .uri("/w/nothing")
                .header("Origin", "http://ui.example")
                .header("Access-Control-Request-Method", "POST")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers()["access-control-allow-origin"],
            "http://ui.example"
        );
        assert!(res.headers().get(ALLOW).is_none());
        // A foreign origin's preflight gets no allow-origin, as before.
        let res = send(
            behind_cors(),
            Request::builder()
                .method("OPTIONS")
                .uri("/w/upload")
                .header("Origin", "http://evil.example")
                .header("Access-Control-Request-Method", "POST")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(res.headers().get("access-control-allow-origin").is_none());
    }

    #[tokio::test]
    async fn non_options_requests_still_get_cors_headers() {
        let res = send(
            behind_cors(),
            Request::builder()
                .uri("/w/item")
                .header("Origin", "http://ui.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers()["access-control-allow-origin"],
            "http://ui.example"
        );
    }

    #[test]
    fn plain_options_is_exactly_options_without_request_method() {
        let mut h = axum::http::HeaderMap::new();
        assert!(is_plain_options(&Method::OPTIONS, &h));
        assert!(!is_plain_options(&Method::GET, &h));
        h.insert(ACCESS_CONTROL_REQUEST_METHOD, "GET".parse().unwrap());
        assert!(!is_plain_options(&Method::OPTIONS, &h));
    }

    #[tokio::test]
    async fn layer_survives_a_merge_and_stays_scoped_to_the_wave_router() {
        // As in `compat::router`: the wave router is merged next to MVP
        // routes, which keep axum's plain 405 for OPTIONS.
        let outer: Router = Router::new()
            .route("/mvp/only-post", post(|| async { "mvp" }))
            .merge(app())
            .layer(middleware::from_fn(|r: Request, n: Next| async move {
                n.run(r).await
            }));
        let status = |path: &'static str| {
            let outer = outer.clone();
            async move {
                outer
                    .oneshot(
                        Request::builder()
                            .method("OPTIONS")
                            .uri(path)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap()
            }
        };
        let res = status("/w/upload").await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(allow_of(&res).contains(&"POST".to_string()));
        assert_eq!(
            status("/mvp/only-post").await.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        assert_eq!(status("/w/nothing").await.status(), StatusCode::NOT_FOUND);
    }
}
