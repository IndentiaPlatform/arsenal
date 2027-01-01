//! Repository actions (N2.3): `invalidate-cache`, `rebuild-index` and
//! `health-check` on `/v1/repositories/{name}/...` (REQ-NEXUS-REPOS-012,
//! 013, 014).
//!
//! Every action resolves the repository the way Nexus's REST adapter does:
//! unknown, or not readable by the caller, is `404 "Repository not found"`;
//! then the caller needs `nexus:repository-admin:<format>:<name>:edit`; then
//! the repository type decides between the action and a 400.

use axum::{
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    Extension,
};

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::NexusError;
use crate::models::repository::Repository;
use crate::services::proxy_catalog;

use super::formats::NexusType;
use super::handlers::{self, Resolved};

pub const INVALIDATE_HOSTED: &str = "You can invalidate cache of proxy or group repository only";
pub const REBUILD_GROUP: &str = "You can rebuild search index of hosted or proxy repository only";
pub const NOT_PROXY: &str = "Repository type is not proxy";
pub const HEALTH_CHECK_OFF: &str = "Repository Health Check instance capability is not enabled";

/// Catalog rows read per page while invalidating a proxy cache.
const PAGE: i64 = 500;

/// The action a request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    InvalidateCache,
    RebuildIndex,
    HealthCheckEnable,
    HealthCheckDisable,
}

/// The Nexus answer to `action` on a repository of type `kind`, before any
/// side effect: `Err` is the response to send as is.
pub fn rule(action: Action, kind: NexusType) -> Result<(), NexusError> {
    let bad = |m: &str| Err(NexusError::star(StatusCode::BAD_REQUEST, m));
    match (action, kind) {
        (Action::InvalidateCache, NexusType::Hosted) => bad(INVALIDATE_HOSTED),
        (Action::RebuildIndex, NexusType::Group) => bad(REBUILD_GROUP),
        (Action::HealthCheckEnable | Action::HealthCheckDisable, NexusType::Hosted)
        | (Action::HealthCheckEnable | Action::HealthCheckDisable, NexusType::Group) => {
            bad(NOT_PROXY)
        }
        // There is no Repository Health Check service behind this layer, so
        // enabling answers what the oracle answers with the capability off.
        (Action::HealthCheckEnable, NexusType::Proxy) => {
            Err(NexusError::star(StatusCode::CONFLICT, HEALTH_CHECK_OFF))
        }
        _ => Ok(()),
    }
}

async fn resolve(
    state: &SharedState,
    user: &NexusUser,
    authz: &Authz,
    name: &str,
    uri: &Uri,
) -> Result<Resolved, Response> {
    let not_found = || NexusError::star(StatusCode::NOT_FOUND, "Repository not found");
    let principal = handlers::principal_of(user);
    let r = match handlers::find(state, name).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(not_found().into_response()),
        Err(e) => return Err(e.into_response()),
    };
    if !handlers::permits(authz, &principal, &r.format, name, "read").await {
        return Err(not_found().into_response());
    }
    handlers::require_admin(authz, &principal, &r.format, name, "edit", uri).await?;
    Ok(r)
}

async fn run(
    state: SharedState,
    user: NexusUser,
    authz: Authz,
    name: String,
    uri: Uri,
    action: Action,
) -> Response {
    let r = match resolve(&state, &user, &authz, &name, &uri).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    if let Err(e) = rule(action, r.kind) {
        return e.into_response();
    }
    if action == Action::InvalidateCache && r.kind == NexusType::Proxy {
        expire_proxy_cache(&state, &r.repo).await;
    }
    // rebuild-index: the native search reads the artifact tables directly,
    // so there is no per-repository index to rebuild. Group invalidation:
    // the fork keeps no merged group content that outlives its members'.
    // Disabling a health check that never ran is a no-op.
    StatusCode::NO_CONTENT.into_response()
}

/// Mark every cached entry of a proxy stale so the next request revalidates
/// it upstream (Nexus keeps the stale copy as the fallback when the remote
/// is gone), and drop cached upstream 404s outright. Best effort, like
/// Nexus's own cache-token bump: a failing entry is logged and skipped.
///
/// The entries are those of the proxy catalog and those held in the cache
/// storage only: buffered metadata fetches (a helm `index.yaml`, ...) are
/// cached without a catalog row.
async fn expire_proxy_cache(state: &SharedState, repo: &Repository) {
    let Some(proxy) = state.proxy_service.as_ref() else {
        return;
    };
    crate::compat::nexus::content::proxy::invalidate(&state.db, proxy, repo).await;
    let mut seen = std::collections::HashSet::new();
    let mut after: Option<String> = None;
    loop {
        let page = match proxy_catalog::list_paged(&state.db, repo.id, after.as_deref(), PAGE).await
        {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(repo = %repo.key, error = %e, "nexus invalidate-cache: catalog read failed");
                break;
            }
        };
        for entry in &page {
            expire_entry(proxy, repo, &entry.path).await;
            seen.insert(entry.path.trim_start_matches('/').to_string());
        }
        if (page.len() as i64) < PAGE {
            break;
        }
        after = page.last().map(|e| e.path.clone());
    }
    for path in uncatalogued(proxy.list_cached_paths(&repo.key).await, &seen) {
        expire_entry(proxy, repo, &path).await;
    }
}

/// The cached `paths` the catalog walk (`seen`) did not already cover.
fn uncatalogued(
    paths: Vec<String>,
    seen: &std::collections::HashSet<String>,
) -> impl Iterator<Item = String> + '_ {
    paths
        .into_iter()
        .filter(move |p| !seen.contains(p.trim_start_matches('/')))
}

/// Expire one cached `path`: a cached upstream 404 is dropped, anything else
/// marked stale.
async fn expire_entry(
    proxy: &crate::services::proxy_service::ProxyService,
    repo: &Repository,
    path: &str,
) {
    let negative = matches!(
        proxy.get_cache_metadata(&repo.key, path).await,
        Ok(Some(m)) if m.negative_cached_until.is_some()
    );
    let res = if negative {
        proxy.invalidate_cache(repo, path).await
    } else {
        proxy.revalidate_cache_metadata(&repo.key, path, 0).await
    };
    if let Err(e) = res {
        tracing::warn!(repo = %repo.key, %path, error = %e, "nexus invalidate-cache: entry skipped");
    }
}

/// `POST /v1/repositories/{name}/invalidate-cache` (REQ-NEXUS-REPOS-012).
pub async fn invalidate_cache(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    run(state, user, authz, name, uri, Action::InvalidateCache).await
}

/// `POST /v1/repositories/{name}/rebuild-index` (REQ-NEXUS-REPOS-013).
pub async fn rebuild_index(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    run(state, user, authz, name, uri, Action::RebuildIndex).await
}

/// `POST /v1/repositories/{name}/health-check` (REQ-NEXUS-REPOS-014).
pub async fn health_check_enable(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    run(state, user, authz, name, uri, Action::HealthCheckEnable).await
}

/// `DELETE /v1/repositories/{name}/health-check` (REQ-NEXUS-REPOS-014).
pub async fn health_check_disable(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    run(state, user, authz, name, uri, Action::HealthCheckDisable).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_only_entries_are_expired_once() {
        let seen: std::collections::HashSet<String> = ["charts/a-1.tgz".to_string()].into();
        let left: Vec<String> = uncatalogued(
            vec![
                "charts/a-1.tgz".into(),
                "/charts/a-1.tgz".into(),
                "index.yaml".into(),
            ],
            &seen,
        )
        .collect();
        assert_eq!(left, vec!["index.yaml".to_string()]);
    }

    async fn body(e: NexusError) -> String {
        #[allow(clippy::disallowed_methods)] // a bounded, in-memory test body
        let b = axum::body::to_bytes(e.into_response().into_body(), 1 << 16)
            .await
            .unwrap();
        String::from_utf8_lossy(&b).to_string()
    }

    async fn refused(action: Action, kind: NexusType) -> (StatusCode, String) {
        let e = rule(action, kind).unwrap_err();
        (e.status(), body(e).await)
    }

    #[tokio::test]
    async fn invalidate_cache_is_for_proxy_and_group() {
        assert!(rule(Action::InvalidateCache, NexusType::Proxy).is_ok());
        assert!(rule(Action::InvalidateCache, NexusType::Group).is_ok());
        let (s, b) = refused(Action::InvalidateCache, NexusType::Hosted).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(b.contains(INVALIDATE_HOSTED), "{b}");
    }

    #[tokio::test]
    async fn rebuild_index_is_for_hosted_and_proxy() {
        assert!(rule(Action::RebuildIndex, NexusType::Hosted).is_ok());
        assert!(rule(Action::RebuildIndex, NexusType::Proxy).is_ok());
        let (s, b) = refused(Action::RebuildIndex, NexusType::Group).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(b.contains(REBUILD_GROUP), "{b}");
    }

    #[tokio::test]
    async fn health_check_is_for_proxy_only() {
        for a in [Action::HealthCheckEnable, Action::HealthCheckDisable] {
            for k in [NexusType::Hosted, NexusType::Group] {
                let (s, b) = refused(a, k).await;
                assert_eq!(s, StatusCode::BAD_REQUEST);
                assert!(b.contains(NOT_PROXY), "{b}");
            }
        }
        assert!(rule(Action::HealthCheckDisable, NexusType::Proxy).is_ok());
        let (s, b) = refused(Action::HealthCheckEnable, NexusType::Proxy).await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert!(b.contains(HEALTH_CHECK_OFF), "{b}");
    }
}
