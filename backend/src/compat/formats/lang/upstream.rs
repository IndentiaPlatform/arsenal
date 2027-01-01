//! Upstream reads of language-format remotes that the native proxy routes do
//! not cover: a file of another host than the remote's configured upstream
//! (a VCS archive, a Swift external dependency) or an uncached upstream
//! document (pub advisories). Every read goes through the shared proxy
//! service, so the remote's origin policy, the SSRF guard and the body
//! ceilings apply.

use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::error::AppError;
use crate::models::repository::Repository;
use crate::services::proxy_service::ProxyService;

/// Largest uncached upstream document read.
const MAX_DOCUMENT: usize = 16 << 20;

fn proxy(state: &SharedState) -> Result<&ProxyService, Response> {
    state.proxy_service.as_deref().ok_or_else(|| {
        ArtifactoryError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The remote repository cache is not available",
        )
        .into_response()
    })
}

/// An upstream failure as the client sees it: a missing upstream file is
/// `404`, anything else `502`.
pub fn failure(e: &AppError) -> Response {
    match e {
        AppError::NotFound(_) => ArtifactoryError::not_found("Not Found").into_response(),
        _ => ArtifactoryError::new(StatusCode::BAD_GATEWAY, "The upstream request failed")
            .into_response(),
    }
}

/// The remote repository `key`.
pub async fn remote(state: &SharedState, key: &str) -> Result<Repository, Response> {
    state
        .create_repository_service()
        .get_by_key(key)
        .await
        .map_err(|_| ArtifactoryError::not_found("Not Found").into_response())
}

/// `<base>/<path>` with exactly one `/` between them.
pub fn join(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// The absolute URL `url`, read now (no cache), without the remote's
/// upstream credentials.
pub async fn fetch_url(
    state: &SharedState,
    repo: &Repository,
    url: &str,
) -> Result<(Bytes, Option<String>), Response> {
    proxy(state)?
        .fetch_metadata_capped_anonymous(url, repo.id, MAX_DOCUMENT)
        .await
        .map_err(|e| failure(&e))
}

/// `path` below `upstream`, through the remote's proxy cache, cached at
/// `cache_path` (what the remote's `-cache` tree shows).
pub async fn fetch_cached(
    state: &SharedState,
    repo: &Repository,
    upstream: &str,
    path: &str,
    cache_path: &str,
) -> Result<(Bytes, Option<String>), Response> {
    let mut source = repo.clone();
    source.upstream_url = Some(upstream.trim_end_matches('/').to_string());
    let (bytes, content_type, _encoding) = proxy(state)?
        .fetch_artifact_with_cache_path(&source, path, cache_path)
        .await
        .map_err(|e| failure(&e))?
        .into_parts();
    Ok((bytes, content_type))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_and_failures() {
        assert_eq!(join("https://h/", "/a/b"), "https://h/a/b");
        assert_eq!(join("https://h", "a"), "https://h/a");
        assert_eq!(
            failure(&AppError::NotFound("x".into())).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            failure(&AppError::BadGateway("x".into())).status(),
            StatusCode::BAD_GATEWAY
        );
    }
}
