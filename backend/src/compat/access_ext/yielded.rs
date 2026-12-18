//! The Access extension routes, yielded to other waves (review 2026-12-06,
//! finding 7).
//!
//! `arsenal/wave-access` registers about 30 of the same axum paths
//! (`/access/api/v1/projects/...`, `environments`, `ldap`, `oidc`,
//! `logshipping`, ...). axum panics at startup on two registrations of one
//! path, so this wave registers none of them: only the `/access/*rest`
//! wildcard (which the compat placeholder used to answer with `501`) is a
//! route, and it hands the request to [`super::routes`], whose own fallback
//! is that `501`. This is the pattern of `arsenal/wave-core`'s
//! `compat/yielded.rs`.
//!
//! With only this wave, every Access path reaches this router. After a
//! merge, a path another wave registers wins over the wildcard (matchit
//! prefers a static or parameter segment to a catch-all), so that wave
//! serves it and this router answers only the paths nobody else registers.
//! Keeping one implementation per URL family is still the merge's job:
//! drop the duplicated module from [`super::routes`] then.

use axum::{
    extract::Request, http::Uri, middleware, response::Response, routing::any, Extension, Router,
};
use tower::ServiceExt;

use crate::api::SharedState;
use crate::compat::auth::{compat_auth_middleware, CompatAuthState};

/// The Access extension routes, fully stated, behind compat auth.
#[derive(Clone)]
pub struct Yielded(Router);

impl Yielded {
    pub fn new(state: &SharedState) -> Self {
        Self(
            super::routes()
                .fallback(
                    |uri: Uri| async move { crate::compat::not_implemented_response(uri.path()) },
                )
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

/// `/access/*rest`, dispatched to [`Yielded`].
pub fn routes(state: &SharedState) -> Router<SharedState> {
    Router::new()
        .route("/access/{*rest}", any(dispatch))
        .layer(Extension(Yielded::new(state)))
}

async fn dispatch(Extension(yielded): Extension<Yielded>, request: Request) -> Response {
    // Rebuilt so the wildcard's `rest` parameter does not reach the inner
    // `Path` extractors.
    let path = request.uri().path().to_string();
    match crate::compat::content::rebuild(request, &path) {
        Ok(request) => yielded.serve(request).await,
        Err(refusal) => refusal,
    }
}
