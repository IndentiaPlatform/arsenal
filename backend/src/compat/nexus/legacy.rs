//! NXRM2 style URLs (REQ-NEXUS-REPOS-136..138).
//!
//! While the `LegacyUrlCapability` is enabled, `/content/repositories/<r>/<p>`,
//! `/content/groups/<r>/<p>` and `/service/local/repositories/<r>/<p>` are
//! answered by the authenticated Nexus router at `/repository/<r>/<p>`
//! (internal `oneshot`, query kept), so bytes, `ETag`, authentication,
//! method rules, writes and deletes cannot drift from the current URL. The
//! path after the repository name is used as-is: the Nexus 2
//! `.../content/<p>` form is not stripped.
//!
//! While the capability is off they answer the HTML 404 page, without
//! authentication, as Nexus does for a path it does not serve.

use arsenal_store::StorePool;
use axum::{
    extract::Request,
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    Router,
};
use tower::ServiceExt;

use super::{error::NexusError, system::capability_effects, CONTENT_PREFIX};

/// The three NXRM2 prefixes.
pub const LEGACY_PREFIXES: [&str; 3] = [
    "/content/repositories",
    "/content/groups",
    "/service/local/repositories",
];

/// The NXRM2 routes; `current` is the authenticated Nexus router that
/// answers `/repository/...`.
pub fn routes<S: Clone + Send + Sync + 'static>(db: StorePool, current: Router) -> Router<S> {
    LEGACY_PREFIXES
        .iter()
        .fold(Router::new(), |router, prefix| {
            let (db, current) = (db.clone(), current.clone());
            let service = tower::service_fn(move |req: Request| {
                let (db, current) = (db.clone(), current.clone());
                async move {
                    let on = capability_effects::current(&db).await.legacy_urls;
                    Ok::<_, std::convert::Infallible>(forward(on, current, req).await)
                }
            });
            router.nest_service(prefix, service)
        })
}

/// `req` arrives with the legacy prefix stripped (`nest_service`).
async fn forward(on: bool, current: Router, mut req: Request) -> Response {
    let Some(uri) = on.then(|| rewrite(req.uri())).flatten() else {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    };
    *req.uri_mut() = uri;
    match current.oneshot(req).await {
        Ok(resp) => resp,
        Err(never) => match never {},
    }
}

/// The `/repository` URI for a prefix-stripped legacy `uri` (query kept).
/// `None` when there is no repository segment.
fn rewrite(uri: &Uri) -> Option<Uri> {
    let rest = uri.path();
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    if rest.is_empty() || rest.starts_with('/') {
        return None;
    }
    let path = format!("{CONTENT_PREFIX}/{rest}");
    let pq = match uri.query() {
        Some(q) => format!("{path}?{q}"),
        None => path,
    };
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(pq.parse().ok()?);
    Uri::from_parts(parts).ok()
}

/// True when `path` is under one of the [`LEGACY_PREFIXES`] (whole segment).
pub fn owns_path(path: &str) -> bool {
    LEGACY_PREFIXES.iter().any(|prefix| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::header, routing::any};

    fn uri(s: &str) -> Uri {
        s.parse().unwrap()
    }

    #[test]
    fn rewrite_maps_onto_the_repository_prefix() {
        assert_eq!(
            rewrite(&uri("/raw/dir/a.txt")).unwrap(),
            "/repository/raw/dir/a.txt"
        );
        assert_eq!(
            rewrite(&uri("/raw/content/dir/a.txt?x=1")).unwrap(),
            "/repository/raw/content/dir/a.txt?x=1"
        );
        assert_eq!(rewrite(&uri("/raw")).unwrap(), "/repository/raw");
        assert!(rewrite(&uri("/")).is_none());
        assert!(rewrite(&uri("//x")).is_none());
    }

    #[test]
    fn owns_path_matches_the_three_prefixes_only() {
        for p in [
            "/content/repositories",
            "/content/repositories/r/a",
            "/content/groups/g/a",
            "/service/local/repositories/r/a",
        ] {
            assert!(owns_path(p), "{p}");
        }
        for p in [
            "/content",
            "/content/repositoriesx/r",
            "/content/other/r",
            "/service/local",
            "/service/local/status",
        ] {
            assert!(!owns_path(p), "{p}");
        }
    }

    fn echo() -> Router {
        Router::new().route(
            "/{*p}",
            any(|req: Request| async move { format!("{} {}", req.method(), req.uri()) }),
        )
    }

    async fn call(on: bool, path: &str) -> (StatusCode, Option<String>, String) {
        let mut req = Request::builder()
            .method("PATCH")
            .uri(path)
            .body(Body::empty())
            .unwrap();
        // what nest_service hands over: the prefix stripped
        *req.uri_mut() = uri(path);
        let resp = forward(on, echo(), req).await;
        let status = resp.status();
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string());
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        (status, ct, String::from_utf8_lossy(&body).into_owned())
    }

    #[tokio::test]
    async fn on_forwards_method_and_rewritten_uri() {
        let (status, _, body) = call(true, "/raw/dir/a.txt?q=1").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "PATCH /repository/raw/dir/a.txt?q=1");
    }

    #[tokio::test]
    async fn off_or_no_repository_is_the_html_404() {
        for (on, path) in [(false, "/raw/dir/a.txt"), (true, "/")] {
            let (status, ct, _) = call(on, path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{on} {path}");
            assert!(ct.unwrap().starts_with("text/html"), "{on} {path}");
        }
    }
}
