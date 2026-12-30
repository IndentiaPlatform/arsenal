//! The Artifactory storage API (PLAN 1.5): `/artifactory/api/storage/<repo>/<path>`.
//!
//! One URL, multiplexed by query key (DEEP-REST-009):
//!
//! - no recognised key: file info (checksums, `downloadUri`, `remoteUrl` for a
//!   remote cache entry) or folder info with its `children`
//!   (REQ-REPOS-028, REQ-MAVEN-020, REQ-PROXY-022);
//! - `GET ?properties[=k1,k2]`: the item's properties, `404` when none match
//!   (REQ-CLI-024);
//! - `PUT ?properties=k=v1,v2;k2=v`: set (replace) keys, recursively on a
//!   folder unless `recursive=0` (REQ-CLI-023);
//! - `DELETE ?properties=k1,k2`: remove keys, absent ones ignored (REQ-CLI-025).
//!
//! Hosted items come from `artifacts`; remote cache entries (`<remote>-cache`
//! or the remote's own key) from the proxy cache sidecars, which have no
//! `artifacts` row. Properties live in `compat_properties` (migration 402).

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    extract::{OriginalUri, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

use super::auth::CompatUser;
use super::content::deploy::{self, Item, Properties};
use super::content::rewrite::cache_base;
use super::error::ArtifactoryError;
use super::npm;
use super::oci_storage;
use super::pypi;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

const PREFIX: &str = "/artifactory/api/storage/";

/// Upper bound of the paths one folder listing or recursive property update
/// reads.
const TREE_CAP: i64 = 100_000;

/// The storage routes, mounted by [`super::router`] behind the compat auth.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .merge(super::storage_ext::push::routes())
        .merge(super::storage_ext::metadata::routes())
        .merge(super::storage_ext::trash::routes())
        .merge(super::storage_ext::archive::routes())
        .merge(super::storage_ext::checksum::routes())
        .merge(super::storage_ext::summary::routes())
        .merge(super::storage_ext::misc::routes())
        .merge(super::storage_ext::migrations::routes())
        .merge(super::storage_ext::tree::routes())
        .route(
            "/artifactory/api/storage/{*rest}",
            get(handle).put(handle).delete(handle),
        )
}

// ------------------------------------------------------------ pure parts ----

/// `<repo>/<path>` of a storage URL: the decoded key and the decoded
/// repository path without leading or trailing slash.
pub fn split_target(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim_start_matches('/');
    let (key, rest) = raw.split_once('/').unwrap_or((raw, ""));
    if key.is_empty() {
        return None;
    }
    let path = rest
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .map(decode)
        .collect::<Vec<_>>();
    if path.iter().any(|s| s == "..") {
        return None;
    }
    Some((decode(key), path.join("/")))
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

/// The query parameters, raw values kept (`None` for a bare key such as
/// `?properties`). Keys are decoded.
pub fn parse_query(query: Option<&str>) -> Vec<(String, Option<String>)> {
    query
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (decode(&k.replace('+', " ")), Some(v.to_string())),
            None => (decode(&p.replace('+', " ")), None),
        })
        .collect()
}

fn param<'a>(q: &'a [(String, Option<String>)], name: &str) -> Option<Option<&'a str>> {
    q.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_deref())
}

/// `recursive` defaults to on, as in Artifactory; `0`/`false` turns it off.
pub fn recursive(q: &[(String, Option<String>)]) -> bool {
    !matches!(
        param(q, "recursive").flatten().map(str::trim),
        Some("0") | Some("false")
    )
}

/// The `k=v1,v2;k2=v` value of a property PUT. Keys and values are
/// percent-decoded after splitting, so an encoded `,` or `;` stays part of a
/// value. A value the client encoded as a whole (`k%3Dv`) is decoded first.
pub fn parse_set(raw: &str) -> Result<Properties, String> {
    let raw = if !raw.contains('=') && decode(raw).contains('=') {
        decode(raw)
    } else {
        raw.to_string()
    };
    let mut props: Properties = Vec::new();
    for pair in raw.split(';').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode(&k.replace('+', " ")).trim().to_string();
        if key.is_empty() {
            return Err(format!("Invalid property '{}': empty key", decode(pair)));
        }
        let values: Vec<String> = v.split(',').map(|v| decode(&v.replace('+', " "))).collect();
        match props.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, vs)) => {
                for v in values {
                    if !vs.contains(&v) {
                        vs.push(v);
                    }
                }
            }
            None => props.push((key, dedup(values))),
        }
    }
    if props.is_empty() {
        return Err("No properties were specified".into());
    }
    Ok(props)
}

fn dedup(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(values.len());
    for v in values {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// The key list of `?properties=k1,k2` (GET filter, DELETE). Empty for a
/// bare `?properties`.
pub fn parse_keys(raw: Option<&str>) -> Vec<String> {
    let raw = raw.unwrap_or_default();
    let raw = if raw.contains(',') {
        raw.to_string()
    } else {
        decode(raw)
    };
    raw.split(',')
        .map(|k| decode(&k.replace('+', " ")).trim().to_string())
        .filter(|k| !k.is_empty())
        .collect()
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// `<base>/api/storage/<key>[/<path>]`.
pub fn storage_uri(base: &str, key: &str, path: &str) -> String {
    if path.is_empty() {
        format!("{base}/api/storage/{key}")
    } else {
        format!("{base}/api/storage/{key}/{}", encode_path(path))
    }
}

/// The immediate children of `folder` among `paths` (repository-relative,
/// no leading slash), as `(name, is_folder)` sorted by name, folders and
/// files of the same name collapsed to the folder.
pub fn children_of<'a, I>(folder: &str, paths: I) -> Vec<(String, bool)>
where
    I: IntoIterator<Item = &'a str>,
{
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let mut out: BTreeMap<String, bool> = BTreeMap::new();
    for p in paths {
        let Some(rest) = p.strip_prefix(&prefix) else {
            continue;
        };
        let rest = rest.trim_start_matches('/');
        if rest.is_empty() {
            continue;
        }
        match rest.split_once('/') {
            Some((name, _)) => {
                out.insert(name.to_string(), true);
            }
            None => {
                out.entry(rest.to_string()).or_insert(false);
            }
        }
    }
    out.into_iter().collect()
}

/// File info: the item-created body plus the storage-only fields.
pub fn file_info(base: &str, key: &str, item: &Item, remote_url: Option<String>) -> Value {
    let mut body = deploy::created_body(base, key, item);
    let ts = body["created"].clone();
    let by = body["createdBy"].clone();
    if let Some(obj) = body.as_object_mut() {
        obj.insert("lastModified".into(), ts.clone());
        obj.insert("lastUpdated".into(), ts);
        obj.insert("modifiedBy".into(), by);
        if let Some(url) = remote_url {
            obj.insert("remoteUrl".into(), Value::String(url));
        }
    }
    body
}

/// Folder info with its children.
pub fn folder_info(
    base: &str,
    key: &str,
    path: &str,
    created: chrono::DateTime<chrono::Utc>,
    children: &[(String, bool)],
) -> Value {
    let ts = created.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    json!({
        "repo": key,
        "path": format!("/{path}"),
        "created": ts,
        "lastModified": ts,
        "lastUpdated": ts,
        "children": children
            .iter()
            .map(|(name, folder)| json!({"uri": format!("/{name}"), "folder": folder}))
            .collect::<Vec<_>>(),
        "uri": storage_uri(base, key, path),
    })
}

/// One entry of a file list (`?list`): the path relative to the listed
/// folder, and `Some(item)` for a file whose metadata is known.
pub struct ListEntry {
    pub rel: String,
    pub folder: bool,
    pub item: Option<Item>,
}

/// The entries `?list` reports below `folder` among `paths`
/// (repository-relative): files, plus their parent folders when
/// `list_folders`; only the immediate level unless `deep`. Sorted by path.
pub fn list_paths<'a, I>(
    folder: &str,
    paths: I,
    deep: bool,
    list_folders: bool,
) -> Vec<(String, bool)>
where
    I: IntoIterator<Item = &'a str>,
{
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let mut out: BTreeMap<String, bool> = BTreeMap::new();
    for p in paths {
        let Some(rest) = p.strip_prefix(&prefix) else {
            continue;
        };
        let rest = rest.trim_matches('/');
        if rest.is_empty() {
            continue;
        }
        let mut dirs: Vec<&str> = rest.match_indices('/').map(|(i, _)| &rest[..i]).collect();
        if !deep {
            dirs.truncate(1);
        }
        if list_folders {
            for d in &dirs {
                out.insert((*d).to_string(), true);
            }
        }
        if deep || !rest.contains('/') {
            out.entry(rest.to_string()).or_insert(false);
        }
    }
    out.into_iter().collect()
}

/// The file-list body (`?list`, DEEP-REST-009): `{uri, created, files}`,
/// each entry with a `/`-rooted `uri` relative to the listed folder.
pub fn file_list_body(
    base: &str,
    key: &str,
    path: &str,
    created: chrono::DateTime<chrono::Utc>,
    entries: &[ListEntry],
) -> Value {
    let ts =
        |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let files: Vec<Value> = entries
        .iter()
        .map(|e| {
            let uri = format!("/{}", e.rel);
            match (&e.item, e.folder) {
                (Some(i), false) => json!({
                    "uri": uri,
                    "size": i.size,
                    "lastModified": ts(i.created),
                    "folder": false,
                    "sha1": i.sha1,
                    "sha2": i.sha256,
                    "mdTimestamps": {},
                }),
                (_, folder) => json!({
                    "uri": uri,
                    "size": if folder { -1 } else { 0 },
                    "lastModified": ts(created),
                    "folder": folder,
                }),
            }
        })
        .collect();
    json!({
        "uri": storage_uri(base, key, path),
        "created": ts(created),
        "files": files,
    })
}

/// `{properties, uri}`; `None` when no key survives the filter.
pub fn properties_body(
    base: &str,
    key: &str,
    path: &str,
    props: BTreeMap<String, Vec<String>>,
    only: &[String],
) -> Option<Value> {
    let selected: Map<String, Value> = props
        .into_iter()
        .filter(|(k, _)| only.is_empty() || only.contains(k))
        .map(|(k, v)| (k, json!(v)))
        .collect();
    (!selected.is_empty()).then(|| {
        json!({
            "properties": selected,
            "uri": storage_uri(base, key, path),
        })
    })
}

// ----------------------------------------------------------- resolution ----

/// The repository a storage URL addresses.
pub(super) struct Target {
    /// The key as the caller wrote it (`<remote>-cache` included).
    pub(super) key: String,
    pub(super) repo_id: Uuid,
    /// A virtual repository: reads go to the member holding the path,
    /// property writes are refused (REQ-AF-STORAGE-012).
    pub(super) virtual_repo: bool,
    /// Set when the key addresses a remote's cache.
    remote: Option<Remote>,
    /// The repository speaks npm: paths use the Artifactory npm layout
    /// ([`super::npm`]).
    npm: bool,
    /// The repository speaks PyPI: files get derived `pypi.*` properties.
    pypi: bool,
    /// A container repository: its tree is the synthetic image layout of
    /// [`super::oci_storage`] (REQ-OCI-038). For a remote this is its cache
    /// (`<remote>-cache/<image>/<tag>/`, REQ-PROXY-017), built from the
    /// `oci_tags` rows a pull through the remote writes.
    oci: bool,
}

struct Remote {
    key: String,
    upstream: Option<String>,
}

/// What a path names.
pub(super) enum Node {
    File(Item, Option<String>),
    Folder(chrono::DateTime<chrono::Utc>, Vec<(String, bool)>),
}

pub(super) async fn resolve(
    state: &SharedState,
    user: &AuthExtension,
    key: &str,
) -> ApiResult<Target> {
    let not_found = || ArtifactoryError::not_found(format!("Repository {key} does not exist"));
    type Row = (Uuid, String, Option<String>, String);
    let lookup = |k: String| async move {
        arsenal_store::query_as::<_, Row>(
            "SELECT id, repo_type::text, upstream_url, format::text FROM repositories \
             WHERE key = $1 AND key NOT LIKE '~deleting~%'",
        )
        .bind(k)
        .fetch_optional(&state.db)
        .await
        .map_err(db_err)
    };
    let (repo_id, rtype, upstream, format, remote_key) = match lookup(key.to_string()).await? {
        Some((id, t, u, f)) => (id, t, u, f, key.to_string()),
        None => {
            let base = cache_base(key).ok_or_else(not_found)?;
            match lookup(base.to_string()).await? {
                Some((id, t, u, f)) if t == "remote" => (id, t, u, f, base.to_string()),
                _ => return Err(not_found()),
            }
        }
    };
    if !super::auth::may_access_repo(state, user, repo_id, "read").await? {
        return Err(not_found());
    }
    Ok(Target {
        key: key.to_string(),
        repo_id,
        remote: (rtype == "remote").then_some(Remote {
            key: remote_key,
            upstream,
        }),
        virtual_repo: rtype == "virtual",
        npm: npm::is_npm(&format),
        pypi: pypi::is_pypi(&format),
        oci: oci_storage::is_container_format(&format),
    })
}

/// Setting or deleting properties needs the `annotate` action
/// (REQ-SECURITY-030); `manage` (the fork's `admin`) implies it.
/// A property change needs the `write:artifacts` token scope on the
/// repository (token scope binds ahead of every entitlement) and then the
/// native `annotate` permission.
pub(super) async fn require_annotate(
    state: &SharedState,
    user: &AuthExtension,
    t: &Target,
) -> ApiResult<()> {
    if !super::auth::token_allows(user, "write:artifacts", Some(t.repo_id)) {
        return Err(ArtifactoryError::forbidden(format!(
            "The presented token may not change properties of repository '{}'",
            t.key
        )));
    }
    if super::auth::may_access_repo(state, user, t.repo_id, "annotate").await? {
        Ok(())
    } else {
        Err(ArtifactoryError::forbidden(format!(
            "You do not have permission to annotate items of repository '{}'",
            t.key
        )))
    }
}

pub(super) fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    crate::error::AppError::Database(e.to_string()).into()
}

/// Live paths of the hosted repository under `folder` (all when empty).
/// npm tarballs are reported at their Artifactory path, so an npm folder is
/// read from its package root and filtered after the translation.
async fn hosted_paths(state: &SharedState, t: &Target, folder: &str) -> ApiResult<Vec<String>> {
    let prefix = |f: &str| {
        if f.is_empty() {
            String::new()
        } else {
            format!("{f}/")
        }
    };
    if t.oci {
        return Ok(oci_storage::files(state, t.repo_id, folder)
            .await
            .into_keys()
            .collect());
    }
    let query_folder = if t.npm {
        npm_package_root(folder)
    } else {
        folder
    };
    let paths: Vec<String> = arsenal_store::query_scalar(
        "SELECT path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
         AND starts_with(path, $2) ORDER BY path LIMIT $3",
    )
    .bind(t.repo_id)
    .bind(prefix(query_folder))
    .bind(TREE_CAP)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    if !t.npm {
        return Ok(paths);
    }
    let want = prefix(folder);
    let mut out: Vec<String> = paths
        .iter()
        .map(|p| npm::artifactory_from_stored(p))
        .filter(|p| p.starts_with(&want))
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// The package folder (`name` or `@scope/name`) an npm repository path lies
/// in; the whole path when it is shallower than that.
fn npm_package_root(folder: &str) -> &str {
    let depth = if folder.starts_with('@') { 2 } else { 1 };
    match folder.match_indices('/').nth(depth - 1) {
        Some((i, _)) => &folder[..i],
        None => folder,
    }
}

/// The remote whose proxy cache sidecars hold the tree, unless the tree is
/// the container layout (a docker remote's cache lives in the registry
/// tables, not in path-keyed sidecars).
fn proxy_cached(t: &Target) -> Option<&Remote> {
    t.remote.as_ref().filter(|_| !t.oci)
}

async fn cached_paths(state: &SharedState, t: &Target, remote: &Remote) -> Vec<String> {
    let paths = match state.proxy_service.as_ref() {
        Some(proxy) => proxy.list_cached_paths(&remote.key).await,
        None => Vec::new(),
    };
    if t.npm {
        paths.iter().map(|p| npm::artifactory_path(p)).collect()
    } else {
        paths
    }
}

/// Largest cached body whose SHA-1/MD5 the storage API computes on demand.
/// The proxy cache sidecar only records SHA-256; Artifactory reports all
/// three for a cache entry (REQ-MAVEN-025). Bigger bodies report `null`
/// rather than loading them into memory.
const CACHE_DIGEST_MAX: i64 = 64 * 1024 * 1024;

/// Hashes in flight at once for [`cached_digests`] (R26, review item 23).
const DIGEST_CONCURRENCY: usize = 2;
/// How long a storage-info read waits for a hashing slot before it reports
/// `null` digests instead.
const DIGEST_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
/// Remembered SHA-1/MD5 pairs, by SHA-256 (the content they describe).
const DIGEST_CACHE_CAP: usize = 4096;

static DIGEST_PERMITS: once_cell::sync::Lazy<tokio::sync::Semaphore> =
    once_cell::sync::Lazy::new(|| tokio::sync::Semaphore::new(DIGEST_CONCURRENCY));
static DIGEST_CACHE: once_cell::sync::Lazy<
    std::sync::Mutex<std::collections::HashMap<String, (String, String)>>,
> = once_cell::sync::Lazy::new(Default::default);

/// SHA-1, MD5 and SHA-256 computed chunk by chunk.
#[derive(Default)]
struct Digests {
    sha1: sha1::Sha1,
    md5: md5::Md5,
    sha256: sha2::Sha256,
}

impl Digests {
    fn update(&mut self, chunk: &[u8]) {
        use md5::Digest as _;
        self.sha1.update(chunk);
        self.md5.update(chunk);
        self.sha256.update(chunk);
    }

    /// `(sha1, md5, sha256)`, lowercase hex.
    fn finish(self) -> (String, String, String) {
        use md5::Digest as _;
        (
            hex::encode(self.sha1.finalize()),
            hex::encode(self.md5.finalize()),
            hex::encode(self.sha256.finalize()),
        )
    }
}

/// SHA-1 and MD5 (lowercase hex) of `bytes`.
#[cfg(test)]
fn sha1_md5(bytes: &[u8]) -> (String, String) {
    let mut d = Digests::default();
    d.update(bytes);
    let (sha1, md5, _) = d.finish();
    (sha1, md5)
}

fn remembered_digests(sha256: &str) -> Option<(String, String)> {
    DIGEST_CACHE.lock().ok()?.get(sha256).cloned()
}

fn remember_digests(sha256: String, pair: (String, String)) {
    if let Ok(mut cache) = DIGEST_CACHE.lock() {
        if cache.len() >= DIGEST_CACHE_CAP {
            cache.clear();
        }
        cache.insert(sha256, pair);
    }
}

/// Hash a cached body as it streams in; the pair only when the streamed
/// SHA-256 is the one the sidecar records (`sha256`, lowercase hex).
async fn stream_digests(
    mut body: futures::stream::BoxStream<'static, crate::error::Result<bytes::Bytes>>,
    sha256: &str,
) -> Option<(String, String)> {
    use futures::StreamExt as _;
    let mut d = Digests::default();
    while let Some(chunk) = body.next().await {
        d.update(&chunk.ok()?);
    }
    let (sha1, md5, actual) = d.finish();
    actual.eq_ignore_ascii_case(sha256).then_some((sha1, md5))
}

/// SHA-1/MD5 of a remote's cached body, when small enough and stored
/// uncoded; `(None, None)` otherwise. The body is streamed, never buffered,
/// at most [`DIGEST_CONCURRENCY`] bodies are hashed at once, and a result is
/// remembered by the body's SHA-256 (R26).
async fn cached_digests(
    proxy: &crate::services::proxy_service::ProxyService,
    remote_key: &str,
    path: &str,
    size: i64,
    sha256: Option<&str>,
) -> (Option<String>, Option<String>) {
    if size > CACHE_DIGEST_MAX {
        return (None, None);
    }
    if let Some((sha1, md5)) = sha256.and_then(remembered_digests) {
        return (Some(sha1), Some(md5));
    }
    let Ok(Ok(_permit)) = tokio::time::timeout(DIGEST_WAIT, DIGEST_PERMITS.acquire()).await else {
        return (None, None);
    };
    let Ok(Some((meta, body))) = proxy
        .cached_body_stream_ignoring_expiry(remote_key, path)
        .await
    else {
        return (None, None);
    };
    if meta.content_encoding.is_some() || meta.size_bytes > CACHE_DIGEST_MAX {
        return (None, None);
    }
    let want = meta.checksum_sha256.trim().to_ascii_lowercase();
    match stream_digests(body, &want).await {
        Some(pair) => {
            remember_digests(want, pair.clone());
            (Some(pair.0), Some(pair.1))
        }
        None => (None, None),
    }
}

pub(super) async fn find_node(
    state: &SharedState,
    t: &Target,
    path: &str,
) -> ApiResult<Option<Node>> {
    if let Some(remote) = proxy_cached(t) {
        let proxy = state.proxy_service.as_ref();
        if !path.is_empty() {
            if let Some(proxy) = proxy {
                let cache_path = if t.npm {
                    npm::client_path(path)
                } else {
                    path.to_string()
                };
                if let Some(e) = proxy
                    .load_cached_entries(&remote.key, std::slice::from_ref(&cache_path))
                    .await
                    .pop()
                {
                    let (sha1, md5) = cached_digests(
                        proxy,
                        &remote.key,
                        &cache_path,
                        e.size_bytes,
                        Some(&e.checksum_sha256),
                    )
                    .await;
                    let item = Item {
                        path: path.to_string(),
                        size: e.size_bytes,
                        sha1,
                        md5,
                        sha256: e.checksum_sha256,
                        mime_type: e.content_type,
                        created: e.cached_at,
                        created_by: None,
                    };
                    let url = remote.upstream.as_deref().map(|u| {
                        format!("{}/{}", u.trim_end_matches('/'), encode_path(&cache_path))
                    });
                    return Ok(Some(Node::File(item, url)));
                }
            }
        }
        let paths = cached_paths(state, t, remote).await;
        let children = children_of(path, paths.iter().map(String::as_str));
        if children.is_empty() && !path.is_empty() {
            return Ok(None);
        }
        return Ok(Some(Node::Folder(chrono::Utc::now(), children)));
    }
    // Only a manifest or blob name can be a file of the container tree; for a
    // folder, synthesising the files below it would read every manifest.
    if t.oci && oci_storage::may_be_file(path) {
        if let Some(item) = oci_storage::files(state, t.repo_id, path)
            .await
            .remove(path)
        {
            return Ok(Some(Node::File(item, None)));
        }
    }
    // Above the tag folders the children come from image names and tags.
    let oci_children = if t.oci {
        oci_storage::folder_children(state, t.repo_id, path).await
    } else {
        None
    };
    if oci_children.is_none() && !path.is_empty() {
        let candidates = if t.npm {
            npm::stored_candidates(path)
        } else {
            vec![path.to_string()]
        };
        for candidate in candidates {
            if let Some(mut item) = deploy::find_item(state, &t.key, &candidate).await {
                item.path = path.to_string();
                return Ok(Some(Node::File(item, None)));
            }
        }
    }
    let children = match oci_children {
        Some(children) => children,
        None => {
            let paths = hosted_paths(state, t, path).await?;
            if paths.is_empty() && !path.is_empty() {
                return Ok(None);
            }
            children_of(path, paths.iter().map(String::as_str))
        }
    };
    let created: Option<chrono::DateTime<chrono::Utc>> = if path.is_empty() {
        arsenal_store::query_scalar("SELECT created_at FROM repositories WHERE id = $1")
            .bind(t.repo_id)
            .fetch_optional(&state.db)
            .await
            .map_err(db_err)?
    } else if t.oci {
        // Container manifests are stored at `v2/<image>/manifests/<ref>`, so
        // no artifact path lies under a tree folder.
        None
    } else {
        arsenal_store::query_scalar(
            "SELECT min(created_at) FROM artifacts WHERE repository_id = $1 \
             AND is_deleted = false AND starts_with(path, $2)",
        )
        .bind(t.repo_id)
        .bind(format!("{path}/"))
        .fetch_one(&state.db)
        .await
        .map_err(db_err)?
    };
    Ok(Some(Node::Folder(
        created.unwrap_or_else(chrono::Utc::now),
        children,
    )))
}

/// File metadata of the listed `files` (repository-relative), by path: the
/// proxy cache sidecars for a remote, `artifacts` rows otherwise.
async fn list_items(state: &SharedState, t: &Target, files: &[String]) -> BTreeMap<String, Item> {
    let mut out = BTreeMap::new();
    if files.is_empty() {
        return out;
    }
    if let Some(remote) = &t.remote {
        let Some(proxy) = state.proxy_service.as_ref() else {
            return out;
        };
        let cache_paths: Vec<String> = files
            .iter()
            .map(|p| {
                if t.npm {
                    npm::client_path(p)
                } else {
                    p.clone()
                }
            })
            .collect();
        let by_cache: BTreeMap<&str, &String> = cache_paths
            .iter()
            .map(String::as_str)
            .zip(files.iter())
            .collect();
        for e in proxy.load_cached_entries(&remote.key, &cache_paths).await {
            if let Some(path) = by_cache.get(e.path.as_str()) {
                out.insert(
                    (*path).clone(),
                    Item {
                        path: (*path).clone(),
                        size: e.size_bytes,
                        sha1: None,
                        md5: None,
                        sha256: e.checksum_sha256,
                        mime_type: e.content_type,
                        created: e.cached_at,
                        created_by: None,
                    },
                );
            }
        }
        return out;
    }
    let mut stored: BTreeMap<String, String> = BTreeMap::new();
    for f in files {
        let candidates = if t.npm {
            npm::stored_candidates(f)
        } else {
            vec![f.clone()]
        };
        for c in candidates {
            stored.entry(c).or_insert_with(|| f.clone());
        }
    }
    let keys: Vec<String> = stored.keys().cloned().collect();
    type Row = (
        String,
        i64,
        Option<String>,
        Option<String>,
        String,
        String,
        chrono::DateTime<chrono::Utc>,
    );
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT path, size_bytes, checksum_sha1::text, checksum_md5::text, \
                checksum_sha256::text, content_type, updated_at \
         FROM artifacts WHERE repository_id = $1 AND is_deleted = false AND path = ANY($2)",
    )
    .bind(t.repo_id)
    .bind(&keys)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    for (p, size, sha1, md5, sha256, mime_type, created) in rows {
        if let Some(path) = stored.get(&p) {
            out.entry(path.clone()).or_insert(Item {
                path: path.clone(),
                size,
                sha1,
                md5,
                sha256,
                mime_type,
                created,
                created_by: None,
            });
        }
    }
    out
}

/// `GET ?list[&deep=1][&listFolders=1]` on a folder (REQ-PYPI-031,
/// REQ-OCI-038).
pub(super) async fn file_list(
    state: &SharedState,
    t: &Target,
    base: &str,
    path: &str,
    created: chrono::DateTime<chrono::Utc>,
    query: &[(String, Option<String>)],
) -> ApiResult<Value> {
    let flag = |name: &str| {
        matches!(
            param(query, name).flatten().map(str::trim),
            Some("1") | Some("true")
        )
    };
    let entries = list_entries(state, t, path, flag("deep"), flag("listFolders")).await?;
    Ok(file_list_body(base, &t.key, path, created, &entries))
}

/// The entries of a folder listing: files (with their metadata when known)
/// and, when `list_folders`, folders; one level unless `deep`.
async fn list_entries(
    state: &SharedState,
    t: &Target,
    path: &str,
    deep: bool,
    list_folders: bool,
) -> ApiResult<Vec<ListEntry>> {
    // A one-level listing above the tag folders holds folders only, so it is
    // answered from image names and tags without reading any manifest.
    if t.oci && !deep {
        if let Some(children) = oci_storage::folder_children(state, t.repo_id, path).await {
            return Ok(children
                .into_iter()
                .filter(|(_, folder)| list_folders || !folder)
                .map(|(rel, folder)| ListEntry {
                    rel,
                    folder,
                    item: None,
                })
                .collect());
        }
    }
    let oci_files = if t.oci {
        oci_storage::files(state, t.repo_id, path).await
    } else {
        BTreeMap::new()
    };
    let all = match proxy_cached(t) {
        Some(remote) => cached_paths(state, t, remote).await,
        None if t.oci => oci_files.keys().cloned().collect(),
        None => hosted_paths(state, t, path).await?,
    };
    let listed = list_paths(path, all.iter().map(String::as_str), deep, list_folders);
    let prefix = if path.is_empty() {
        String::new()
    } else {
        format!("{path}/")
    };
    let files: Vec<String> = listed
        .iter()
        .filter(|(_, folder)| !folder)
        .map(|(rel, _)| format!("{prefix}{rel}"))
        .collect();
    let mut items = if t.oci {
        oci_files
    } else {
        list_items(state, t, &files).await
    };
    Ok(listed
        .into_iter()
        .map(|(rel, folder)| {
            let item = (!folder)
                .then(|| items.remove(&format!("{prefix}{rel}")))
                .flatten();
            ListEntry { rel, folder, item }
        })
        .collect())
}

/// One folder as the HTML folder index shows it (`content/listing.rs`).
pub struct FolderListing {
    /// Children one level down, folders included.
    pub entries: Vec<ListEntry>,
    /// The upstream of a remote repository: its listing shows only what is
    /// cached.
    pub upstream: Option<String>,
}

/// The folder `<key>/<path>` for the HTML folder index of any repository
/// (remote, virtual, container): the same children the storage API's
/// `?list&listFolders=1` reports, under the same visibility (an unreadable
/// repository is missing). `Ok(None)` when the path names no folder. A
/// virtual repository is listed through the first member holding the path,
/// as the storage API does; an empty repository root is an empty folder.
pub async fn folder_listing(
    state: &SharedState,
    user: &AuthExtension,
    key: &str,
    path: &str,
) -> ApiResult<Option<FolderListing>> {
    let target = resolve(state, user, key).await?;
    let upstream = target.remote.as_ref().and_then(|r| r.upstream.clone());
    let empty = || {
        path.is_empty().then(|| FolderListing {
            entries: Vec::new(),
            upstream: upstream.clone(),
        })
    };
    let target = if target.virtual_repo {
        let read =
            super::storage_ext::metadata::virtual_read(state, user, &target, &Method::GET, path);
        match read.await {
            Ok(t) => t,
            Err(_) => return Ok(empty()),
        }
    } else {
        target
    };
    match find_node(state, &target, path).await? {
        Some(Node::Folder(..)) => Ok(Some(FolderListing {
            entries: list_entries(state, &target, path, false, true).await?,
            upstream,
        })),
        Some(Node::File(..)) => Ok(None),
        None => Ok(empty()),
    }
}

/// The storage view of `<key>/<path>` a WebDAV `PROPFIND` renders
/// (REQ-LATER-MISC-002, `later/webdav.rs`): the item's info body and, for a
/// folder when `children`, its one-level `?list&listFolders=1` body. Same
/// visibility as the storage API (an unreadable repository is missing).
pub async fn dav_view(
    state: &SharedState,
    user: &AuthExtension,
    base: &str,
    key: &str,
    path: &str,
    children: bool,
) -> ApiResult<(Value, Option<Value>)> {
    let target = resolve(state, user, key).await?;
    let node = find_node(state, &target, path)
        .await?
        .ok_or_else(|| missing(key, path))?;
    let list = match (&node, children) {
        (Node::Folder(created, _), true) => {
            let query = [("listFolders".to_string(), Some("1".to_string()))];
            Some(file_list(state, &target, base, path, *created, &query).await?)
        }
        _ => None,
    };
    let info = match node {
        Node::File(item, remote_url) => file_info(base, key, &item, remote_url),
        Node::Folder(created, children) => folder_info(base, key, path, created, &children),
    };
    Ok((info, list))
}

pub(super) fn missing(key: &str, path: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("Unable to find item: {key}/{path}"))
}

/// Paths a property change applies to: the item, plus every file and
/// folder below a folder when recursive.
pub(super) async fn affected_paths(
    state: &SharedState,
    t: &Target,
    path: &str,
    node: &Node,
    recursive: bool,
) -> ApiResult<Vec<String>> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    out.insert(path.to_string());
    if matches!(node, Node::Folder(..)) && recursive {
        let files = match proxy_cached(t) {
            Some(remote) => {
                let prefix = if path.is_empty() {
                    String::new()
                } else {
                    format!("{path}/")
                };
                cached_paths(state, t, remote)
                    .await
                    .into_iter()
                    .filter(|p| p.starts_with(&prefix))
                    .collect()
            }
            None => hosted_paths(state, t, path).await?,
        };
        for f in files {
            let mut cur = f.as_str();
            out.insert(f.clone());
            while let Some((parent, _)) = cur.rsplit_once('/') {
                if parent.len() <= path.len() {
                    break;
                }
                out.insert(parent.to_string());
                cur = parent;
            }
        }
    }
    Ok(out.into_iter().collect())
}

async fn load_properties(
    state: &SharedState,
    repo_id: Uuid,
    path: &str,
) -> ApiResult<BTreeMap<String, Vec<String>>> {
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT key, value FROM compat_properties WHERE repository_id = $1 AND path = $2 \
         ORDER BY key, created_at, value",
    )
    .bind(repo_id)
    .bind(path)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (k, v) in rows {
        out.entry(k).or_default().push(v);
    }
    Ok(out)
}

/// The fork's stored `pypi` metadata of a hosted file, if any.
async fn pypi_metadata(state: &SharedState, repo_id: Uuid, path: &str) -> ApiResult<Option<Value>> {
    arsenal_store::query_scalar(
        "SELECT m.metadata FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.path = $2 AND a.is_deleted = false \
         AND m.format = 'pypi' LIMIT 1",
    )
    .bind(repo_id)
    .bind(path)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)
}

pub(super) async fn set_properties(
    state: &SharedState,
    repo_id: Uuid,
    paths: &[String],
    props: &Properties,
) -> ApiResult<()> {
    let keys: Vec<String> = props.iter().map(|(k, _)| k.clone()).collect();
    let (mut ks, mut vs) = (Vec::new(), Vec::new());
    for (k, values) in props {
        for v in values {
            ks.push(k.clone());
            vs.push(v.clone());
        }
    }
    let mut tx = state.db.begin().await.map_err(db_err)?;
    arsenal_store::query(
        "DELETE FROM compat_properties WHERE repository_id = $1 \
         AND path = ANY($2) AND key = ANY($3)",
    )
    .bind(repo_id)
    .bind(paths)
    .bind(&keys)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    arsenal_store::query(
        "INSERT INTO compat_properties (repository_id, path, key, value) \
         SELECT $1, p, kv.k, kv.v FROM unnest($2::text[]) AS p \
         CROSS JOIN unnest($3::text[], $4::text[]) AS kv(k, v) \
         ON CONFLICT DO NOTHING",
    )
    .bind(repo_id)
    .bind(paths)
    .bind(&ks)
    .bind(&vs)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)
}

/// Remove `keys` from `paths`; returns what was removed as
/// `(path, key, values)` (for `artifact_property.deleted`).
pub(super) async fn delete_properties(
    state: &SharedState,
    repo_id: Uuid,
    paths: &[String],
    keys: &[String],
) -> ApiResult<Vec<super::events::property::Change>> {
    arsenal_store::query_as(
        "WITH d AS (DELETE FROM compat_properties WHERE repository_id = $1 \
           AND path = ANY($2) AND key = ANY($3) RETURNING path, key, value, created_at) \
         SELECT path, key, array_agg(value ORDER BY created_at, value) FROM d \
         GROUP BY path, key ORDER BY path, key",
    )
    .bind(repo_id)
    .bind(paths)
    .bind(keys)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

// --------------------------------------------------------------- handler ----

async fn handle(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> Response {
    // REQ-AF-STORAGE-023/043: the download-statistics push of a smart remote
    // has its own route (`storage_ext::push`), registered ahead of this one.
    match serve(&state, &user, &method, &uri, &headers).await {
        Ok(r) => r,
        Err(e) => e.into_response(),
    }
}

async fn serve(
    state: &SharedState,
    user: &AuthExtension,
    method: &Method,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    let rest = uri.path().strip_prefix(PREFIX).unwrap_or_default();
    let (key, path) =
        split_target(rest).ok_or_else(|| ArtifactoryError::bad_request("Invalid storage path"))?;
    let query = parse_query(uri.query());
    let props_param = param(&query, "properties");
    let base = format!(
        "{}/artifactory",
        crate::api::extractors::request_base_url_from_request(headers, Some(uri))
            .trim_end_matches('/')
    );
    if let Some(r) =
        super::later::build_perms::storage(state, user, method, &key, &path, &base, headers).await
    {
        return r; // H30 (wave rest)
    }
    if key == super::system_repos::TRASH_REPO {
        return super::storage_ext::trash::storage(state, user, method, &base, &path, &query).await;
    }
    let mut target = resolve(state, user, &key).await?;
    if target.virtual_repo {
        target =
            super::storage_ext::metadata::virtual_read(state, user, &target, method, &path).await?;
    }

    if *method != Method::GET {
        let Some(raw) = props_param else {
            return Err(ArtifactoryError::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "Only property updates are supported on the storage API",
            ));
        };
        require_annotate(state, user, &target).await?;
        let node = find_node(state, &target, &path)
            .await?
            .ok_or_else(|| missing(&key, &path))?;
        let paths = affected_paths(state, &target, &path, &node, recursive(&query)).await?;
        if *method == Method::PUT {
            let props =
                parse_set(raw.unwrap_or_default()).map_err(ArtifactoryError::bad_request)?;
            super::storage_ext::metadata::validate_keys(&props)?;
            set_properties(state, target.repo_id, &paths, &props).await?;
            let changes = super::events::property::set_changes(&paths, &props);
            super::events::property::changed(state, user, &base, &key, "added", changes).await;
        } else {
            let keys = parse_keys(raw);
            if keys.is_empty() {
                return Err(ArtifactoryError::bad_request(
                    "No property keys were specified",
                ));
            }
            let removed = delete_properties(state, target.repo_id, &paths, &keys).await?;
            super::events::property::changed(state, user, &base, &key, "deleted", removed).await;
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let node = find_node(state, &target, &path)
        .await?
        .ok_or_else(|| missing(&key, &path))?;
    let ext = super::storage_ext::Request::new(state, &target, &base, &path, &query);
    if let Some(r) = super::storage_ext::intercept(&ext, &node).await? {
        return Ok(r);
    }
    if param(&query, "list").is_some() {
        let Node::Folder(created, _) = node else {
            return Err(ArtifactoryError::bad_request(format!(
                "Expected a folder but found a file: {key}/{path}"
            )));
        };
        let body = file_list(state, &target, &base, &path, created, &query).await?;
        return Ok(Json(body).into_response());
    }
    if param(&query, "stats").is_some() {
        // REQ-AF-STORAGE-005: download counters of a file.
        let Node::File(..) = node else {
            return Err(ArtifactoryError::bad_request(format!(
                "Statistics are only available for files: {key}/{path}"
            )));
        };
        let stats = super::storage_ext::stats::load_one(&state.db, target.repo_id, &path)
            .await
            .map_err(db_err)?;
        let uri = storage_uri(&base, &key, &path);
        return Ok(Json(stats.storage_json(&uri)).into_response());
    }
    if let Some(raw) = props_param {
        let mut props = load_properties(state, target.repo_id, &path).await?;
        if target.npm && matches!(node, Node::File(..)) {
            npm::add_derived_properties(&path, &mut props);
        }
        if target.pypi && target.remote.is_none() && matches!(node, Node::File(..)) {
            let meta = pypi_metadata(state, target.repo_id, &path).await?;
            pypi::add_derived_properties(&path, meta.as_ref(), &mut props);
        }
        if target.oci && matches!(node, Node::File(..)) {
            // REQ-OCI-039: derived values first, explicitly set ones win.
            if let Some(derived) = oci_storage::properties(state, target.repo_id, &path).await {
                for (k, v) in derived {
                    props.entry(k).or_insert(v);
                }
            }
        }
        let body = properties_body(&base, &key, &path, props, &parse_keys(raw))
            .ok_or_else(|| ArtifactoryError::not_found("No properties could be found."))?;
        return Ok(Json(body).into_response());
    }
    let body = match node {
        Node::File(item, remote_url) => file_info(&base, &key, &item, remote_url),
        Node::Folder(created, children) => folder_info(&base, &key, &path, created, &children),
    };
    Ok(Json(body).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_md5_hashes_cached_bodies() {
        assert_eq!(
            sha1_md5(b"abc"),
            (
                "a9993e364706816aba3e25717850c26c9cd0d89d".to_string(),
                "900150983cd24fb0d6963f7d28e17f72".to_string()
            )
        );
    }

    #[test]
    fn docker_remote_cache_uses_the_container_tree() {
        let target = |remote: bool, oci: bool| Target {
            key: "r-cache".into(),
            repo_id: Uuid::nil(),
            remote: remote.then(|| Remote {
                key: "r".into(),
                upstream: None,
            }),
            virtual_repo: false,
            npm: false,
            pypi: false,
            oci,
        };
        assert_eq!(
            proxy_cached(&target(true, false)).map(|r| r.key.as_str()),
            Some("r")
        );
        assert!(proxy_cached(&target(true, true)).is_none());
        assert!(proxy_cached(&target(false, false)).is_none());
    }

    #[test]
    fn npm_package_root_is_the_package_folder() {
        assert_eq!(npm_package_root(""), "");
        assert_eq!(npm_package_root("p"), "p");
        assert_eq!(npm_package_root("p/-"), "p");
        assert_eq!(npm_package_root("@s"), "@s");
        assert_eq!(npm_package_root("@s/p"), "@s/p");
        assert_eq!(npm_package_root("@s/p/-/@s"), "@s/p");
    }

    #[test]
    fn split_target_decodes_and_normalises() {
        assert_eq!(
            split_target("r/dir/i.txt"),
            Some(("r".into(), "dir/i.txt".into()))
        );
        assert_eq!(split_target("r"), Some(("r".into(), String::new())));
        assert_eq!(split_target("r/"), Some(("r".into(), String::new())));
        assert_eq!(
            split_target("r/a%20b//c/"),
            Some(("r".into(), "a b/c".into()))
        );
        assert_eq!(split_target("r/../x"), None);
        assert_eq!(split_target(""), None);
    }

    #[test]
    fn query_keeps_raw_values_and_bare_keys() {
        let q = parse_query(Some("properties=multi=a,b;sp=x%20y&recursive=0"));
        assert_eq!(param(&q, "properties"), Some(Some("multi=a,b;sp=x%20y")));
        assert!(!recursive(&q));
        let q = parse_query(Some("properties"));
        assert_eq!(param(&q, "properties"), Some(None));
        assert!(recursive(&q));
        assert_eq!(param(&parse_query(None), "properties"), None);
    }

    #[test]
    fn set_parses_multi_values_and_decodes_after_splitting() {
        let p = parse_set("multi=a,b;sp=x%20y").unwrap();
        assert_eq!(
            p,
            vec![
                ("multi".into(), vec!["a".into(), "b".into()]),
                ("sp".into(), vec!["x y".into()]),
            ]
        );
        assert_eq!(
            parse_set("k=a%2Cb").unwrap(),
            vec![("k".into(), vec!["a,b".into()])]
        );
        assert_eq!(
            parse_set("k%3Dv%3Bj%3Dw").unwrap(),
            vec![
                ("k".into(), vec!["v".into()]),
                ("j".into(), vec!["w".into()])
            ]
        );
        assert_eq!(
            parse_set("k=a;k=b,a").unwrap(),
            vec![("k".into(), vec!["a".into(), "b".into()])]
        );
        assert!(parse_set("").is_err());
        assert!(parse_set("=v").is_err());
    }

    #[test]
    fn keys_split_on_commas() {
        assert_eq!(parse_keys(Some("k1,absent")), vec!["k1", "absent"]);
        assert_eq!(parse_keys(Some("k1%2Ck2")), vec!["k1", "k2"]);
        assert!(parse_keys(None).is_empty());
        assert!(parse_keys(Some("")).is_empty());
    }

    #[test]
    fn children_are_immediate_and_folders_win() {
        let paths = [
            "w/a.txt",
            "w/b.txt",
            "w/sub/d.txt",
            "w/sub/e/f",
            "x/y",
            "wa",
        ];
        assert_eq!(
            children_of("w", paths),
            vec![
                ("a.txt".into(), false),
                ("b.txt".into(), false),
                ("sub".into(), true),
            ]
        );
        assert_eq!(
            children_of("", paths),
            vec![("w".into(), true), ("wa".into(), false), ("x".into(), true)]
        );
        assert!(children_of("none", paths).is_empty());
    }

    fn item() -> Item {
        Item {
            path: "dir/i.txt".into(),
            size: 5,
            sha1: Some("aa".into()),
            md5: Some("bb".into()),
            sha256: "cc".into(),
            mime_type: "text/plain".into(),
            created: chrono::DateTime::from_timestamp(0, 0).unwrap(),
            created_by: Some("admin".into()),
        }
    }

    #[test]
    fn file_info_has_the_storage_fields() {
        let v = file_info("http://h/artifactory", "r", &item(), None);
        assert_eq!(v["repo"], "r");
        assert_eq!(v["path"], "/dir/i.txt");
        assert_eq!(v["checksums"]["sha1"], "aa");
        assert_eq!(v["size"], "5");
        assert_eq!(v["downloadUri"], "http://h/artifactory/r/dir/i.txt");
        assert_eq!(v["lastModified"], v["created"]);
        assert!(v.get("remoteUrl").is_none());
        let v = file_info(
            "http://h/artifactory",
            "r-cache",
            &item(),
            Some("https://up/dir/i.txt".into()),
        );
        assert_eq!(v["remoteUrl"], "https://up/dir/i.txt");
    }

    #[test]
    fn list_paths_walks_deep_or_one_level() {
        let paths = [
            "a/1/m.json",
            "a/1/sha256__x",
            "a/2/m.json",
            "a/f.txt",
            "b/z",
        ];
        let it = || paths.iter().copied();
        assert_eq!(
            list_paths("a", it(), true, false),
            vec![
                ("1/m.json".to_string(), false),
                ("1/sha256__x".to_string(), false),
                ("2/m.json".to_string(), false),
                ("f.txt".to_string(), false),
            ]
        );
        assert_eq!(
            list_paths("a", it(), false, false),
            vec![("f.txt".to_string(), false)]
        );
        assert_eq!(
            list_paths("a", it(), false, true),
            vec![
                ("1".to_string(), true),
                ("2".to_string(), true),
                ("f.txt".to_string(), false),
            ]
        );
        let deep_folders = list_paths("", it(), true, true);
        assert!(deep_folders.contains(&("a/1".to_string(), true)));
        assert!(deep_folders.contains(&("b/z".to_string(), false)));
    }

    #[test]
    fn file_list_body_has_files_with_checksums() {
        let t = chrono::Utc::now();
        let entries = vec![
            ListEntry {
                rel: "dir/i.txt".into(),
                folder: false,
                item: Some(item()),
            },
            ListEntry {
                rel: "dir".into(),
                folder: true,
                item: None,
            },
        ];
        let v = file_list_body("http://h/artifactory", "r-cache", "", t, &entries);
        assert_eq!(v["uri"], "http://h/artifactory/api/storage/r-cache");
        assert_eq!(v["files"][0]["uri"], "/dir/i.txt");
        assert_eq!(v["files"][0]["sha1"], "aa");
        assert_eq!(v["files"][0]["folder"], false);
        assert_eq!(v["files"][1]["folder"], true);
        assert_eq!(v["files"][1]["size"], -1);
    }

    #[test]
    fn folder_info_lists_children_with_slash_uris() {
        let v = folder_info(
            "http://h/artifactory",
            "r",
            "dir",
            chrono::Utc::now(),
            &[("i.txt".into(), false), ("sub".into(), true)],
        );
        assert_eq!(v["path"], "/dir");
        assert_eq!(v["children"][0], json!({"uri": "/i.txt", "folder": false}));
        assert_eq!(v["children"][1]["folder"], true);
        assert_eq!(v["uri"], "http://h/artifactory/api/storage/r/dir");
        let root = folder_info("b", "r", "", chrono::Utc::now(), &[]);
        assert_eq!(root["path"], "/");
        assert_eq!(root["uri"], "b/api/storage/r");
    }

    #[test]
    fn properties_body_filters_and_404s_on_nothing() {
        let mut props = BTreeMap::new();
        props.insert("k1".to_string(), vec!["v1".to_string()]);
        props.insert("k2".to_string(), vec!["v2".to_string()]);
        let all = properties_body("b", "r", "w/a.txt", props.clone(), &[]).unwrap();
        assert_eq!(all["properties"]["k1"][0], "v1");
        assert_eq!(all["uri"], "b/api/storage/r/w/a.txt");
        let one = properties_body("b", "r", "w/a.txt", props.clone(), &["k2".into()]).unwrap();
        assert_eq!(one["properties"].as_object().unwrap().len(), 1);
        assert!(properties_body("b", "r", "w/a.txt", props, &["nosuch".into()]).is_none());
        assert!(properties_body("b", "r", "x", BTreeMap::new(), &[]).is_none());
    }
}
