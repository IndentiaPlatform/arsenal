//! Nix (plan O6): the binary cache and channels at `$AF/api/nix/<key>/...`.
//! The fork has no native Nix handler, so the whole segment is answered
//! here.
//!
//! Layout, as the original stores it:
//! - `nix-cache-info` at the root: create-only (OS-032). A `PUT` before the
//!   file exists stores it; the first read of a repository without one
//!   materialises the default ([`super::super::lifecycle::nix_cache_info`]);
//!   a `PUT` over an existing file answers `200` and changes nothing;
//! - `nar/<hash>.nar.xz` and `<hash>.narinfo` under `binary-cache/<hash>/`.
//!   A NAR uploaded before its narinfo is staged under
//!   `binary-cache/_uploads/` and moves next to the narinfo once that
//!   arrives. `HEAD` on a NAR answers `200` only with the `narInfoHash` the
//!   narinfo advertises;
//! - channel releases under `channels/<name>/<flavor>/<releaseId>/nixexprs.tar.xz`;
//!   `channels/<name>/<package>/<release>/nixexprs.tar.xz` serves the latest
//!   release whatever the two segments name (OS-033).
//!
//! A deploy of a narinfo sets `nix.name`, `nix.version` and
//! `nix.store.path` from its `StorePath` ([`NixHooks`]). A narinfo is served
//! with `URL: nar/<file>?narInfoHash=<hash>`.
//!
//! Requests go through the content path with the caller's credentials, so
//! permissions are the repository's own. A virtual reads through its
//! members and writes into its `defaultDeploymentRepo`; a remote proxies the
//! client paths unchanged (its upstream is another binary cache).

use async_trait::async_trait;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use uuid::Uuid;

use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::lang::{body_text, content_uri, readable, stored};
use crate::models::repository::RepositoryType;

/// The binary-cache descriptor (seeded at the root).
pub const CACHE_INFO: &str = "nix-cache-info";

/// The folder narinfos and NARs are stored in.
const BINARY_CACHE: &str = "binary-cache";

/// The folder a NAR waits in until its narinfo is uploaded.
const UPLOADS: &str = "binary-cache/_uploads";

/// The file a channel release is stored as.
const NIXEXPRS: &str = "nixexprs.tar.xz";

/// A Nix request this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    CacheInfo,
    /// `<hash>.narinfo`.
    NarInfo(String),
    /// `nar/<file>`, the hash being the file's stem.
    Nar {
        hash: String,
        file: String,
    },
    /// `PUT channels/<name>/<flavor>/<releaseId>`.
    ChannelRelease {
        name: String,
        flavor: String,
        release: String,
    },
    /// `GET channels/<name>/nixexprs.tar.xz`.
    ChannelLatest(String),
    /// `GET channels/<name>`.
    ChannelIndex(String),
    /// A request the original refuses with `405`.
    NotAllowed,
}

/// A Nix base-32 store hash (32 characters of `0-9a-z` minus `e o u t`).
pub fn valid_hash(h: &str) -> bool {
    h.len() == 32
        && h.chars()
            .all(|c| c.is_ascii_digit() || (c.is_ascii_lowercase() && !"eout".contains(c)))
}

/// A path segment a client may name (no traversal, not empty).
fn valid_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['\\', '\0'])
}

/// The operation of `<method> <rest>`; `None` answers 404.
pub fn parse(method: &Method, rest: &str) -> Option<Op> {
    let rest = rest.trim_matches('/');
    let read = matches!(*method, Method::GET | Method::HEAD);
    let write = *method == Method::PUT;
    if rest == CACHE_INFO {
        return (read || write).then_some(Op::CacheInfo);
    }
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        [file] if read || write => {
            let hash = file.strip_suffix(".narinfo")?;
            valid_hash(hash).then(|| Op::NarInfo(hash.to_string()))
        }
        ["nar", file] if read || write => {
            let (hash, ext) = file.split_once('.')?;
            (valid_hash(hash) && ext.starts_with("nar")).then(|| Op::Nar {
                hash: hash.to_string(),
                file: file.to_string(),
            })
        }
        ["channels", name] if read && valid_segment(name) => {
            Some(Op::ChannelIndex(name.to_string()))
        }
        ["channels", name, file] if read && *file == NIXEXPRS && valid_segment(name) => {
            Some(Op::ChannelLatest(name.to_string()))
        }
        ["channels", name, flavor, release]
            if write && [name, flavor, release].iter().all(|s| valid_segment(s)) =>
        {
            Some(Op::ChannelRelease {
                name: name.to_string(),
                flavor: flavor.to_string(),
                release: release.to_string(),
            })
        }
        ["channels", name, package, release, file]
            if read
                && *file == NIXEXPRS
                && [name, package, release].iter().all(|s| valid_segment(s)) =>
        {
            Some(Op::ChannelLatest(name.to_string()))
        }
        ["channels", _, _, _, _, ..] if write => Some(Op::NotAllowed),
        _ => None,
    }
}

/// Where a narinfo of `hash` is stored.
pub fn narinfo_path(hash: &str) -> String {
    format!("{BINARY_CACHE}/{hash}/{hash}.narinfo")
}

/// Where a NAR file of `hash` is stored.
pub fn nar_path(hash: &str, file: &str) -> String {
    format!("{BINARY_CACHE}/{hash}/{file}")
}

/// Where a NAR uploaded before its narinfo waits.
pub fn staged_nar_path(file: &str) -> String {
    format!("{UPLOADS}/{file}")
}

/// Whether a NAR `HEAD` names the narinfo that advertises it
/// (`?narInfoHash=<hash>`).
pub fn names_narinfo(query: Option<&str>, hash: &str) -> bool {
    query.is_some_and(|q| {
        q.split('&')
            .filter_map(|kv| kv.split_once('='))
            .any(|(k, v)| k == "narInfoHash" && v == hash)
    })
}

/// Where a channel release is stored.
pub fn release_path(name: &str, flavor: &str, release: &str) -> String {
    format!("channels/{name}/{flavor}/{release}/{NIXEXPRS}")
}

/// The store hash of a stored narinfo path (`binary-cache/<h>/<h>.narinfo`).
pub fn stored_narinfo_hash(path: &str) -> Option<&str> {
    let rest = path.trim_start_matches('/').strip_prefix(BINARY_CACHE)?;
    let (folder, file) = rest.strip_prefix('/')?.split_once('/')?;
    (file.strip_suffix(".narinfo") == Some(folder) && valid_hash(folder)).then_some(folder)
}

/// A field of a narinfo (`Key: value`).
pub fn field<'a>(narinfo: &'a str, key: &str) -> Option<&'a str> {
    narinfo.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        (k.trim() == key).then(|| v.trim())
    })
}

/// `(name, version)` of a store path `/nix/store/<hash>-<name>[-<version>]`:
/// the version starts at the first `-` followed by a digit, as Nix's
/// `parseDrvName` splits it.
pub fn name_version(store_path: &str) -> Option<(String, String)> {
    let base = store_path.rsplit('/').next()?;
    let (hash, drv) = base.split_once('-')?;
    if !valid_hash(hash) || drv.is_empty() {
        return None;
    }
    let bytes = drv.as_bytes();
    let split = (0..bytes.len())
        .find(|&i| bytes[i] == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit));
    Some(match split {
        Some(i) => (drv[..i].to_string(), drv[i + 1..].to_string()),
        None => (drv.to_string(), String::new()),
    })
}

/// The `nix.*` properties of a narinfo.
pub fn narinfo_properties(narinfo: &str) -> Option<Properties> {
    let store_path = field(narinfo, "StorePath")?;
    let (name, version) = name_version(store_path)?;
    let mut out: Properties = vec![("nix.name".into(), vec![name])];
    if !version.is_empty() {
        out.push(("nix.version".into(), vec![version]));
    }
    out.push(("nix.store.path".into(), vec![store_path.to_string()]));
    Some(out)
}

/// The narinfo as served: `URL: nar/<file>?narInfoHash=<hash>` (an existing
/// query is replaced, so a proxied narinfo is not rewritten twice).
pub fn served_narinfo(narinfo: &str, hash: &str) -> String {
    let mut out = String::with_capacity(narinfo.len() + 48);
    for line in narinfo.lines() {
        match line.split_once(':') {
            Some((k, v)) if k.trim() == "URL" => {
                let url = v.trim().split('?').next().unwrap_or("");
                out.push_str(&format!("URL: {url}?narInfoHash={hash}"));
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// `(flavor, release)` of a stored channel release path under `channels/<name>/`.
pub fn release_of(name: &str, path: &str) -> Option<(String, String)> {
    let rest = path
        .trim_start_matches('/')
        .strip_prefix("channels/")?
        .strip_prefix(name)?
        .strip_prefix('/')?;
    match rest.split('/').collect::<Vec<_>>().as_slice() {
        [flavor, release, file] if *file == NIXEXPRS => {
            Some((flavor.to_string(), release.to_string()))
        }
        _ => None,
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The HTML index of a channel: its latest release first, then every
/// release (newest first).
pub fn channel_html(name: &str, releases: &[(String, String)]) -> String {
    let name = html_escape(name);
    let mut out = format!(
        "<!DOCTYPE html>\n<html><head><title>Nix channel {name}</title></head><body>\n<h1>Nix channel {name}</h1>\n"
    );
    if let Some((flavor, release)) = releases.first() {
        out.push_str(&format!(
            "<p>Latest release: <a href=\"{f}/{r}/{NIXEXPRS}\">{r}</a> ({f})</p>\n<p><a href=\"{NIXEXPRS}\">{NIXEXPRS}</a></p>\n<ul>\n",
            f = html_escape(flavor),
            r = html_escape(release),
        ));
        for (flavor, release) in releases {
            out.push_str(&format!(
                "<li><a href=\"{f}/{r}/{NIXEXPRS}\">{f}/{r}</a></li>\n",
                f = html_escape(flavor),
                r = html_escape(release),
            ));
        }
        out.push_str("</ul>\n");
    }
    out.push_str("</body></html>\n");
    out
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

fn not_found() -> Response {
    ArtifactoryError::not_found("Not Found").into_response()
}

// ------------------------------------------------------------------ serve ----

/// Answer a Nix request.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "nix")
    else {
        return Err(Box::new(request));
    };
    let Some(op) = parse(request.method(), rest) else {
        return Ok(not_found());
    };
    if repo.rclass == "remote" {
        // The upstream is a binary cache: same paths, proxied as items.
        return Ok(match op {
            Op::CacheInfo => stored(request, &content_uri(key, CACHE_INFO)).await,
            Op::NarInfo(hash) => {
                let resp = stored(request, &content_uri(key, &format!("{hash}.narinfo"))).await;
                narinfo_response(resp, &hash).await
            }
            Op::Nar { file, .. } => {
                stored(request, &content_uri(key, &format!("nar/{file}"))).await
            }
            _ => ArtifactoryError::bad_request("Uploads are not supported by remote repositories")
                .into_response(),
        });
    }
    let write = request.method() == Method::PUT;
    let target = if write {
        match deploy_target(state, &repo).await {
            Ok(t) => t.key,
            Err(resp) => return Ok(resp),
        }
    } else {
        repo.key.clone()
    };
    let head = request.method() == Method::HEAD;
    Ok(match op {
        Op::CacheInfo if write => put_cache_info(state, &target, request).await,
        Op::CacheInfo => read_cache_info(state, &repo, request).await,
        Op::NarInfo(hash) if write => {
            let resp = stored(request, &content_uri(&target, &narinfo_path(&hash))).await;
            if resp.status().is_success() {
                if let Err(e) = unstage(state, &target, &hash).await {
                    tracing::warn!(error = %e, key = %target, hash, "staged NAR not moved");
                }
            }
            resp
        }
        Op::NarInfo(hash) => {
            let resp = stored(request, &content_uri(&target, &narinfo_path(&hash))).await;
            if head {
                head_answer(resp, "text/plain")
            } else {
                narinfo_response(resp, &hash).await
            }
        }
        Op::Nar { hash, file } if write => {
            let path = match narinfo_stored(state, &target, &hash).await {
                true => nar_path(&hash, &file),
                false => staged_nar_path(&file),
            };
            stored(request, &content_uri(&target, &path)).await
        }
        Op::Nar { hash, file } => {
            if head && !names_narinfo(request.uri().query(), &hash) {
                return Ok(not_found());
            }
            stored(request, &content_uri(&target, &nar_path(&hash, &file))).await
        }
        Op::ChannelRelease {
            name,
            flavor,
            release,
        } => {
            stored(
                request,
                &content_uri(&target, &release_path(&name, &flavor, &release)),
            )
            .await
        }
        Op::ChannelLatest(name) => match releases(state, request.headers(), &repo, &name).await {
            Ok(list) => match list.into_iter().next() {
                Some((owner, flavor, release)) => {
                    stored(
                        request,
                        &content_uri(&owner, &release_path(&name, &flavor, &release)),
                    )
                    .await
                }
                None => not_found(),
            },
            Err(resp) => resp,
        },
        Op::ChannelIndex(name) => match releases(state, request.headers(), &repo, &name).await {
            Ok(list) if !list.is_empty() => {
                let list: Vec<(String, String)> =
                    list.into_iter().map(|(_, f, r)| (f, r)).collect();
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    channel_html(&name, &list),
                )
                    .into_response()
            }
            Ok(_) => not_found(),
            Err(resp) => resp,
        },
        Op::NotAllowed => ArtifactoryError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "A channel release is uploaded to channels/<name>/<flavor>/<releaseId>",
        )
        .into_response(),
    })
}

/// A `HEAD` answer: the status of `resp` with `content_type` when found.
fn head_answer(resp: Response, content_type: &str) -> Response {
    if resp.status() != StatusCode::OK {
        return resp;
    }
    let mut out = StatusCode::OK.into_response();
    if let Ok(v) = header::HeaderValue::from_str(content_type) {
        out.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    out
}

/// Whether the narinfo of `hash` is stored in local `key`.
async fn narinfo_stored(state: &SharedState, key: &str, hash: &str) -> bool {
    matches!(
        store::read(state, key, &narinfo_path(hash)).await,
        Ok(Some(_))
    )
}

/// Move the NARs of `hash` staged in local `key` next to its narinfo.
async fn unstage(state: &SharedState, key: &str, hash: &str) -> Result<(), String> {
    let Some(repo) = hooks::repo(state, key).await else {
        return Ok(());
    };
    let staged: Vec<String> = arsenal_store::query_scalar(
        "SELECT path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND (path = $2 OR path LIKE $3 ESCAPE '\\')",
    )
    .bind(repo.id)
    .bind(staged_nar_path(hash))
    .bind(format!(
        "{}.%",
        crate::api::handlers::escape_like_literal(&staged_nar_path(hash))
    ))
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    for path in staged {
        let file = store::file_name(&path).to_string();
        let Some(bytes) = store::read(state, key, &path).await? else {
            continue;
        };
        store::put(
            state,
            key,
            &nar_path(hash, &file),
            bytes,
            "application/x-nix-nar",
        )
        .await?;
        store::remove(state, key, &path).await?;
    }
    Ok(())
}

/// A read of `nix-cache-info`: the stored file; a hosted repository
/// without one materialises the default first, a virtual whose members
/// have none answers the default.
async fn read_cache_info(state: &SharedState, repo: &FmtRepo, request: Request) -> Response {
    let default = crate::compat::formats::lifecycle::nix_cache_info();
    if hosted(&repo.rclass) {
        if let Ok(None) = store::read(state, &repo.key, CACHE_INFO).await {
            if let Err(resp) = readable(request.headers(), &repo.key).await {
                return resp;
            }
            if let Err(e) = store::write(
                state,
                &repo.key,
                CACHE_INFO,
                default.data.clone(),
                default.content_type,
            )
            .await
            {
                tracing::warn!(error = %e, key = %repo.key, "nix-cache-info not materialised");
            }
        }
        return stored(request, &content_uri(&repo.key, CACHE_INFO)).await;
    }
    let headers = request.headers().clone();
    let resp = stored(request, &content_uri(&repo.key, CACHE_INFO)).await;
    if resp.status() != StatusCode::NOT_FOUND {
        return resp;
    }
    if let Err(resp) = readable(&headers, &repo.key).await {
        return resp;
    }
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, default.content_type)],
        default.data,
    )
        .into_response()
}

/// A `PUT` of `nix-cache-info` into local `key`: create-only. The caller
/// needs write permission either way; over an existing file the answer is
/// an empty `200` and nothing changes (DEEP-INV-ANS2-ARTIFACTORY-053).
async fn put_cache_info(state: &SharedState, key: &str, request: Request) -> Response {
    // `key` is a resolved local here, so a logged-in caller without write
    // permission is refused with 403 even when it cannot read the
    // repository (OS-032); an anonymous caller still gets 401.
    let forbidden = || {
        ArtifactoryError::forbidden(format!(
            "Not enough permissions to write in repository '{key}'"
        ))
        .into_response()
    };
    if let Err(resp) = crate::compat::formats::authz::permit(
        request.headers(),
        key,
        "write",
        CACHE_INFO,
        forbidden,
    )
    .await
    {
        return resp;
    }
    match store::read(state, key, CACHE_INFO).await {
        Ok(Some(_)) => StatusCode::OK.into_response(),
        Ok(None) => stored(request, &content_uri(key, CACHE_INFO)).await,
        Err(e) => ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// A successful narinfo read with its `URL` pointing at the NAR route.
async fn narinfo_response(resp: Response, hash: &str) -> Response {
    if resp.status() != StatusCode::OK {
        return resp;
    }
    let text = body_text(resp).await;
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/x-nix-narinfo")],
        served_narinfo(&text, hash),
    )
        .into_response()
}

/// The local an upload lands in: the repository itself, or a virtual's
/// `defaultDeploymentRepo`.
async fn deploy_target(state: &SharedState, repo: &FmtRepo) -> Result<FmtRepo, Response> {
    if hosted(&repo.rclass) {
        return Ok(repo.clone());
    }
    let refuse = || {
        ArtifactoryError::bad_request("No default deployment repository is configured")
            .into_response()
    };
    let key = repo
        .config
        .get("defaultDeploymentRepo")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or_else(refuse)?;
    hooks::repo(state, key)
        .await
        .filter(|r| hosted(&r.rclass))
        .ok_or_else(refuse)
}

/// The releases of channel `name`, newest first, as `(repository key,
/// flavor, release)`: the repository's own, or those of a virtual's
/// readable local members.
async fn releases(
    state: &SharedState,
    headers: &HeaderMap,
    repo: &FmtRepo,
    name: &str,
) -> Result<Vec<(String, String, String)>, Response> {
    readable(headers, &repo.key).await?;
    let sources: Vec<(Uuid, String)> = if hosted(&repo.rclass) {
        vec![(repo.id, repo.key.clone())]
    } else {
        let members = proxy_helpers::fetch_virtual_members(&state.db, repo.id).await?;
        let mut out = Vec::new();
        for m in members {
            if m.repo_type != RepositoryType::Remote && readable(headers, &m.key).await.is_ok() {
                out.push((m.id, m.key));
            }
        }
        out
    };
    let mut found: Vec<(chrono::DateTime<chrono::Utc>, String, String, String)> = Vec::new();
    for (id, key) in sources {
        let rows: Vec<(String, chrono::DateTime<chrono::Utc>)> = arsenal_store::query_as(
            "SELECT path, updated_at FROM artifacts \
             WHERE repository_id = $1 AND is_deleted = false \
               AND path LIKE 'channels/%/nixexprs.tar.xz'",
        )
        .bind(id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| {
            ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
        })?;
        for (path, at) in rows {
            if let Some((flavor, release)) = release_of(name, &path) {
                found.push((at, key.clone(), flavor, release));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.3.cmp(&a.3)));
    Ok(found.into_iter().map(|(_, k, f, r)| (k, f, r)).collect())
}

// ------------------------------------------------------------------ hooks ----

/// `nix.*` properties on every stored narinfo.
pub struct NixHooks;

#[async_trait]
impl FormatHooks for NixHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if !hosted(&repo.rclass) || stored_narinfo_hash(path).is_none() {
            return;
        }
        if let Err(e) = record(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Nix narinfo properties not set");
        }
    }
}

async fn record(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<(), String> {
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(());
    };
    match narinfo_properties(&String::from_utf8_lossy(&bytes)) {
        Some(p) => props::set(state, &repo.key, path, &p).await,
        None => Ok(()),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "abcdfghijklmnpqrsvwxyz0123456789";

    #[test]
    fn hashes_are_nix_base32() {
        assert!(valid_hash(H));
        assert!(!valid_hash("abcdefghijklmnpqrsvwxyz012345678"));
        assert!(!valid_hash("short"));
    }

    #[test]
    fn parse_binary_cache_requests() {
        assert_eq!(parse(&Method::GET, "nix-cache-info"), Some(Op::CacheInfo));
        assert_eq!(parse(&Method::PUT, "nix-cache-info"), Some(Op::CacheInfo));
        assert_eq!(
            parse(&Method::GET, &format!("{H}.narinfo")),
            Some(Op::NarInfo(H.into()))
        );
        assert_eq!(
            parse(&Method::PUT, &format!("nar/{H}.nar.xz")),
            Some(Op::Nar {
                hash: H.into(),
                file: format!("{H}.nar.xz")
            })
        );
        assert_eq!(parse(&Method::GET, "nar/x.nar.xz"), None);
        assert_eq!(parse(&Method::GET, &format!("nar/{H}.txt")), None);
        assert_eq!(parse(&Method::DELETE, &format!("{H}.narinfo")), None);
        assert_eq!(parse(&Method::GET, "other"), None);
    }

    #[test]
    fn parse_channel_requests() {
        assert_eq!(
            parse(&Method::PUT, "channels/c/nixpkgs/rel-1"),
            Some(Op::ChannelRelease {
                name: "c".into(),
                flavor: "nixpkgs".into(),
                release: "rel-1".into()
            })
        );
        assert_eq!(
            parse(&Method::PUT, "channels/c/nixpkgs/rel-1/other.tar.xz"),
            Some(Op::NotAllowed)
        );
        assert_eq!(
            parse(&Method::GET, "channels/c/nixexprs.tar.xz"),
            Some(Op::ChannelLatest("c".into()))
        );
        assert_eq!(
            parse(&Method::GET, "channels/c/"),
            Some(Op::ChannelIndex("c".into()))
        );
        assert_eq!(
            parse(&Method::GET, "channels/c/c/rel-9/nixexprs.tar.xz"),
            Some(Op::ChannelLatest("c".into()))
        );
        assert_eq!(parse(&Method::GET, "channels/c/c/rel-1/other.txt"), None);
        assert_eq!(parse(&Method::PUT, "channels/c/nixpkgs"), None);
        assert_eq!(parse(&Method::PUT, "channels/../x/y"), None);
    }

    #[test]
    fn staged_nars_and_head_queries() {
        assert_eq!(
            staged_nar_path(&format!("{H}.nar.xz")),
            format!("binary-cache/_uploads/{H}.nar.xz")
        );
        assert!(names_narinfo(Some(&format!("narInfoHash={H}")), H));
        assert!(names_narinfo(Some(&format!("a=b&narInfoHash={H}")), H));
        assert!(!names_narinfo(Some("narInfoHash=x"), H));
        assert!(!names_narinfo(None, H));
        let r = head_answer(StatusCode::OK.into_response(), "text/plain");
        assert_eq!(r.headers()[header::CONTENT_TYPE], "text/plain");
        let r = head_answer(StatusCode::NOT_FOUND.into_response(), "text/plain");
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn stored_paths() {
        assert_eq!(narinfo_path(H), format!("binary-cache/{H}/{H}.narinfo"));
        assert_eq!(
            nar_path(H, &format!("{H}.nar.xz")),
            format!("binary-cache/{H}/{H}.nar.xz")
        );
        assert_eq!(
            release_path("c", "f", "r"),
            "channels/c/f/r/nixexprs.tar.xz"
        );
        assert_eq!(stored_narinfo_hash(&narinfo_path(H)), Some(H));
        assert_eq!(
            stored_narinfo_hash(&format!("/{}", narinfo_path(H))),
            Some(H)
        );
        assert_eq!(stored_narinfo_hash(&format!("{H}.narinfo")), None);
        assert_eq!(
            stored_narinfo_hash(&format!("binary-cache/{H}/other.narinfo")),
            None
        );
    }

    #[test]
    fn store_paths_split_like_parse_drv_name() {
        let p = |s: &str| name_version(&format!("/nix/store/{H}-{s}"));
        assert_eq!(p("epnix-1.2.3"), Some(("epnix".into(), "1.2.3".into())));
        assert_eq!(
            p("hello-world-2.0-man"),
            Some(("hello-world".into(), "2.0-man".into()))
        );
        assert_eq!(p("source"), Some(("source".into(), String::new())));
        assert_eq!(name_version("/nix/store/bad-x-1"), None);
    }

    fn narinfo() -> String {
        format!(
            "StorePath: /nix/store/{H}-epnix-1.2.3\nURL: nar/{H}.nar.xz\nCompression: xz\nNarSize: 120\nReferences: \n"
        )
    }

    #[test]
    fn narinfo_properties_come_from_store_path() {
        let props = narinfo_properties(&narinfo()).unwrap();
        assert_eq!(
            props,
            vec![
                ("nix.name".into(), vec!["epnix".into()]),
                ("nix.version".into(), vec!["1.2.3".into()]),
                (
                    "nix.store.path".into(),
                    vec![format!("/nix/store/{H}-epnix-1.2.3")]
                ),
            ]
        );
        assert_eq!(narinfo_properties("URL: x\n"), None);
        let source = format!("StorePath: /nix/store/{H}-source\n");
        assert_eq!(narinfo_properties(&source).unwrap().len(), 2);
    }

    #[test]
    fn served_narinfo_points_at_the_nar_route_once() {
        let once = served_narinfo(&narinfo(), H);
        assert!(once.contains(&format!("URL: nar/{H}.nar.xz?narInfoHash={H}\n")));
        assert!(once.contains("Compression: xz\n"));
        assert_eq!(served_narinfo(&once, H), once);
    }

    #[test]
    fn channel_releases_and_index() {
        assert_eq!(
            release_of("c", "channels/c/nixpkgs/rel-1/nixexprs.tar.xz"),
            Some(("nixpkgs".into(), "rel-1".into()))
        );
        assert_eq!(
            release_of("c", "channels/cc/nixpkgs/r/nixexprs.tar.xz"),
            None
        );
        assert_eq!(release_of("c", "channels/c/nixpkgs/r/x.tar.xz"), None);
        let html = channel_html(
            "c<",
            &[("f".into(), "rel-2".into()), ("f".into(), "rel-1".into())],
        );
        assert!(html.contains("Latest release: <a href=\"f/rel-2/nixexprs.tar.xz\">rel-2</a>"));
        assert!(html.contains("rel-1"));
        assert!(html.contains("c&lt;"));
        assert!(!channel_html("c", &[]).contains("Latest"));
    }

    #[test]
    fn nix_hooks_are_registered() {
        assert!(hooks::hooks_for("nix").is_some());
    }
}
