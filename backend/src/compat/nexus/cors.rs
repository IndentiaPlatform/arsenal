//! Keeps the instance CORS layer off the Nexus URL space.
//!
//! `tower_http::cors::CorsLayer` answers every `OPTIONS` request itself (as a
//! preflight, 200 with an empty body), so without this the Nexus routes never
//! see an `OPTIONS`: `/error.html` would answer 200 instead of its 404 page
//! (REQ-NEXUS-SYSTEM-054) and content paths could not answer their 405s.
//! Nexus itself sends no CORS headers, so the Nexus URL space
//! ([`super::owns_path`]) simply runs without the layer; every other path goes
//! through it unchanged.
//!
//! `main.rs` wraps the CORS layer once: `.layer(nexus::cors::bypass(cors))`.

use std::task::{Context, Poll};

use axum::http::Request;
use futures::future::{BoxFuture, FutureExt};
use tower::{Layer, Service};

/// Wraps `layer` so requests whose path [`super::owns_path`] claims skip it.
pub fn bypass<L>(layer: L) -> PathBypassLayer<L> {
    PathBypassLayer {
        layer,
        skip: |p| super::owns_path(p) || crate::compat::later::bypasses_cors(p),
    }
}

/// A layer applied to every path except those `skip` returns true for.
#[derive(Clone)]
pub struct PathBypassLayer<L> {
    layer: L,
    skip: fn(&str) -> bool,
}

impl<L, S> Layer<S> for PathBypassLayer<L>
where
    L: Layer<S>,
    S: Clone,
{
    type Service = PathBypass<S, L::Service>;

    fn layer(&self, inner: S) -> Self::Service {
        PathBypass {
            wrapped: self.layer.layer(inner.clone()),
            inner,
            skip: self.skip,
        }
    }
}

/// The service of [`PathBypassLayer`].
#[derive(Clone)]
pub struct PathBypass<S, W> {
    inner: S,
    wrapped: W,
    skip: fn(&str) -> bool,
}

impl<S, W, B, R> Service<Request<B>> for PathBypass<S, W>
where
    S: Service<Request<B>, Response = R> + Clone + Send + 'static,
    S::Future: Send + 'static,
    W: Service<Request<B>, Response = R, Error = S::Error> + Clone + Send + 'static,
    W::Future: Send + 'static,
    B: Send + 'static,
{
    type Response = R;
    type Error = S::Error;
    type Future = BoxFuture<'static, Result<R, S::Error>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        // Both paths must be ready before either is used: axum routers are
        // always ready, so this never parks a request.
        match self.inner.poll_ready(cx) {
            Poll::Ready(Ok(())) => self.wrapped.poll_ready(cx),
            other => other,
        }
    }

    fn call(&mut self, req: Request<B>) -> Self::Future {
        if (self.skip)(req.uri().path()) {
            self.inner.call(req).boxed()
        } else {
            self.wrapped.call(req).boxed()
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Method, StatusCode},
        routing::any,
        Router,
    };
    use tower::ServiceExt;
    use tower_http::cors::CorsLayer;

    async fn options(path: &str) -> StatusCode {
        let app: Router = Router::new()
            .route("/error.html", any(|| async { StatusCode::NOT_FOUND }))
            .route(
                "/api/v1/x",
                any(|| async { StatusCode::METHOD_NOT_ALLOWED }),
            )
            .layer(bypass(CorsLayer::new()));
        app.oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri(path)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
    }

    #[tokio::test]
    async fn nexus_paths_skip_the_cors_layer_and_others_keep_it() {
        // The Nexus route answers its own OPTIONS.
        assert_eq!(options("/error.html").await, StatusCode::NOT_FOUND);
        // A native path still gets the CORS preflight answer.
        assert_eq!(options("/api/v1/x").await, StatusCode::OK);
    }
}
