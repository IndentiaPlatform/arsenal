//! The web-UI gateway (`compat/PLAN-access.md` Phase 12).
//!
//! The original's web UI talks to every service through one gateway,
//! `/ui/api/v1`: `POST /ui/api/v1/ui/auth/login` opens a session (a cookie)
//! and `/ui/api/v1/<service path>` reaches the service route, for example
//! `/ui/api/v1/access/api/ui/users` → `/access/api/ui/users`.
//!
//! There is no internal HTTP hop: [`ui_route`] registers one method router
//! under both the service path and the gateway path, so the same handler,
//! behind the same compat auth layer, answers both. The session is the
//! fork's own web session cookie (see [`session`]), so a gateway session
//! authorizes exactly what a native web login would, and nothing else.

use axum::{http::StatusCode, routing::MethodRouter, Router};
use serde_json::Value;

use crate::api::SharedState;
use crate::compat::access::common::{page, PageQuery};
use crate::compat::error::AccessError;

pub mod access_views;
pub mod af;
pub mod af_repos;
pub mod af_security;
pub mod canned;
pub mod idp_views;
pub mod project_views;
pub mod session;
pub mod views;
pub mod writes;

/// The web-UI gateway base.
pub const GATEWAY: &str = "/ui/api/v1";

/// Register `method_router` at `path` and at the gateway's `GATEWAY + path`.
/// `path` is a service path such as `/access/api/ui/users`.
pub(crate) fn ui_route<S: Clone + Send + Sync + 'static>(
    router: Router<S>,
    path: &str,
    method_router: MethodRouter<S>,
) -> Router<S> {
    debug_assert!(path.starts_with('/') && !path.starts_with(GATEWAY));
    router
        .route(path, method_router.clone())
        .route(&format!("{GATEWAY}{path}"), method_router)
}

/// A UI cursor page ([`page`]): the UI reads `cursor` on every page, so it
/// is always present, the next page's start or `null` at the end.
pub(crate) fn ui_page<T>(
    items: Vec<T>,
    key: impl Fn(&T) -> &str,
    query: &PageQuery,
) -> (Vec<T>, Value) {
    let (items, cursor) = page(items, key, query);
    (items, cursor.map_or(Value::Null, Value::String))
}

/// `result` with a `404` answered under the UI's `message` instead (the v1
/// handler's wording differs); any other outcome is unchanged.
pub(crate) fn rename_404<T>(
    result: Result<T, AccessError>,
    message: String,
) -> Result<T, AccessError> {
    result.map_err(|e| match e.status {
        StatusCode::NOT_FOUND => AccessError::new(StatusCode::NOT_FOUND, message),
        _ => e,
    })
}

/// The web-UI routes, merged inside the compat auth layer.
pub fn routes() -> Router<SharedState> {
    session::routes()
        .merge(views::routes())
        .merge(access_views::routes())
        .merge(project_views::routes())
        .merge(idp_views::routes())
        .merge(canned::routes())
        .merge(af_repos::routes())
        .merge(af_security::routes())
        .merge(writes::routes())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_page_always_carries_a_cursor() {
        let q = PageQuery {
            limit: Some(1),
            cursor: None,
        };
        let (items, cursor) = ui_page(vec!["b", "a"], |s| s, &q);
        assert_eq!((items, cursor), (vec!["a"], Value::String("a".into())));
        let (items, cursor) = ui_page(vec!["a"], |s| s, &PageQuery::default());
        assert_eq!((items, cursor), (vec!["a"], Value::Null));
    }

    #[test]
    fn rename_404_rewords_only_not_found() {
        let nf: Result<(), _> = Err(AccessError::new(StatusCode::NOT_FOUND, "old"));
        let err = rename_404(nf, "new".into()).unwrap_err();
        assert!(err.body().to_string().contains("new"));
        let bad: Result<(), _> = Err(AccessError::new(StatusCode::BAD_REQUEST, "old"));
        let err = rename_404(bad, "new".into()).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(err.body().to_string().contains("old"));
        assert_eq!(rename_404(Ok(1), "new".into()).unwrap(), 1);
    }

    #[test]
    fn all_ui_routes_build_together() {
        let _ = routes();
    }
    use crate::compat::platform::tests::status_of;
    use axum::{http::StatusCode, routing::get};

    #[tokio::test]
    async fn ui_route_answers_under_both_bases() {
        let app: Router = ui_route(Router::new(), "/access/api/ui/x", get(|| async { "x" }));
        for path in ["/access/api/ui/x", "/ui/api/v1/access/api/ui/x"] {
            assert_eq!(status_of(app.clone(), "GET", path).await, StatusCode::OK);
            assert_eq!(
                status_of(app.clone(), "POST", path).await,
                StatusCode::METHOD_NOT_ALLOWED,
                "{path}"
            );
        }
        // Only the exact gateway mirror, never a neighbour.
        for path in ["/ui/api/v1/access/api/ui/y", "/ui/api/v2/access/api/ui/x"] {
            assert_eq!(
                status_of(app.clone(), "GET", path).await,
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
    }
}
