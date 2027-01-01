//! Content-URL extras of a local repository (compat plan 3.5):
//! the HTML folder index (REQ-AF-STORAGE-006), the SHA-1 `ETag`
//! (REQ-AF-STORAGE-007) and the checksum sidecar paths `<file>.sha256`,
//! `.sha1`, `.md5` (REQ-AF-STORAGE-008).
//!
//! Sidecars are never stored as items: a `.sha256` is computed from the
//! recorded digest, `.sha1`/`.md5` are served only when the client supplied
//! that checksum (`X-Checksum-*` on deploy, or a `PUT` of the sidecar), as
//! kept in `compat_client_checksums`. A stored file whose name ends in a
//! checksum extension always wins over the sidecar view.

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};

use super::deploy::{self, Declared};
use super::rewrite::RepoKind;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;

/// Most rows a folder index reads.
const INDEX_CAP: i64 = 100_000;

/// A checksum sidecar extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sidecar {
    Sha256,
    Sha1,
    Md5,
}

impl Sidecar {
    /// `(base path, kind)` when `path` ends in a checksum extension.
    pub fn split(path: &str) -> Option<(&str, Self)> {
        [
            (".sha256", Self::Sha256),
            (".sha1", Self::Sha1),
            (".md5", Self::Md5),
        ]
        .into_iter()
        .find_map(|(ext, kind)| {
            path.strip_suffix(ext)
                .filter(|b| !b.is_empty() && !b.ends_with('/'))
                .map(|b| (b, kind))
        })
    }

    fn column(self) -> Option<&'static str> {
        match self {
            Self::Sha256 => None,
            Self::Sha1 => Some("sha1"),
            Self::Md5 => Some("md5"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "SHA-256",
            Self::Sha1 => "SHA-1",
            Self::Md5 => "MD5",
        }
    }

    fn expected(len: usize) -> Option<Self> {
        match len {
            64 => Some(Self::Sha256),
            40 => Some(Self::Sha1),
            32 => Some(Self::Md5),
            _ => None,
        }
    }
}

/// Whether the extras apply: local repositories other than the container
/// formats (their tree is a synthetic image layout); sidecars additionally
/// skip the Maven family, whose native layer stores its checksum files.
fn applies(repo: Option<&RepoKind>, sidecar: bool) -> bool {
    repo.is_some_and(|r| {
        r.repo_type == "local"
            && !super::super::oci_storage::is_container_format(&r.format)
            && !(sidecar && matches!(r.format.as_str(), "maven" | "gradle" | "ivy" | "sbt"))
    })
}

/// Whether a request asks for an HTML page: its `Accept` names
/// `text/html`, as a browser's navigation does and package clients do not.
pub fn wants_html(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.to_ascii_lowercase().contains("text/html"))
}

/// Whether the folder index of any other repository (remote, virtual,
/// federated, container) answers: only a browser asking for HTML gets it,
/// so a package client's folder request still reaches the native route.
fn browses(repo: Option<&RepoKind>, html: bool) -> bool {
    html && repo.is_some() && !applies(repo, false)
}

/// Whether [`read`] (GET/HEAD) or [`put_sidecar`] (PUT) may answer the
/// request itself: a folder URL or a sidecar path of a local repository,
/// or a folder URL of any repository that a browser asks for as HTML
/// (`html`, see [`wants_html`]). The dispatcher authorises such a request
/// before handing it here, since these answers are given before the native
/// route's permission check.
pub fn intercepts(
    method: &Method,
    repo: Option<&RepoKind>,
    raw_path: &str,
    path: &str,
    html: bool,
) -> bool {
    let sidecar = Sidecar::split(path).is_some();
    match *method {
        Method::GET | Method::HEAD => {
            let folder = raw_path.is_empty() || raw_path.ends_with('/');
            (folder && (applies(repo, false) || browses(repo, html)))
                || (!folder && sidecar && applies(repo, true))
        }
        Method::PUT => sidecar && applies(repo, true),
        _ => false,
    }
}

/// GET/HEAD: the folder index for a URL ending in `/`, or a checksum
/// sidecar. `None` leaves the read to the native route. `user` is the
/// authorised caller; the index of a repository other than a plain local
/// one is built through the storage API's listing, which needs one.
#[allow(clippy::too_many_arguments)]
pub async fn read(
    state: &SharedState,
    method: &Method,
    repo: Option<&RepoKind>,
    key: &str,
    raw_path: &str,
    path: &str,
    html: bool,
    user: Option<&AuthExtension>,
) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let response = if raw_path.is_empty() || raw_path.ends_with('/') {
        if applies(repo, false) {
            folder_index(state, key, path.trim_matches('/')).await?
        } else if browses(repo, html) {
            browse_index(state, user?, key, path.trim_matches('/')).await?
        } else {
            return None;
        }
    } else {
        let (base, kind) = Sidecar::split(path)?;
        if !applies(repo, true) || deploy::find_item(state, key, path).await.is_some() {
            return None;
        }
        serve_sidecar(state, key, base, kind).await?
    };
    Some(if *method == Method::HEAD {
        let (parts, _) = response.into_parts();
        Response::from_parts(parts, Body::empty())
    } else {
        response
    })
}

/// `PUT <file>.<sha1|md5|sha256>`: verify the value against the stored
/// file and remember it as the client checksum. `Err` hands the request back
/// to the native deploy (not a sidecar, or the base file is missing). The
/// body is read up to the 64 KiB error-body cap.
pub async fn put_sidecar(
    state: &SharedState,
    repo: Option<&RepoKind>,
    key: &str,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some((base, kind)) = Sidecar::split(path) else {
        return Err(Box::new(request));
    };
    if !applies(repo, true) || deploy::find_item(state, key, path).await.is_some() {
        return Err(Box::new(request));
    }
    let Some(item) = deploy::find_item(state, key, base).await else {
        return Err(Box::new(request));
    };
    let Some(body) = super::read_capped(request.into_body()).await else {
        return Ok(ArtifactoryError::bad_request("Checksum file is too large").into_response());
    };
    let sent = sidecar_value(&body);
    let actual = match kind {
        Sidecar::Sha256 => Some(item.sha256.trim().to_string()),
        Sidecar::Sha1 => item.sha1.as_deref().map(|s| s.trim().to_string()),
        Sidecar::Md5 => item.md5.as_deref().map(|s| s.trim().to_string()),
    };
    Ok(match (sent, actual) {
        (Some(sent), Some(actual)) if sent.eq_ignore_ascii_case(&actual) => {
            if let Some(col) = kind.column() {
                if let Err(e) = remember(&state.db, key, base, col, &sent).await {
                    tracing::warn!(error = %e, "client checksum not recorded");
                }
            }
            StatusCode::CREATED.into_response()
        }
        (sent, actual) => ArtifactoryError::new(
            StatusCode::CONFLICT,
            format!(
                "Checksum policy rejected the {} checksum of '{key}/{base}': received '{}' but \
                 the content has '{}'",
                kind.name(),
                sent.unwrap_or_default(),
                actual.unwrap_or_default()
            ),
        )
        .into_response(),
    })
}

/// After a successful deploy: keep the `X-Checksum-Sha1/-Md5` the client
/// sent (`declared` was already checked against the content by the deploy).
pub async fn record_declared(state: &SharedState, key: &str, path: &str, declared: &Declared) {
    for (col, value) in [("sha1", &declared.sha1), ("md5", &declared.md5)] {
        if let Some(v) = value {
            if let Err(e) = remember(&state.db, key, path, col, v).await {
                tracing::warn!(error = %e, "client checksum not recorded");
            }
        }
    }
}

/// The `ETag` of a file read is its SHA-1 (REQ-AF-STORAGE-007), when known.
pub fn etag_sha1(headers: &mut HeaderMap) {
    let Some(sha1) = headers.get("x-checksum-sha1").cloned() else {
        return;
    };
    headers.insert(header::ETAG, sha1);
}

/// An HTTP date (`Last-Modified`, REQ-AF-STORAGE-007).
pub fn http_date(t: DateTime<Utc>) -> String {
    t.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// A hex digest from the start of a sidecar body (`<hex>` or `<hex>  name`).
fn sidecar_value(body: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(body).ok()?;
    let first = text.split_whitespace().next()?;
    (Sidecar::expected(first.len()).is_some() && first.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| first.to_ascii_lowercase())
}

async fn remember(
    db: &arsenal_store::StorePool,
    key: &str,
    path: &str,
    column: &'static str,
    value: &str,
) -> Result<(), arsenal_store::Error> {
    let value = value.trim().to_ascii_lowercase();
    let (sha1, md5) = match column {
        "sha1" => (Some(value), None),
        _ => (None, Some(value)),
    };
    // The row belongs to the content stored at `path` now (its SHA-256):
    // a value kept for other content is replaced, not merged (M7).
    arsenal_store::query(
        "INSERT INTO compat_client_checksums AS c (repository_id, path, sha1, md5, sha256) \
         SELECT r.id, $2, $3, $4, btrim(a.checksum_sha256::text) \
         FROM repositories r JOIN artifacts a ON a.repository_id = r.id \
          AND btrim(a.path, '/') = $2 AND a.is_deleted = false \
         WHERE r.key = $1 \
         ON CONFLICT (repository_id, path) DO UPDATE SET \
           sha1 = CASE WHEN c.sha256 IS DISTINCT FROM EXCLUDED.sha256 THEN EXCLUDED.sha1 \
                  ELSE COALESCE(EXCLUDED.sha1, c.sha1) END, \
           md5 = CASE WHEN c.sha256 IS DISTINCT FROM EXCLUDED.sha256 THEN EXCLUDED.md5 \
                 ELSE COALESCE(EXCLUDED.md5, c.md5) END, \
           sha256 = EXCLUDED.sha256, updated_at = now()",
    )
    .bind(key)
    .bind(path.trim_matches('/'))
    .bind(sha1)
    .bind(md5)
    .execute(db)
    .await
    .map(|_| ())
}

async fn serve_sidecar(
    state: &SharedState,
    key: &str,
    base: &str,
    kind: Sidecar,
) -> Option<Response> {
    let item = deploy::find_item(state, key, base).await?;
    let value = match kind.column() {
        None => Some(item.sha256.trim().to_string()),
        Some(col) => {
            let row: Option<(Option<String>, Option<String>)> = arsenal_store::query_as(
                "SELECT c.sha1, c.md5 FROM compat_client_checksums c \
                 JOIN repositories r ON r.id = c.repository_id \
                 WHERE r.key = $1 AND btrim(c.path, '/') = $2 AND c.sha256 = $3",
            )
            .bind(key)
            .bind(base.trim_matches('/'))
            .bind(item.sha256.trim())
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
            row.and_then(|(sha1, md5)| if col == "sha1" { sha1 } else { md5 })
        }
    };
    Some(match value {
        Some(v) => text(StatusCode::OK, "text/plain", v),
        None => ArtifactoryError::not_found(format!(
            "Checksum not found: {} of '{key}/{}' was not supplied by the client",
            kind.name(),
            base.trim_start_matches('/')
        ))
        .into_response(),
    })
}

/// One entry of a folder index.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub folder: bool,
    pub modified: Option<DateTime<Utc>>,
    pub size: Option<i64>,
}

async fn folder_index(state: &SharedState, key: &str, folder: &str) -> Option<Response> {
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let rows: Vec<(String, i64, DateTime<Utc>)> = arsenal_store::query_as(
        "SELECT a.path, a.size_bytes, a.updated_at FROM artifacts a \
         JOIN repositories r ON r.id = a.repository_id \
         WHERE r.key = $1 AND a.is_deleted = false \
           AND left(btrim(a.path, '/'), length($2)) = $2 \
         ORDER BY a.path LIMIT $3",
    )
    .bind(key)
    .bind(&prefix)
    .bind(INDEX_CAP)
    .fetch_all(&state.db)
    .await
    .ok()?;
    if rows.is_empty() && !folder.is_empty() {
        return None;
    }
    let entries = entries(&prefix, &rows);
    Some(text(
        StatusCode::OK,
        "text/html; charset=utf-8",
        render(key, folder, &entries),
    ))
}

/// The folder index of a remote, virtual, federated or container
/// repository: the storage API's one-level listing as an "Index of" page.
/// A remote lists what it has cached and names its upstream.
async fn browse_index(
    state: &SharedState,
    user: &AuthExtension,
    key: &str,
    folder: &str,
) -> Option<Response> {
    let listing = crate::compat::storage::folder_listing(state, user, key, folder)
        .await
        .ok()??;
    let mut entries: Vec<Entry> = listing
        .entries
        .iter()
        .map(|e| Entry {
            name: e.rel.clone(),
            folder: e.folder,
            modified: e.item.as_ref().map(|i| i.created),
            size: e.item.as_ref().map(|i| i.size),
        })
        .collect();
    // Folders first, then files, each by name (as the local index).
    entries.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.cmp(&b.name)));
    let note = listing
        .upstream
        .as_deref()
        .map(|u| format!("Remote repository: only cached items are listed. Upstream: {u}"));
    Some(text(
        StatusCode::OK,
        "text/html; charset=utf-8",
        render_with_note(key, folder, &entries, note.as_deref()),
    ))
}

/// The immediate children below `prefix` (`""` or `"<folder>/"`), folders
/// first by name then files, a folder winning over a file of its name.
pub fn entries(prefix: &str, rows: &[(String, i64, DateTime<Utc>)]) -> Vec<Entry> {
    let mut out: std::collections::BTreeMap<String, Entry> = Default::default();
    for (path, size, modified) in rows {
        let Some(rest) = path.trim_matches('/').strip_prefix(prefix) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        match rest.split_once('/') {
            Some((name, _)) => {
                let e = out.entry(name.to_string()).or_insert(Entry {
                    name: name.to_string(),
                    folder: true,
                    modified: None,
                    size: None,
                });
                *e = Entry {
                    folder: true,
                    size: None,
                    modified: e.modified.max(Some(*modified)),
                    ..e.clone()
                };
            }
            None => {
                out.entry(rest.to_string()).or_insert(Entry {
                    name: rest.to_string(),
                    folder: false,
                    modified: Some(*modified),
                    size: Some(*size),
                });
            }
        }
    }
    let (mut folders, files): (Vec<Entry>, Vec<Entry>) = out.into_values().partition(|e| e.folder);
    folders.extend(files);
    folders
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The Artifactory-style "Index of" page.
pub fn render(key: &str, folder: &str, entries: &[Entry]) -> String {
    render_with_note(key, folder, entries, None)
}

/// [`render`] with an optional line of explanation above the listing.
pub fn render_with_note(key: &str, folder: &str, entries: &[Entry], note: Option<&str>) -> String {
    let note = note
        .map(|n| format!("<p>{}</p>\n", escape(n)))
        .unwrap_or_default();
    let title = escape(&format!("{key}/{folder}"));
    let mut rows = String::from("<a href=\"../\">../</a>\n");
    for e in entries {
        let shown = if e.folder {
            format!("{}/", e.name)
        } else {
            e.name.clone()
        };
        let href = format!(
            "{}{}",
            urlencoding::encode(&e.name),
            if e.folder { "/" } else { "" }
        );
        let modified = e
            .modified
            .map(|m| m.format("%d-%b-%Y %H:%M").to_string())
            .unwrap_or_else(|| "-".into());
        let size = e.size.map(|s| s.to_string()).unwrap_or_else(|| "-".into());
        let pad = 50usize.saturating_sub(shown.chars().count()).max(1);
        rows.push_str(&format!(
            "<a href=\"{}\">{}</a>{}{modified}  {size}\n",
            escape(&href),
            escape(&shown),
            " ".repeat(pad)
        ));
    }
    format!(
        "<!DOCTYPE html>\n<html>\n<head><meta name=\"robots\" content=\"noindex\" />\n\
         <title>Index of {title}</title>\n</head>\n<body>\n<h1>Index of {title}</h1>\n\
         {note}<pre>Name    Last modified      Size</pre><hr/>\n<pre>{rows}</pre>\n<hr/>\
         <address style=\"font-size:small;\">Indentia Arsenal Server - www.indentia.ai</address></body></html>\n"
    )
}

fn text(status: StatusCode, content_type: &'static str, body: String) -> Response {
    let mut out = (status, body).into_response();
    out.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn kind(format: &str, repo_type: &str) -> RepoKind {
        RepoKind {
            format: format.into(),
            repo_type: repo_type.into(),
        }
    }

    #[test]
    fn intercepts_only_folder_and_sidecar_requests_of_local_repos() {
        let local = kind("generic", "local");
        let remote = kind("generic", "remote");
        let maven = kind("maven", "local");
        let l = Some(&local);
        assert!(intercepts(&Method::GET, l, "", "", false));
        assert!(intercepts(&Method::GET, l, "dir/", "dir/", false));
        assert!(intercepts(
            &Method::HEAD,
            l,
            "f.bin.sha256",
            "f.bin.sha256",
            false
        ));
        assert!(intercepts(
            &Method::PUT,
            l,
            "f.bin.sha1",
            "f.bin.sha1",
            false
        ));
        assert!(!intercepts(&Method::GET, l, "f.bin", "f.bin", false));
        assert!(!intercepts(&Method::PUT, l, "f.bin", "f.bin", false));
        assert!(!intercepts(
            &Method::DELETE,
            l,
            "f.bin.md5",
            "f.bin.md5",
            false
        ));
        assert!(!intercepts(
            &Method::GET,
            Some(&remote),
            "dir/",
            "dir/",
            false
        ));
        assert!(!intercepts(
            &Method::GET,
            Some(&maven),
            "a.jar.sha1",
            "a.jar.sha1",
            false
        ));
        assert!(intercepts(
            &Method::GET,
            Some(&maven),
            "dir/",
            "dir/",
            false
        ));
        assert!(!intercepts(&Method::GET, None, "", "", false));
    }

    #[test]
    fn a_browser_gets_the_folder_index_of_every_repository() {
        let remote = kind("cargo", "remote");
        let docker = kind("docker", "local");
        let virt = kind("pypi", "virtual");
        for r in [&remote, &docker, &virt] {
            assert!(intercepts(&Method::GET, Some(r), "", "", true));
            assert!(intercepts(&Method::HEAD, Some(r), "dir/", "dir/", true));
            // A package client's folder request still reaches the native route.
            assert!(!intercepts(&Method::GET, Some(r), "dir/", "dir/", false));
            // Files are never the index's.
            assert!(!intercepts(
                &Method::GET,
                Some(r),
                "f.crate",
                "f.crate",
                true
            ));
        }
        assert!(!intercepts(&Method::GET, None, "", "", true));
        assert!(!intercepts(
            &Method::PUT,
            Some(&remote),
            "dir/",
            "dir/",
            true
        ));
    }

    #[test]
    fn wants_html_reads_the_accept_header() {
        let mut h = HeaderMap::new();
        assert!(!wants_html(&h));
        h.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        assert!(!wants_html(&h));
        h.insert(
            header::ACCEPT,
            HeaderValue::from_static("Text/HTML,application/xhtml+xml;q=0.9,*/*;q=0.8"),
        );
        assert!(wants_html(&h));
    }

    #[test]
    fn a_note_is_rendered_escaped_above_the_listing() {
        let html = render_with_note("c", "", &[], Some("Upstream: <x>"));
        assert!(html.contains("<p>Upstream: &lt;x&gt;</p>"));
        assert!(!render("c", "", &[]).contains("<p>"));
    }

    #[test]
    fn sidecar_split_names_the_base_and_kind() {
        assert_eq!(
            Sidecar::split("a/f.txt.sha256"),
            Some(("a/f.txt", Sidecar::Sha256))
        );
        assert_eq!(Sidecar::split("f.sha1"), Some(("f", Sidecar::Sha1)));
        assert_eq!(Sidecar::split("x.md5"), Some(("x", Sidecar::Md5)));
        assert_eq!(Sidecar::split(".sha1"), None);
        assert_eq!(Sidecar::split("d/.md5"), None);
        assert_eq!(Sidecar::split("f.txt"), None);
    }

    #[test]
    fn sidecar_value_reads_the_leading_hex() {
        let sha1 = "2c4d57a94957f16f09e529773dd8c6887c57c3f9";
        assert_eq!(sidecar_value(sha1.as_bytes()).as_deref(), Some(sha1));
        assert_eq!(
            sidecar_value(format!("{}  f.txt\n", sha1.to_uppercase()).as_bytes()).as_deref(),
            Some(sha1)
        );
        assert_eq!(sidecar_value(b"bad"), None);
        assert_eq!(sidecar_value(b""), None);
        assert_eq!(sidecar_value(&[0xff, 0xfe]), None);
    }

    #[test]
    fn extras_apply_to_plain_local_repositories_only() {
        assert!(applies(Some(&kind("generic", "local")), true));
        assert!(applies(Some(&kind("maven", "local")), false));
        assert!(!applies(Some(&kind("maven", "local")), true));
        assert!(!applies(Some(&kind("docker", "local")), false));
        assert!(!applies(Some(&kind("generic", "remote")), false));
        assert!(!applies(Some(&kind("generic", "virtual")), false));
        assert!(!applies(None, false));
    }

    #[test]
    fn http_date_is_rfc_7231() {
        let t = DateTime::<Utc>::from_timestamp(1_764_590_400, 0).unwrap();
        assert_eq!(http_date(t), "Mon, 01 Dec 2025 12:00:00 GMT");
    }

    #[test]
    fn etag_becomes_the_sha1() {
        let mut h = HeaderMap::new();
        h.insert(header::ETAG, HeaderValue::from_static("\"sha256\""));
        etag_sha1(&mut h);
        assert_eq!(h[header::ETAG], "\"sha256\"");
        h.insert("x-checksum-sha1", HeaderValue::from_static("abc"));
        etag_sha1(&mut h);
        assert_eq!(h[header::ETAG], "abc");
    }

    #[test]
    fn index_lists_immediate_children_folders_first() {
        let t = |s: i64| DateTime::<Utc>::from_timestamp(s, 0).unwrap();
        let rows = vec![
            ("d/file.txt".to_string(), 2, t(10)),
            ("d/sub/f.txt".to_string(), 1, t(20)),
            ("d/sub/g/h.txt".to_string(), 1, t(30)),
            ("other/x".to_string(), 1, t(5)),
        ];
        let e = entries("d/", &rows);
        let names: Vec<_> = e.iter().map(|e| (e.name.as_str(), e.folder)).collect();
        assert_eq!(names, vec![("sub", true), ("file.txt", false)]);
        assert_eq!(e[0].modified, Some(t(30)));
        assert_eq!(e[1].size, Some(2));
        assert_eq!(entries("", &rows).len(), 2);

        let html = render("r", "d", &e);
        assert!(html.contains("Index of r/d"));
        assert!(html.contains("href=\"../\""));
        assert!(html.contains("href=\"sub/\""));
        assert!(html.contains("href=\"file.txt\""));
        let odd = render(
            "r",
            "",
            &[Entry {
                name: "a <b>&c".into(),
                folder: false,
                modified: None,
                size: None,
            }],
        );
        assert!(odd.contains("href=\"a%20%3Cb%3E%26c\""));
        assert!(odd.contains(">a &lt;b&gt;&amp;c</a>"));
    }
}
