//! Internal retention routes (REQ-AF-CLEANUP-024, 025).
//!
//! The retention migration (`$AF/api/retention/migration/...`) and the
//! retention-proxy v1 (`$AF/api/retention/proxy/v1/...`) are service-to-service
//! surfaces of the original: anonymous callers get the usual `401` challenge
//! and every user, the admin included, gets `403` "Forbidden".

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;

/// Root of the internal retention routes.
pub const RETENTION: &str = "/artifactory/api/retention";

/// HTTP method of an internal route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Get,
    Post,
}

/// Every internal route, relative to [`RETENTION`].
pub const ROUTES: &[(Verb, &str)] = &[
    (Verb::Get, "migration/health"),
    (Verb::Get, "migration/policies"),
    (Verb::Get, "migration/prepare/status"),
    (Verb::Get, "migration/runSummary"),
    (Verb::Post, "migration/prepare"),
    (Verb::Post, "migration/markComplete"),
    (Verb::Get, "proxy/v1/config"),
    (Verb::Get, "proxy/v1/config/trashcan"),
    (Verb::Post, "proxy/v1/packages/search"),
    (Verb::Post, "proxy/v1/packages/undeploy"),
    (Verb::Post, "proxy/v1/cleanup/repos/{repo}/validatePackages"),
];

/// Anonymous → `401` (by the extractor), any user → `403` "Forbidden".
async fn refuse(_user: CompatUser) -> Response {
    ArtifactoryError::new(StatusCode::FORBIDDEN, "Forbidden").into_response()
}

/// [`ROUTES`] registered on a router of any state.
fn table<S: Clone + Send + Sync + 'static>() -> Router<S> {
    ROUTES.iter().fold(Router::new(), |router, (verb, path)| {
        let full = format!("{RETENTION}/{path}");
        match verb {
            Verb::Get => router.route(&full, get(refuse)),
            Verb::Post => router.route(&full, post(refuse)),
        }
    })
}

/// The internal retention routes.
pub fn routes() -> Router<SharedState> {
    table()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use crate::compat::auth::CompatPrincipal;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    fn app(principal: Option<CompatPrincipal>) -> Router {
        table::<()>().layer(axum::middleware::from_fn(
            move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                let principal = principal.clone();
                async move {
                    if let Some(p) = principal {
                        req.extensions_mut().insert(p);
                    }
                    next.run(req).await
                }
            },
        ))
    }

    fn admin() -> CompatPrincipal {
        CompatPrincipal::User(AuthExtension {
            username: "admin".into(),
            is_admin: true,
            ..Default::default()
        })
    }

    async fn call(app: Router, verb: Verb, path: &str) -> (StatusCode, Value) {
        let method = match verb {
            Verb::Get => "GET",
            Verb::Post => "POST",
        };
        let path = path.replace("{repo}", "some-repo");
        let req = Request::builder()
            .method(method)
            .uri(format!("{RETENTION}/{path}"))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    async fn every_internal_route_refuses_the_admin_with_forbidden() {
        for (verb, path) in ROUTES {
            let (status, body) = call(app(Some(admin())), *verb, path).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
            assert_eq!(body["errors"][0]["message"], "Forbidden", "{path}");
        }
    }

    #[tokio::test]
    async fn anonymous_gets_401() {
        for (verb, path) in ROUTES {
            let (status, _) = call(app(None), *verb, path).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        }
    }

    #[test]
    fn the_table_covers_migration_and_proxy() {
        assert_eq!(ROUTES.len(), 11);
        assert!(ROUTES.iter().any(|(_, p)| p.starts_with("migration/")));
        assert!(ROUTES.iter().any(|(_, p)| p.starts_with("proxy/v1/")));
    }
}
