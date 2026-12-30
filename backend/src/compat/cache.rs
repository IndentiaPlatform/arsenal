//! Remote-cache management (REQ-PROXY-023, REQ-PROXY-024):
//!
//! - `POST /artifactory/api/zap/<remote>[-cache][/<path>]` expires what the
//!   remote re-checks upstream: cached metadata (the paths the native cache
//!   classifier calls mutable, e.g. `maven-metadata.xml`, packuments, simple
//!   indexes) and remembered upstream misses. Released files stay cached, so
//!   a zap never changes the bytes of an immutable artifact (REQ-PROXY-019).
//!   A generic remote has no metadata: only its misses are forgotten.
//! - `DELETE /artifactory/<remote>-cache/<path>` evicts the file, or every
//!   cached entry under the folder, so the next request re-fetches upstream.
//!
//! Both run on the native proxy cache ([`ProxyService::invalidate_cache`]);
//! nothing here keeps state of its own.

use axum::{
    extract::Request,
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};

use crate::api::middleware::auth::{
    extract_token, try_resolve_auth_outcome, AuthExtension, AuthOutcome,
};
use crate::api::SharedState;
use crate::models::repository::{Repository, RepositoryFormat, RepositoryType};
use crate::services::cache_classifier;
use crate::services::proxy_service::ProxyService;
use crate::services::repository_service::RepositoryService;

use super::auth::CompatAuthState;
use super::content::rewrite::cache_base;
use super::error::ArtifactoryError;

/// Split what follows `api/zap/` into the (decoded) repository key and the
/// folder or file path below it, without surrounding slashes.
pub fn zap_target(rest: &str) -> (String, String) {
    let rest = rest.trim_matches('/');
    let (key, path) = rest.split_once('/').unwrap_or((rest, ""));
    (decode(key), decode(path.trim_matches('/')))
}

/// `path` is `prefix` itself or lies below it; an empty prefix is the root.
pub fn is_under(path: &str, prefix: &str) -> bool {
    prefix.is_empty()
        || path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether a zap forgets the cached entry at `path`: a remembered miss
/// always, a body only when it is metadata of a format that has some.
pub fn zap_evicts(format: &RepositoryFormat, path: &str, negative: bool) -> bool {
    if negative {
        return true;
    }
    !matches!(format, RepositoryFormat::Generic)
        && !cache_classifier::classify(format, path).is_immutable()
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|d| d.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

/// The remote a zap or cache delete addresses: `<remote>-cache` or the
/// remote's own key. `None` for anything else (a local, a virtual, an
/// unknown key), which is refused the same way so it reveals nothing.
async fn remote_of(state: &SharedState, key: &str) -> Option<Repository> {
    let service = RepositoryService::new(state.db.clone());
    for candidate in [cache_base(key), Some(key)].into_iter().flatten() {
        if let Ok(repo) = service.get_by_key(candidate).await {
            return (repo.repo_type == RepositoryType::Remote).then_some(repo);
        }
    }
    None
}

/// The authenticated caller, or the Artifactory refusal to send. The
/// request is taken `&mut` because a shared borrow held across an await
/// makes the handler future `!Send` (a request body is not `Sync`).
async fn caller(auth: &CompatAuthState, request: &mut Request) -> Result<AuthExtension, Response> {
    let path = request.uri().path().to_string();
    match try_resolve_auth_outcome(&auth.auth_service, extract_token(request), true).await {
        AuthOutcome::Resolved(user) => Ok(user),
        outcome => Err(super::npm_api::refusal(&path, outcome)),
    }
}

/// Whether `user` may evict entries of `repo`'s cache. Zap and cache delete
/// both remove content, so the credential must carry `delete:artifacts` and
/// not be restricted away from the remote before any entitlement counts.
async fn may(state: &SharedState, user: &AuthExtension, repo: &Repository, action: &str) -> bool {
    if !super::auth::token_allows(user, "delete:artifacts", Some(repo.id)) {
        return false;
    }
    user.is_admin
        || state
            .permission_service
            .check_repository_action(user.user_id, repo.id, action, false)
            .await
            .unwrap_or(false)
}

fn proxy(state: &SharedState) -> Result<&ProxyService, Response> {
    state.proxy_service.as_deref().ok_or_else(|| {
        ArtifactoryError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The remote repository cache is not available",
        )
        .into_response()
    })
}

/// Evict every cached entry under `prefix` for which `pick` holds; the
/// number evicted.
async fn evict<F>(proxy: &ProxyService, repo: &Repository, prefix: &str, pick: F) -> usize
where
    F: Fn(&str, bool) -> bool,
{
    let mut evicted = 0;
    for path in proxy.list_cache_entry_paths(&repo.key).await {
        if !is_under(&path, prefix) {
            continue;
        }
        let negative = proxy
            .get_cache_metadata(&repo.key, &path)
            .await
            .ok()
            .flatten()
            .is_some_and(|m| m.negative_cached_until.is_some());
        if pick(&path, negative) && proxy.invalidate_cache(repo, &path).await.is_ok() {
            evicted += 1;
        }
    }
    evicted
}

/// `POST /artifactory/api/zap/<key>[/<path>]`; `rest` follows `api/zap/`.
pub async fn zap(
    state: &SharedState,
    auth: &CompatAuthState,
    mut request: Request,
    rest: &str,
) -> Response {
    let user = match caller(auth, &mut request).await {
        Ok(u) => u,
        Err(refusal) => return refusal,
    };
    let (key, prefix) = zap_target(rest);
    let Some(repo) = remote_of(state, &key).await else {
        return ArtifactoryError::bad_request(format!(
            "Zap is only supported on the cache of a remote repository: '{key}'"
        ))
        .into_response();
    };
    if !may(state, &user, &repo, "admin").await {
        return ArtifactoryError::forbidden(format!(
            "User '{}' may not zap the cache of '{}'",
            user.username, repo.key
        ))
        .into_response();
    }
    let proxy = match proxy(state) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let format = repo.format.clone();
    let n = evict(proxy, &repo, &prefix, |p, neg| zap_evicts(&format, p, neg)).await;
    let mut out = (
        StatusCode::OK,
        format!("Zapped {n} cached items in {}-cache/{prefix}", repo.key),
    )
        .into_response();
    out.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    out
}

/// `DELETE /artifactory/<remote>-cache/<path>`: `base` is the remote's key,
/// `path` decoded. `None` when `base` is not a remote (the caller then
/// answers as before).
pub async fn delete(
    state: &SharedState,
    auth: &CompatAuthState,
    request: &mut Request,
    base: &str,
    path: &str,
) -> Option<Response> {
    let repo = remote_of(state, base).await?;
    let user = match caller(auth, request).await {
        Ok(u) => u,
        Err(refusal) => return Some(refusal),
    };
    if !may(state, &user, &repo, "delete").await {
        return Some(
            ArtifactoryError::forbidden(format!(
                "User '{}' needs DELETE permission on '{}-cache'",
                user.username, repo.key
            ))
            .into_response(),
        );
    }
    let proxy = match proxy(state) {
        Ok(p) => p,
        Err(r) => return Some(r),
    };
    let prefix = path.trim_matches('/');
    let n = evict(proxy, &repo, prefix, |_, _| true).await;
    Some(if n == 0 && !prefix.is_empty() {
        ArtifactoryError::not_found(format!("Could not locate artifact '{base}-cache:{prefix}'"))
            .into_response()
    } else {
        StatusCode::NO_CONTENT.into_response()
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zap_target_splits_and_decodes() {
        assert_eq!(
            zap_target("r-cache/org/ep/px"),
            ("r-cache".into(), "org/ep/px".into())
        );
        assert_eq!(zap_target("r-cache"), ("r-cache".into(), String::new()));
        assert_eq!(zap_target("r-cache/"), ("r-cache".into(), String::new()));
        assert_eq!(
            zap_target("r%2Dx-cache/a%20b/"),
            ("r-x-cache".into(), "a b".into())
        );
    }

    #[test]
    fn is_under_respects_segment_boundaries() {
        assert!(is_under("org/ep/px/a/m.xml", ""));
        assert!(is_under("org/ep/px/a/m.xml", "org/ep/px"));
        assert!(is_under("org/ep/px", "org/ep/px"));
        assert!(!is_under("org/ep/pxy/a", "org/ep/px"));
        assert!(!is_under("org/other", "org/ep"));
    }

    #[test]
    fn zap_forgets_misses_and_metadata_but_keeps_released_files() {
        let maven = RepositoryFormat::Maven;
        assert!(zap_evicts(&maven, "org/ep/px/a/maven-metadata.xml", false));
        assert!(!zap_evicts(&maven, "org/ep/px/a/1.0/a-1.0.jar", false));
        assert!(zap_evicts(&maven, "org/ep/px/a/1.0/a-1.0.jar", true));
        let generic = RepositoryFormat::Generic;
        assert!(!zap_evicts(&generic, "d/x.txt", false));
        assert!(zap_evicts(&generic, "d/late.txt", true));
    }
}
