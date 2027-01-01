//! PyPI under `/repository/<r>/` (N3.6): the Nexus layout over the native
//! PyPI handler.
//!
//! - Distributions live at `/packages/<project>/<version>/<file>` (and the
//!   PEP 658 sidecar at `<file>.metadata`); the native handler serves them as
//!   `/pypi/<r>/simple/<project>/<file>`, so the dispatcher maps the path
//!   ([`native_path`]).
//! - `/simple/` pages name their files relatively, `../../packages/<p>/<v>/
//!   <file>#sha256=<hex>`, and the root page names its projects `<p>/`; the
//!   native pages use absolute paths on the native mount. The page is asked
//!   for as HTML (Nexus has no PEP 691 JSON) and its anchors rewritten
//!   ([`rewrite_page`]). A hosted page states the sidecar digest
//!   (`data-core-metadata="sha256=..."`, `data-dist-info-metadata`).
//! - A group merges the pages of all its members, in member order, first
//!   file name wins, and serves a file from the first member that has it.
//!   The native group isolates a name a hosted member owns (PEP 708), which
//!   Nexus does not, so the group read walks the members here.
//! - Assets: a native hosted row `<p>/<v>/<file>` and a proxy cache row
//!   `simple/<p>/<file>` show as `/packages/<p>/<v>/<file>`; a hosted wheel
//!   also shows its `.metadata` sidecar ([`asset_rows`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use once_cell::sync::Lazy;
use regex::Regex;
use sha2::Digest;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::handlers::pypi::{extract_metadata_from_wheel, version_from_pypi_filename};
use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

use super::assets::AssetRow;

/// The largest `/simple/` page rewritten in memory.
const MAX_PAGE: usize = 64 << 20;
/// The largest wheel read to hash its sidecar.
const MAX_WHEEL: u64 = 512 << 20;

/// What a read below a PyPI repository asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    /// `/simple/`.
    Root,
    /// `/simple/<project>/`.
    Project(String),
    /// `/simple/index.json` (PEP 691).
    RootJson,
    /// `/simple/<project>/index.json` (PEP 691).
    ProjectJson(String),
    /// `/packages/<project>/[<version>/]<file>`.
    Package { project: String, file: String },
}

/// The read `path` (decoded, leading `/`) names, if any.
pub fn read_of(path: &str) -> Option<Read> {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match segs.as_slice() {
        ["simple"] | ["simple", ""] => Some(Read::Root),
        ["simple", "index.json"] => Some(Read::RootJson),
        ["simple", p, "index.json"] if !p.is_empty() => Some(Read::ProjectJson(p.to_string())),
        ["simple", p] | ["simple", p, ""] if !p.is_empty() => Some(Read::Project(p.to_string())),
        ["packages", p, f] | ["packages", p, _, f] if !p.is_empty() && !f.is_empty() => {
            Some(Read::Package {
                project: p.to_string(),
                file: f.to_string(),
            })
        }
        _ => None,
    }
}

/// The native path (below the native repository mount) of the Nexus `path`
/// (as sent, leading `/`): `/packages/<p>/[<v>/]<f>` → `/simple/<p>/<f>`.
pub fn native_path(path: &str) -> String {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match segs.as_slice() {
        ["packages", p, f] | ["packages", p, _, f] if !p.is_empty() && !f.is_empty() => {
            format!("/simple/{p}/{f}")
        }
        _ => path.to_string(),
    }
}

/// The Nexus path (no leading `/`) of a file of `project`: `packages/<p>/<v>/<f>`
/// (`packages/<p>/<f>` when the file name states no version).
pub fn package_path(project: &str, file: &str) -> String {
    let dist = file.strip_suffix(".metadata").unwrap_or(file);
    match version_from_pypi_filename(dist) {
        Some(v) => format!("packages/{project}/{v}/{file}"),
        None => format!("packages/{project}/{file}"),
    }
}

/// The Nexus path of a native artifact path (no leading `/`, as stored).
pub fn asset_path(native: &str) -> String {
    let bare = native.trim_start_matches('/');
    if bare.starts_with("packages/") {
        return bare.to_string();
    }
    let segs: Vec<&str> = bare.split('/').collect();
    let (project, file) = match segs.as_slice() {
        ["simple", p, f] | [p, _, f] => (*p, *f),
        _ => return bare.to_string(),
    };
    let dist = file.strip_suffix(".metadata").unwrap_or(file);
    if project.is_empty() || version_from_pypi_filename(dist).is_none() {
        return bare.to_string();
    }
    package_path(project, file)
}

/// One anchor of a `/simple/` page, as the native page wrote it (attribute
/// values still HTML-escaped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub href: String,
    /// The other attributes, with their leading space.
    pub attrs: String,
    pub text: String,
}

static ANCHOR: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)<a\s([^>]*?)>(.*?)</a>"#).expect("anchor regex"));
static HREF: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)\s*\bhref\s*=\s*"([^"]*)""#).expect("href regex"));
static CORE_TRUE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)\s*\bdata-(?:core|dist-info)-metadata\s*=\s*"[^"]*""#).expect("meta regex")
});

/// The anchors of a `/simple/` page.
pub fn anchors(html: &str) -> Vec<Anchor> {
    ANCHOR
        .captures_iter(html)
        .filter_map(|c| {
            let inner = c.get(1)?.as_str();
            let href = HREF.captures(inner)?.get(1)?.as_str().to_string();
            let attrs = HREF.replace(inner, "").trim_end().to_string();
            let attrs = if attrs.is_empty() {
                String::new()
            } else {
                format!(" {}", attrs.trim_start())
            };
            Some(Anchor {
                href,
                attrs,
                text: c.get(2)?.as_str().trim().to_string(),
            })
        })
        .collect()
}

/// The native mount prefix of the `/simple/` pages of `repo`.
pub fn simple_mount(repo: &str) -> String {
    format!("/pypi/{repo}/simple/")
}

/// The Nexus href of a native `href` below `mount` (`/pypi/<r>/simple/`):
/// on the root page `<p>/`, on a project page
/// `../../packages/<p>/<v>/<file>#<fragment>`. `None` for anything else.
pub fn nexus_href(href: &str, mount: &str, root: bool) -> Option<String> {
    let at = href.find(mount)?;
    let rest = &href[at + mount.len()..];
    let (path, fragment) = match rest.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (rest, None),
    };
    let path = path.split('?').next().unwrap_or(path);
    let mut segs = path.split('/');
    let project = segs.next().filter(|p| !p.is_empty())?;
    if root {
        return Some(format!("{project}/"));
    }
    let file = segs.next().filter(|f| !f.is_empty())?;
    let mut out = format!("../../{}", package_path(project, file));
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
}

/// The `sha256=` digest a file anchor's href pins.
pub fn pinned_sha256(href: &str) -> Option<&str> {
    let (_, frag) = href.split_once('#')?;
    frag.strip_prefix("sha256=")
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// One anchor in the Nexus form: href rewritten, the sidecar digest stated
/// when `metadata` knows it (keyed by the pinned file digest).
fn render_anchor(a: &Anchor, href: &str, metadata: &HashMap<String, String>, root: bool) -> String {
    let mut attrs = a.attrs.clone();
    if !root {
        let had = CORE_TRUE.is_match(&attrs);
        let known = pinned_sha256(&a.href).and_then(|h| metadata.get(h));
        if let Some(sha) = known {
            attrs = CORE_TRUE.replace_all(&attrs, "").into_owned();
            attrs.push_str(&format!(
                " data-core-metadata=\"sha256={sha}\" data-dist-info-metadata=\"sha256={sha}\""
            ));
        } else if had && !attrs.contains("data-dist-info-metadata") {
            let core = CORE_TRUE
                .find(&attrs)
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();
            let value = core.split_once('=').map(|(_, v)| v).unwrap_or("\"true\"");
            attrs.push_str(&format!(" data-dist-info-metadata={value}"));
        }
    }
    format!("<a href=\"{href}\"{attrs}>{}</a><br/>\n", a.text)
}

/// A whole Nexus `/simple/` page of `anchors` (already in Nexus form).
pub fn page(title: &str, anchors: &[String]) -> String {
    let mut html = String::from("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n");
    html.push_str(&format!(
        "<title>{title}</title>\n<meta name=\"api-version\" value=\"2\"/>\n</head>\n<body>\n"
    ));
    html.push_str(&format!("<h1>{title}</h1>\n"));
    for a in anchors {
        html.push_str(a);
    }
    html.push_str("</body>\n</html>\n");
    html
}

fn title(read: &Read) -> String {
    match read {
        Read::Project(p) => format!("Links for {}", html_escape(p)),
        _ => "Simple index".to_string(),
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The Nexus anchors of one native page of the repository `repo`, files not
/// in `seen` (which collects their names).
fn page_anchors(
    html: &str,
    repo: &str,
    root: bool,
    metadata: &HashMap<String, String>,
    seen: &mut HashSet<String>,
) -> Vec<String> {
    let mount = simple_mount(repo);
    anchors(html)
        .into_iter()
        .filter_map(|a| {
            let href = nexus_href(&a.href, &mount, root)?;
            seen.insert(a.text.clone())
                .then(|| render_anchor(&a, &href, metadata, root))
        })
        .collect()
}

/// Rewrites the native page `html` of `repo` into the Nexus page.
pub fn rewrite_page(
    html: &str,
    repo: &str,
    read: &Read,
    metadata: &HashMap<String, String>,
) -> String {
    let root = *read == Read::Root;
    let anchors = page_anchors(html, repo, root, metadata, &mut HashSet::new());
    page(&title(read), &anchors)
}

/// Prepares a page request for the native handler: HTML only, uncompressed,
/// unconditional (the page is rewritten, so the native validators do not
/// describe it).
pub fn prepare_page_request(request: &mut Request) {
    let h = request.headers_mut();
    h.remove(header::ACCEPT_ENCODING);
    h.remove(header::IF_NONE_MATCH);
    h.remove(header::IF_MODIFIED_SINCE);
    h.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
}

async fn body_text(response: Response) -> Option<(axum::http::response::Parts, String)> {
    if response.headers().contains_key(header::CONTENT_ENCODING) {
        return None;
    }
    let (parts, body) = response.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a simple-index HTML page the native handler built, capped at MAX_PAGE
    // (64 MiB) (#1608)
    let bytes = axum::body::to_bytes(body, MAX_PAGE).await.ok()?;
    Some((parts, String::from_utf8_lossy(&bytes).into_owned()))
}

fn html_response(status: StatusCode, html: String, head: bool) -> Response {
    let len = html.len();
    let body = if head {
        Body::empty()
    } else {
        Body::from(html)
    };
    let mut resp = (status, body).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(super::pypi_index::HTML_TYPE),
    );
    if let Ok(v) = HeaderValue::from_str(&len.to_string()) {
        h.insert(header::CONTENT_LENGTH, v);
    }
    resp
}

/// The native answer for a page of a hosted or proxy repository in Nexus
/// form; anything but a `200` HTML page goes back unchanged.
pub(crate) async fn rewrite_response(
    state: &SharedState,
    repo: &Resolved,
    read: &Read,
    method: &Method,
    response: Response,
) -> Response {
    let is_html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("html"));
    if response.status() != StatusCode::OK
        || !is_html
        || !matches!(read, Read::Root | Read::Project(_))
    {
        return response;
    }
    let Some((parts, html)) = body_text(response).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let metadata = if repo.kind == NexusType::Hosted && *read != Read::Root {
        hosted_metadata(state, repo, &html).await
    } else {
        HashMap::new()
    };
    let rewritten = rewrite_page(&html, &repo.repo.key, read, &metadata);
    let mut resp = html_response(parts.status, rewritten, *method == Method::HEAD);
    for name in [header::CACHE_CONTROL, header::LAST_MODIFIED] {
        if let Some(v) = parts.headers.get(&name) {
            resp.headers_mut().insert(name, v.clone());
        }
    }
    resp
}

/// The digests of a wheel's sidecar: `(size, sha256, md5, sha1, sha512)`.
#[derive(Debug, Clone)]
pub struct Sidecar {
    pub size: i64,
    pub sha256: String,
    pub md5: String,
    pub sha1: String,
    pub sha512: String,
}

impl Sidecar {
    pub fn of(text: &[u8]) -> Self {
        let mut d = super::assets::Digests::default();
        d.update(text);
        let (md5, sha1, sha512) = d.finish();
        Self {
            size: text.len() as i64,
            sha256: hex::encode(sha2::Sha256::digest(text)),
            md5,
            sha1,
            sha512,
        }
    }
}

/// Sidecars by wheel sha256 (content addressed, so never stale).
fn sidecar_cache() -> &'static moka::future::Cache<String, Arc<Sidecar>> {
    static CACHE: OnceLock<moka::future::Cache<String, Arc<Sidecar>>> = OnceLock::new();
    CACHE.get_or_init(|| moka::future::Cache::builder().max_capacity(20_000).build())
}

/// The sidecar of the wheel `sha256` stored at `storage_key` of `repo`.
pub(crate) async fn sidecar(
    state: &SharedState,
    repo: &Resolved,
    storage_key: &str,
    sha256: &str,
) -> Option<Arc<Sidecar>> {
    let cache = sidecar_cache();
    if let Some(hit) = cache.get(sha256).await {
        return Some(hit);
    }
    let storage = state.storage_for_repo(&repo.repo.storage_location()).ok()?;
    let bytes: Bytes = match storage.get(storage_key).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(key = %storage_key, error = %e, "nexus pypi: wheel unreadable");
            return None;
        }
    };
    if bytes.len() as u64 > MAX_WHEEL {
        return None;
    }
    let text = tokio::task::spawn_blocking(move || extract_metadata_from_wheel(&bytes))
        .await
        .ok()??;
    let found = Arc::new(Sidecar::of(text.as_bytes()));
    cache.insert(sha256.to_string(), found.clone()).await;
    Some(found)
}

/// Sidecar sha256s by wheel sha256 for the wheels a hosted page lists.
async fn hosted_metadata(
    state: &SharedState,
    repo: &Resolved,
    html: &str,
) -> HashMap<String, String> {
    let wanted: Vec<String> = anchors(html)
        .iter()
        .filter(|a| a.text.ends_with(".whl"))
        .filter_map(|a| pinned_sha256(&a.href).map(str::to_lowercase))
        .collect();
    if wanted.is_empty() {
        return HashMap::new();
    }
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT DISTINCT ON (lower(checksum_sha256)) lower(checksum_sha256), storage_key \
         FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND lower(checksum_sha256) = ANY($2)",
    )
    .bind(repo.repo.id)
    .bind(&wanted)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let mut out = HashMap::new();
    for (sha, key) in rows {
        if let Some(s) = sidecar(state, repo, &key, &sha).await {
            out.insert(sha, s.sha256.clone());
        }
    }
    out
}

/// The live assets of a PyPI repository in Nexus form: paths moved below
/// `packages/`, a hosted wheel followed by its `.metadata` sidecar.
pub(crate) async fn asset_rows(
    state: &SharedState,
    repo: &Resolved,
    rows: Vec<AssetRow>,
) -> Vec<AssetRow> {
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let forms = super::pypi_hosted::forms(&state.db, &ids).await;
    let mut out = Vec::with_capacity(rows.len());
    for mut row in rows {
        let native = row.path.clone();
        row.path = asset_path(&native);
        if let Some((sent, form)) = forms.get(&row.id) {
            row.attributes = Some(serde_json::json!({
                "name": sent,
                "version": row.version.clone().unwrap_or_default(),
            }));
            row.search_attributes = Some(form.clone());
        }
        let wheel = repo.kind == NexusType::Hosted
            && row.path.starts_with("packages/")
            && row.path.ends_with(".whl");
        let extra = if wheel {
            let sha = row.checksum_sha256.trim().to_lowercase();
            sidecar(state, repo, &row.storage_key, &sha)
                .await
                .map(|s| sidecar_row(&row, &s))
        } else {
            None
        };
        out.push(row);
        out.extend(extra);
    }
    out.sort_by(|a, b| a.path.cmp(&b.path).then(a.id.cmp(&b.id)));
    out
}

/// The asset row of a wheel's `.metadata` sidecar.
pub fn sidecar_row(wheel: &AssetRow, s: &Sidecar) -> AssetRow {
    AssetRow {
        id: Uuid::new_v5(&wheel.id, b"nexus-pypi-metadata"),
        path: format!("{}.metadata", wheel.path),
        size_bytes: s.size,
        checksum_sha256: s.sha256.clone(),
        checksum_md5: Some(s.md5.clone()),
        checksum_sha1: Some(s.sha1.clone()),
        checksum_sha512: Some(s.sha512.clone()),
        content_type: "text/plain".to_string(),
        ..wheel.clone()
    }
}

/// Whether `id` is a sidecar's derived id (UUID v5), not a native row.
pub fn is_sidecar(id: Uuid) -> bool {
    id.get_version_num() == 5
}

/// A request like `parts` (authentication, query) at the native `uri`.
fn member_request(
    parts: &axum::http::request::Parts,
    method: &Method,
    uri: &str,
) -> Result<Request, Response> {
    super::npm::request_like(parts, method.clone(), uri, Bytes::new())
}

async fn send(native: &axum::Router, req: Request) -> Response {
    match native.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    }
}

/// A `GET`/`HEAD` of a file on the group `repo`: the file from the first
/// member that has it (its pages are built by `pypi_hosted`).
pub(crate) async fn group_read(
    native: &axum::Router,
    repo: &Resolved,
    method: &Method,
    read: &Read,
    request: Request,
) -> Response {
    let Read::Package { project, file } = read else {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    };
    let (parts, _) = request.into_parts();
    for m in repo.members() {
        let uri = format!(
            "/pypi/{}/simple/{}/{}",
            urlencoding::encode(m),
            urlencoding::encode(project),
            urlencoding::encode(file)
        );
        let Ok(req) = member_request(&parts, method, &uri) else {
            continue;
        };
        let resp = send(native, req).await;
        if resp.status() != StatusCode::NOT_FOUND
            && !resp.status().is_server_error()
            && resp.status() != StatusCode::FORBIDDEN
            && resp.status() != StatusCode::UNAUTHORIZED
        {
            return finish_read(method, &format!("/packages/{project}/{file}"), resp);
        }
    }
    NexusError::html(StatusCode::NOT_FOUND).into_response()
}

/// The stored (native) path of a hosted file read at the Nexus `path`
/// (`/packages/<p>/<v>/<file>` → `<p>/<v>/<file>`); `None` for anything
/// else (pages, sidecars).
pub fn stored_path(path: &str) -> Option<String> {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match segs.as_slice() {
        ["packages", p, v, f]
            if !p.is_empty() && !v.is_empty() && !f.is_empty() && !f.ends_with(".metadata") =>
        {
            Some(format!("{p}/{v}/{f}"))
        }
        _ => None,
    }
}

/// A successful read of a `.metadata` sidecar is `application/octet-stream`.
pub fn finish_read(method: &Method, path: &str, mut response: Response) -> Response {
    if matches!(*method, Method::GET | Method::HEAD)
        && path.ends_with(".metadata")
        && response.status() == StatusCode::OK
    {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
    }
    response
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "9019f3fbc39daadba259af9e242de1908c1ab3c8444e1416c3500dbd6dfc8153";

    #[test]
    fn reads_and_native_paths() {
        assert_eq!(read_of("/simple/"), Some(Read::Root));
        assert_eq!(read_of("/simple"), Some(Read::Root));
        assert_eq!(read_of("/simple/a-b/"), Some(Read::Project("a-b".into())));
        assert_eq!(
            read_of("/packages/a/1.0/a-1.0.tar.gz"),
            Some(Read::Package {
                project: "a".into(),
                file: "a-1.0.tar.gz".into()
            })
        );
        assert_eq!(read_of("/"), None);
        assert_eq!(read_of("/packages/a/"), None);
        assert_eq!(
            native_path("/packages/a/1.0/a-1.0-py3-none-any.whl.metadata"),
            "/simple/a/a-1.0-py3-none-any.whl.metadata"
        );
        assert_eq!(native_path("/simple/a/"), "/simple/a/");
        assert_eq!(native_path("/"), "/");
    }

    #[test]
    fn asset_paths_move_below_packages() {
        assert_eq!(
            asset_path("scr-hello/1.0.0/scr_hello-1.0.0-py3-none-any.whl"),
            "packages/scr-hello/1.0.0/scr_hello-1.0.0-py3-none-any.whl"
        );
        assert_eq!(
            asset_path("simple/scr-hello/scr_hello-1.0.0-py3-none-any.whl"),
            "packages/scr-hello/1.0.0/scr_hello-1.0.0-py3-none-any.whl"
        );
        assert_eq!(asset_path("simple/scr-hello/"), "simple/scr-hello/");
        assert_eq!(
            asset_path("simple/x/index.v1+json"),
            "simple/x/index.v1+json"
        );
        assert_eq!(asset_path("packages/a/1/a-1.zip"), "packages/a/1/a-1.zip");
    }

    #[test]
    fn hrefs_become_relative() {
        let m = simple_mount("r");
        assert_eq!(
            nexus_href("/pypi/r/simple/a-b/", &m, true).as_deref(),
            Some("a-b/")
        );
        assert_eq!(
            nexus_href(
                &format!("/pypi/r/simple/a-b/a_b-2.0-py3-none-any.whl#sha256={SHA}"),
                &m,
                false
            ),
            Some(format!(
                "../../packages/a-b/2.0/a_b-2.0-py3-none-any.whl#sha256={SHA}"
            ))
        );
        assert_eq!(
            nexus_href("http://h/pypi/r/simple/a/a-1.0.tar.gz", &m, false).as_deref(),
            Some("../../packages/a/1.0/a-1.0.tar.gz")
        );
        assert_eq!(nexus_href("/pypi/other/simple/a/", &m, true), None);
    }

    #[test]
    fn hosted_page_states_the_sidecar_digest() {
        let html = format!(
            "<html><body><h1>Links for a</h1>\n<a href=\"/pypi/r/simple/a/a-1.0-py3-none-any.whl#sha256={SHA}\" data-upload-time=\"x\" data-core-metadata=\"true\">a-1.0-py3-none-any.whl</a><br/>\n</body></html>"
        );
        let meta = HashMap::from([(SHA.to_string(), "f".repeat(64))]);
        let out = rewrite_page(&html, "r", &Read::Project("a".into()), &meta);
        assert!(out.contains(&format!(
            "href=\"../../packages/a/1.0/a-1.0-py3-none-any.whl#sha256={SHA}\""
        )));
        assert!(out.contains(&format!("data-core-metadata=\"sha256={}\"", "f".repeat(64))));
        assert!(out.contains(&format!(
            "data-dist-info-metadata=\"sha256={}\"",
            "f".repeat(64)
        )));
        assert!(!out.contains("\"true\""));
        assert!(out.contains("data-upload-time=\"x\""));
        assert!(!out.contains("/pypi/"));
        // Without a known digest the boolean form is kept and mirrored.
        let out = rewrite_page(&html, "r", &Read::Project("a".into()), &HashMap::new());
        assert!(out.contains("data-core-metadata=\"true\" data-dist-info-metadata=\"true\""));
    }

    #[test]
    fn root_page_and_merge_dedupe() {
        let a = "<a href=\"/pypi/m1/simple/x/\">x</a><br/><a href=\"/pypi/m1/simple/y/\">y</a>";
        let b = "<a href=\"/pypi/m2/simple/y/\">y</a><a href=\"/pypi/m2/simple/z/\">z</a>";
        let mut seen = HashSet::new();
        let mut all = page_anchors(a, "m1", true, &HashMap::new(), &mut seen);
        all.extend(page_anchors(b, "m2", true, &HashMap::new(), &mut seen));
        assert_eq!(all.len(), 3);
        let html = page("Simple Index", &all);
        assert!(html.contains("<a href=\"x/\">x</a>"));
        assert!(html.contains("<a href=\"z/\">z</a>"));
    }

    #[test]
    fn pinned_digest_and_sidecar_row() {
        assert_eq!(pinned_sha256(&format!("x#sha256={SHA}")), Some(SHA));
        assert_eq!(pinned_sha256("x#md5=abc"), None);
        let s = Sidecar::of(b"Name: a\n");
        assert_eq!(s.size, 8);
        let wheel =
            crate::compat::nexus::content::assets::tests::row("packages/a/1/a-1-py3-none-any.whl");
        let row = sidecar_row(&wheel, &s);
        assert_eq!(row.path, "packages/a/1/a-1-py3-none-any.whl.metadata");
        assert_eq!(row.checksum_sha256, s.sha256);
        assert_ne!(row.id, wheel.id);
        assert!(is_sidecar(row.id));
        assert!(!is_sidecar(wheel.id));
    }
}
