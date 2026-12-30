//! Remotes whose upstream is this instance itself (PLAN-core 1.5).
//!
//! Artifactory lets a remote (and a replication target) point at a
//! repository of the same server: `http://<this host>/artifactory/<key>/`.
//! The fork's SSRF guard hard-blocks loopback upstreams and must keep doing
//! so for real upstreams, so such a remote never goes over the network:
//!
//! - **create/update** ([`route`]): a declared `url` recognised by
//!   [`self_source`] as this instance's own `/artifactory/` base is stored as
//!   the compat `url` (rendered back unchanged), the source key and prefix go
//!   into the private [`FIELD`] of `compat_repo_config.config`, and the
//!   native repository gets the never-contacted [`PLACEHOLDER`] upstream;
//! - **read** ([`before_read`]): a GET/HEAD on such a remote whose cache entry
//!   is missing or stale copies the item from the source repository into the
//!   remote's cache ([`ProxyService::fill_cache_from_local`], the native cache
//!   write) and lets the native read serve it from there, so downloads,
//!   `-cache` storage views and expiry behave like any other remote. An item
//!   the source does not hold answers `404` instead of a fetch.
//!
//! The copy reads the source as the remote's configured upstream user: the
//! stored password must verify and that user must be able to read the source
//! (no credentials: only a public source). A recognised URL can only make the
//! fork fetch *less* (it never reaches the network), so a spoofed `Host`
//! header widens nothing.
//!
//! Limits: only local sources, and the path is taken verbatim (formats whose
//! client API paths differ from storage paths, e.g. `api/npm/<key>/`, keep the
//! config but have nothing to copy until their API is mapped).
//!
//! [`ProxyService::fill_cache_from_local`]: crate::services::proxy_service::ProxyService::fill_cache_from_local

use axum::http::{HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::models::repository::RepositoryVisibility;
use crate::storage::StorageLocation;

use super::auth::ReadCheck;
use super::error::ArtifactoryError;

/// Private key of `compat_repo_config.config` holding the source:
/// `{"key": "<repo>", "prefix": "<path>"}`. Never rendered.
pub const FIELD: &str = "selfUpstream";

/// The native upstream of a self remote. TEST-NET-1 (RFC 5737): passes the
/// SSRF validator, routes nowhere, and is never fetched because every read is
/// answered by [`before_read`] first.
pub const PLACEHOLDER: &str = "http://192.0.2.1/arsenal-self-upstream";

/// Largest item copied into a remote cache in one piece (the native cache
/// write is buffered).
const MAX_COPY_BYTES: i64 = 512 * 1024 * 1024;

/// The repository (and path prefix inside it) a self URL names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfSource {
    pub key: String,
    pub prefix: String,
}

/// `(scheme, host, port, path)` of an absolute http(s) URL without userinfo,
/// query or fragment; host lowercased, path without trailing `/`.
fn origin_and_path(raw: &str) -> Option<(String, String, u16, String)> {
    let u = url::Url::parse(raw.trim()).ok()?;
    if !matches!(u.scheme(), "http" | "https")
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return None;
    }
    Some((
        u.scheme().to_string(),
        u.host_str()?.to_ascii_lowercase(),
        u.port_or_known_default()?,
        u.path().trim_end_matches('/').to_string(),
    ))
}

/// The source of `url` when it lies under one of `own_bases` (this
/// instance's `.../artifactory` bases): same scheme, host and port, the path
/// continuing the base path. `api/<format>/` in front of the key is skipped.
pub fn self_source(own_bases: &[String], url: &str) -> Option<SelfSource> {
    let (scheme, host, port, path) = origin_and_path(url)?;
    let rest = own_bases.iter().find_map(|base| {
        let (bs, bh, bp, bpath) = origin_and_path(base)?;
        if (bs, bh, bp) != (scheme.clone(), host.clone(), port) {
            return None;
        }
        path.strip_prefix(&bpath)?
            .strip_prefix('/')
            .map(str::to_string)
    })?;
    let segments: Vec<String> = rest
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            urlencoding::decode(s)
                .map(|d| d.into_owned())
                .unwrap_or_else(|_| s.to_string())
        })
        .collect();
    let skip = if segments.first().map(String::as_str) == Some("api") {
        2
    } else {
        0
    };
    let mut it = segments.into_iter().skip(skip);
    let key = it.next().filter(|k| k != "api")?;
    Some(SelfSource {
        key,
        prefix: it.collect::<Vec<_>>().join("/"),
    })
}

/// This instance's `.../artifactory` bases: the one the request came in on
/// plus the loopback forms of the bind port.
pub fn own_bases(headers: &HeaderMap, uri: &Uri, bind_address: &str) -> Vec<String> {
    let mut out = vec![super::repos::handlers::artifactory_base(headers, uri)];
    if let Some(port) = bind_address
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
    {
        for host in ["127.0.0.1", "localhost", "[::1]"] {
            out.push(format!("http://{host}:{port}/artifactory"));
        }
    }
    out
}

/// The native upstream for a remote declared with `declared`. For a self
/// URL [`FIELD`] is set in `config` (the pull replication source) and the
/// native upstream is:
/// - `upstream` itself when the outbound client serves it in process
///   ([`formats::selfupstream::is_self_url`]): every read then goes through
///   the application router like a network fetch, so derived files
///   (`.sha1`, `maven-metadata.xml`), client APIs and the smart-remote
///   behaviour of `formats::smart` apply (REQ-AF-FORMATS-JVM-008/021/023,
///   OS-020, OS-023, LANG-060);
/// - else the [`PLACEHOLDER`], answered by the cache copy of [`before_read`].
///
/// Any other URL: `upstream` unchanged (and [`FIELD`] removed).
///
/// [`formats::selfupstream::is_self_url`]: crate::compat::formats::selfupstream::is_self_url
pub fn route(
    config: &mut Map<String, Value>,
    own_bases: &[String],
    declared: &str,
    upstream: String,
) -> String {
    match self_source(own_bases, declared) {
        Some(s) => {
            config.insert(FIELD.into(), json!({"key": s.key, "prefix": s.prefix}));
            if crate::compat::formats::selfupstream::is_self_url(&upstream) {
                upstream
            } else {
                PLACEHOLDER.to_string()
            }
        }
        None => {
            config.remove(FIELD);
            upstream
        }
    }
}

/// The stored source of a remote's config document.
pub fn stored_source(config: &Value) -> Option<SelfSource> {
    let s = config.get(FIELD)?;
    Some(SelfSource {
        key: s.get("key")?.as_str()?.to_string(),
        prefix: s
            .get("prefix")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

/// The source path of `path` read through a remote with `prefix`.
pub fn source_path(prefix: &str, path: &str) -> String {
    let prefix = prefix.trim_matches('/');
    let path = path.trim_matches('/');
    match (prefix.is_empty(), path.is_empty()) {
        (true, _) => path.to_string(),
        (false, true) => prefix.to_string(),
        (false, false) => format!("{prefix}/{path}"),
    }
}

/// The read rule of [`super::auth::read_check`] for the principal the copy
/// runs as: `Some(is_admin)` for a verified user, `None` for no credentials.
pub fn source_check(principal: Option<bool>, visibility: RepositoryVisibility) -> ReadCheck {
    match principal {
        None if visibility == RepositoryVisibility::Public => ReadCheck::Admit,
        None => ReadCheck::Refuse,
        Some(true) => ReadCheck::Admit,
        Some(false) if visibility == RepositoryVisibility::Private => ReadCheck::NeedsRead,
        Some(false) => ReadCheck::Admit,
    }
}

// ------------------------------------------------------------- runtime ----

#[derive(arsenal_store::FromRow)]
struct Source {
    repo_id: Uuid,
    visibility: RepositoryVisibility,
    storage_key: String,
    size_bytes: i64,
    content_type: Option<String>,
    updated_at: chrono::DateTime<chrono::Utc>,
    backend: String,
    storage_path: String,
}

async fn load_source(state: &SharedState, key: &str, path: &str) -> Option<Source> {
    arsenal_store::query_as(
        "SELECT r.id AS repo_id, r.visibility, a.storage_key, a.size_bytes, a.content_type, \
                a.updated_at, r.storage_backend AS backend, r.storage_path \
         FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         WHERE r.key = $1 AND r.repo_type = 'local' AND a.path = $2 AND a.is_deleted = false",
    )
    .bind(key)
    .bind(path)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| tracing::warn!(error = %e, "self upstream: source lookup failed"))
    .ok()
    .flatten()
}

/// Whether the remote's configured upstream user may read the source.
async fn may_read(state: &SharedState, remote_id: Uuid, src: &Source) -> bool {
    use crate::services::upstream_auth::{load_upstream_auth, UpstreamAuthType};
    let principal = match load_upstream_auth(&state.db, remote_id).await {
        Ok(None) => None,
        Ok(Some(UpstreamAuthType::Basic { username, password })) => {
            let row: Option<(Uuid, bool, Option<String>)> = arsenal_store::query_as(
                "SELECT id, is_admin, password_hash FROM users \
                 WHERE username = $1 AND is_active = true",
            )
            .bind(&username)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
            let Some((id, is_admin, Some(hash))) = row else {
                return false;
            };
            let verified =
                crate::services::auth_service::AuthService::verify_password(&password, &hash)
                    .await
                    .unwrap_or(false);
            if !verified {
                return false;
            }
            Some((id, is_admin))
        }
        Ok(Some(_)) | Err(_) => return false,
    };
    match source_check(principal.map(|(_, a)| a), src.visibility) {
        ReadCheck::Admit => true,
        ReadCheck::Refuse => false,
        ReadCheck::NeedsRead => {
            let Some((user_id, _)) = principal else {
                return false;
            };
            state
                .create_repository_service()
                .user_can_access_repo(
                    src.repo_id,
                    user_id,
                    crate::services::repository_service::RepoAccess::READ,
                )
                .await
                .unwrap_or(false)
        }
    }
}

/// What a read through a remote must do.
#[derive(Debug, PartialEq, Eq)]
pub enum Prepared {
    /// Not a self remote, or the cache can answer: forward as usual.
    Forward,
    /// The source holds no readable item there: `404`.
    Missing,
}

/// Make sure the cache of the self remote `remote_key` holds `path`, copying
/// it from the source when missing or stale.
pub async fn prepare(state: &SharedState, remote_key: &str, path: &str) -> Prepared {
    let path = path.trim_matches('/');
    if path.is_empty() {
        return Prepared::Forward;
    }
    let Some(proxy) = state.proxy_service.as_deref() else {
        return Prepared::Forward;
    };
    let row: Option<(Uuid, Value)> = arsenal_store::query_as(
        "SELECT r.id, c.config FROM repositories r \
         JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = $1 AND r.repo_type = 'remote'",
    )
    .bind(remote_key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some((remote_id, source)) = row.and_then(|(id, c)| Some((id, stored_source(&c)?))) else {
        return Prepared::Forward;
    };
    if proxy.is_cache_fresh(remote_key, path).await {
        return Prepared::Forward;
    }
    let Some(src) = load_source(state, &source.key, &source_path(&source.prefix, path)).await
    else {
        return Prepared::Missing;
    };
    if src.size_bytes > MAX_COPY_BYTES || !may_read(state, remote_id, &src).await {
        return Prepared::Missing;
    }
    let body: Option<Bytes> = async {
        let storage = state
            .storage_registry
            .backend_for(&StorageLocation {
                backend: src.backend.clone(),
                path: src.storage_path.clone(),
            })
            .ok()?;
        storage.get(&src.storage_key).await.ok()
    }
    .await;
    let Some(body) = body else {
        tracing::warn!(
            remote = remote_key,
            path,
            "self upstream: source body unreadable"
        );
        return Prepared::Missing;
    };
    let Ok(remote) = state
        .create_repository_service()
        .get_by_key(remote_key)
        .await
    else {
        return Prepared::Forward;
    };
    let last_modified = Some(
        src.updated_at
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string(),
    );
    if let Err(e) = proxy
        .fill_cache_from_local(&remote, path, &body, src.content_type, last_modified)
        .await
    {
        tracing::warn!(remote = remote_key, path, error = %e, "self upstream: cache fill failed");
        return Prepared::Missing;
    }
    Prepared::Forward
}

/// The content hook: on a GET/HEAD of a remote, fill its cache from a self
/// source first; `Some` is the `404` for an item the source lacks.
pub async fn before_read(
    state: &SharedState,
    method: &Method,
    repo_type: Option<&str>,
    key: &str,
    path: &str,
) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) || repo_type != Some("remote") {
        return None;
    }
    // Only a remote on the never-contacted placeholder needs the copy; one
    // whose upstream is served in process reads through the proxy ([`route`]).
    let upstream: Option<Option<String>> =
        arsenal_store::query_scalar("SELECT upstream_url FROM repositories WHERE key = $1")
            .bind(key)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    if upstream.flatten().as_deref() != Some(PLACEHOLDER) {
        return None;
    }
    match prepare(state, key, path).await {
        Prepared::Forward => None,
        Prepared::Missing => Some(
            ArtifactoryError::not_found(format!(
                "Could not find resource '{}' in remote '{key}'",
                path.trim_matches('/')
            ))
            .into_response(),
        ),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn bases() -> Vec<String> {
        vec!["http://127.0.0.1:8480/artifactory".into()]
    }

    fn src(key: &str, prefix: &str) -> Option<SelfSource> {
        Some(SelfSource {
            key: key.into(),
            prefix: prefix.into(),
        })
    }

    #[test]
    fn recognises_own_base_with_and_without_trailing_slash() {
        let b = bases();
        assert_eq!(
            self_source(&b, "http://127.0.0.1:8480/artifactory/src/"),
            src("src", "")
        );
        assert_eq!(
            self_source(&b, "http://127.0.0.1:8480/artifactory/src"),
            src("src", "")
        );
        assert_eq!(
            self_source(&b, "http://127.0.0.1:8480/artifactory/src/a/b/"),
            src("src", "a/b")
        );
        assert_eq!(
            self_source(&b, "HTTP://127.0.0.1:8480/artifactory/my%20repo/x"),
            src("my repo", "x")
        );
    }

    #[test]
    fn format_api_prefix_is_skipped() {
        let b = bases();
        assert_eq!(
            self_source(&b, "http://127.0.0.1:8480/artifactory/api/npm/s/"),
            src("s", "")
        );
        assert_eq!(
            self_source(&b, "http://127.0.0.1:8480/artifactory/api/npm/"),
            None
        );
    }

    #[test]
    fn other_origins_paths_and_userinfo_are_not_self() {
        let b = bases();
        for url in [
            "http://10.0.0.1:8480/artifactory/src/",
            "http://127.0.0.1:8481/artifactory/src/",
            "https://127.0.0.1:8480/artifactory/src/",
            "http://127.0.0.1:8480/other/src/",
            "http://127.0.0.1:8480/artifactoryx/src/",
            "http://127.0.0.1:8480/artifactory/",
            "http://127.0.0.1:8480/artifactory",
            "http://u:p@127.0.0.1:8480/artifactory/src/",
            "http://127.0.0.1:8480/artifactory/src/?q=1",
            "ftp://127.0.0.1:8480/artifactory/src/",
            "not a url",
        ] {
            assert_eq!(self_source(&b, url), None, "{url}");
        }
    }

    #[test]
    fn own_bases_add_loopback_forms_of_the_bind_port() {
        let mut h = HeaderMap::new();
        h.insert("host", "repo.example:443".parse().unwrap());
        let uri: Uri = "/artifactory/api/repositories/x".parse().unwrap();
        let b = own_bases(&h, &uri, "0.0.0.0:8480");
        assert!(b.contains(&"http://localhost:8480/artifactory".to_string()));
        assert!(b.contains(&"http://[::1]:8480/artifactory".to_string()));
        assert_eq!(
            self_source(&b, "http://localhost:8480/artifactory/k/"),
            src("k", "")
        );
        assert_eq!(own_bases(&h, &uri, "nonsense").len(), 1);
    }

    #[test]
    fn route_sets_and_clears_the_private_field() {
        let mut c = Map::new();
        let up = route(
            &mut c,
            &bases(),
            "http://127.0.0.1:8480/artifactory/s/p/",
            "x".into(),
        );
        assert_eq!(up, PLACEHOLDER);
        assert_eq!(stored_source(&Value::Object(c.clone())), src("s", "p"));
        crate::api::validation::validate_outbound_url(&up, "Upstream URL")
            .expect("the placeholder passes the SSRF validator");
        let up = route(
            &mut c,
            &bases(),
            "https://repo1.example/",
            "https://u/".into(),
        );
        assert_eq!(up, "https://u/");
        assert!(!c.contains_key(FIELD));
        assert_eq!(stored_source(&json!({})), None);
    }

    #[test]
    fn source_paths_join_prefix_and_path() {
        assert_eq!(source_path("", "/a/b"), "a/b");
        assert_eq!(source_path("p/", "a"), "p/a");
        assert_eq!(source_path("/p", ""), "p");
    }

    #[test]
    fn copies_read_as_the_configured_user() {
        use RepositoryVisibility as V;
        assert_eq!(source_check(None, V::Public), ReadCheck::Admit);
        assert_eq!(source_check(None, V::Private), ReadCheck::Refuse);
        assert_eq!(source_check(Some(true), V::Private), ReadCheck::Admit);
        assert_eq!(source_check(Some(false), V::Private), ReadCheck::NeedsRead);
        assert_eq!(source_check(Some(false), V::Public), ReadCheck::Admit);
    }
}
