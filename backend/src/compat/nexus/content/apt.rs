//! apt under `/repository/<name>/...` (REQ-NEXUS-CONTENT-080, REPOS-038).
//! The native Debian routes serve the dists tree, the pool and a flat
//! archive's root; this module adds what Nexus does on top:
//!
//! - a `.deb` is served as `application/x-debian-package`;
//! - a proxied `.deb` that is not an ar archive cannot be indexed: `502`, and
//!   the copy the native proxy fill cached is dropped again (it never shows
//!   as an asset);
//! - a `.deb` asset is the component `name/version`, group = architecture,
//!   read from its `<name>_<version>_<arch>.deb` file name.

use std::time::Duration;

use arsenal_store::StorePool;
use axum::{
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};

use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

/// The Content-Type Nexus gives a `.deb`.
pub const DEB_CONTENT_TYPE: &str = "application/x-debian-package";

/// The magic every `.deb` (an ar archive) starts with.
const AR_MAGIC: &[u8] = b"!<arch>\n";

/// How long the cleanup of an invalid `.deb` waits for the native fill.
const CLEANUP_POLLS: u32 = 120;
const CLEANUP_INTERVAL: Duration = Duration::from_millis(250);

/// Whether `path` names a Debian binary package.
pub fn is_deb(path: &str) -> bool {
    path.ends_with(".deb")
}

/// `(name, version, architecture)` of a `<name>_<version>_<arch>.deb` path
/// (the version's `%3a` epoch separator decoded).
pub fn deb_coordinate(path: &str) -> Option<(String, String, String)> {
    let file = path.rsplit('/').next()?.strip_suffix(".deb")?;
    let mut parts = file.splitn(3, '_');
    let (name, version, arch) = (parts.next()?, parts.next()?, parts.next()?);
    if name.is_empty() || version.is_empty() || arch.is_empty() {
        return None;
    }
    let version = urlencoding::decode(version)
        .map(|v| v.into_owned())
        .unwrap_or_else(|_| version.to_string());
    Some((name.to_string(), version, arch.to_string()))
}

/// Whether `head` (the first bytes of a body) is an ar archive.
pub fn is_ar_archive(head: &[u8]) -> bool {
    head.starts_with(AR_MAGIC)
}

/// The Nexus answer of a successful apt read of `path`: a `.deb` gets the
/// Nexus Content-Type and, read through a proxy or group, must be an ar
/// archive (`502` and the cached copy dropped otherwise).
pub(crate) async fn finish_read(
    state: &SharedState,
    repo: &Resolved,
    method: &Method,
    path: &str,
    response: Response,
) -> Response {
    if !matches!(*method, Method::GET | Method::HEAD) || response.status() != StatusCode::OK {
        return response;
    }
    if !is_deb(path) {
        return index_type(repo, path, response);
    }
    let checked = *method == Method::GET && repo.kind != NexusType::Hosted;
    let mut response = if checked {
        let (parts, body) = response.into_parts();
        match super::policy::peek_body(body, AR_MAGIC.len()).await {
            Ok((head, body)) if is_ar_archive(&head) => Response::from_parts(parts, body),
            _ => {
                if repo.kind == NexusType::Proxy {
                    spawn_drop_cached(state, repo, path);
                }
                return NexusError::html(StatusCode::BAD_GATEWAY).into_response();
            }
        }
    } else {
        response
    };
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(DEB_CONTENT_TYPE),
    );
    response
}

/// A proxied or grouped `dists/` file gets the Content-Type Nexus gives its
/// extension (`.xz`, `.lz4`, ...), whatever the upstream sent.
fn index_type(repo: &Resolved, path: &str, mut response: Response) -> Response {
    let rest = path.trim_start_matches('/');
    if repo.kind == NexusType::Hosted || !rest.starts_with("dists/") {
        return response;
    }
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(super::apt_hosted::content_type(rest)),
    );
    response
}

/// Drop what the native proxy fill of `path` caches, once it has landed
/// (the fill runs on its own task): the proxy-cache entry and any asset row
/// already mirrored from it. Shared with helm.
pub(super) fn spawn_drop_cached(state: &SharedState, repo: &Resolved, path: &str) {
    let Some(proxy) = state.proxy_service.clone() else {
        return;
    };
    let db = state.db.clone();
    let repository = repo.repo.clone();
    let path = path.trim_start_matches('/').to_string();
    tokio::spawn(async move {
        for _ in 0..CLEANUP_POLLS {
            if cached(&db, repository.id, &path).await {
                if let Err(e) = proxy.invalidate_cache(&repository, &path).await {
                    tracing::warn!(repo = %repository.key, %path, error = %e, "nexus: invalid proxied file kept in the proxy cache");
                }
                drop_asset(&db, repository.id, &path).await;
                return;
            }
            tokio::time::sleep(CLEANUP_INTERVAL).await;
        }
        drop_asset(&db, repository.id, &path).await;
    });
}

/// Whether the proxy cache of `repository_id` holds a finished `path`.
async fn cached(db: &StorePool, repository_id: uuid::Uuid, path: &str) -> bool {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM proxy_cache_artifacts \
           WHERE repository_id = $1 AND ltrim(path, '/') = $2 \
             AND length(checksum_sha256) = 64)",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// Remove the asset row of `path` (mirrored from the proxy cache).
async fn drop_asset(db: &StorePool, repository_id: uuid::Uuid, path: &str) {
    let removed = arsenal_store::query(
        "DELETE FROM artifacts WHERE repository_id = $1 AND path IN ($2, '/' || $2)",
    )
    .bind(repository_id)
    .bind(path)
    .execute(db)
    .await;
    if let Err(e) = removed {
        tracing::warn!(%repository_id, path, error = %e, "nexus: invalid proxied asset kept");
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deb_file_names_are_name_version_architecture() {
        assert_eq!(
            deb_coordinate("/pool/main/e/ephello/ephello_1.0_all.deb"),
            Some(("ephello".into(), "1.0".into(), "all".into()))
        );
        assert_eq!(
            deb_coordinate("./cuda-x_12.4.1-1_amd64.deb"),
            Some(("cuda-x".into(), "12.4.1-1".into(), "amd64".into()))
        );
        assert_eq!(
            deb_coordinate("/p/libc6_2%3a2.36-9_arm64.deb"),
            Some(("libc6".into(), "2:2.36-9".into(), "arm64".into()))
        );
        assert_eq!(deb_coordinate("/dists/x/Release"), None);
        assert_eq!(deb_coordinate("/pool/odd.deb"), None);
        assert_eq!(deb_coordinate("/pool/a__all.deb"), None);
    }

    #[test]
    fn only_ar_archives_are_packages() {
        assert!(is_ar_archive(b"!<arch>\ndebian-binary"));
        assert!(!is_ar_archive(b"not a deb\n"));
        assert!(!is_ar_archive(b"!<arch"));
        assert!(is_deb("/x_1_all.deb"));
        assert!(!is_deb("/Packages.gz"));
    }
}
