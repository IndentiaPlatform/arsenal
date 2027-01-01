//! maven2 content under `/repository/<r>/` as Nexus serves it (N6.2,
//! REQ-NEXUS-FMT-A-040..044).
//!
//! The native maven mount stores and serves the files; on top of it:
//!
//! - `maven-metadata.xml` is `application/xml` with `ETag: "<sha1>"` and the
//!   `Last-Modified` of its upload (the native upload keeps no row for it,
//!   so uploads of row-less files are recorded in `nexus_maven_files`);
//! - a hosted repository synthesises no `.sha256`/`.sha512` of metadata the
//!   client did not upload: `404` with the path as the text body;
//! - a group merges its members' metadata (`modelVersion="1.1.0"`, the
//!   sorted version union, latest/release = the highest) and generates all
//!   four checksums of the merged bytes;
//! - `archetype-catalog.xml` is the empty catalog on every repository type;
//! - `.index/` files are plain files on a hosted repository (stored through
//!   the generic write route), are not served by a group.

use arsenal_store::StorePool;
use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use md5::Digest as _;
use tower::ServiceExt;
use uuid::Uuid;

use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

/// The archetype catalog of a repository with no known archetypes.
pub const EMPTY_CATALOG: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
    "<archetype-catalog xsi:schemaLocation=\"http://maven.apache.org/plugins/maven-archetype-plugin/archetype-catalog/1.0.0 http://maven.apache.org/xsd/archetype-catalog-1.0.0.xsd\"\n",
    "    xmlns=\"http://maven.apache.org/plugins/maven-archetype-plugin/archetype-catalog/1.0.0\"\n",
    "    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" />\n",
);

/// The cap on one member's metadata document read back for a group merge.
const MAX_METADATA: usize = 16 * 1024 * 1024;

const METADATA: &str = "/maven-metadata.xml";

/// The checksum algorithms of maven sidecars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algo {
    Md5,
    Sha1,
    Sha256,
    Sha512,
}

impl Algo {
    /// The hex digest of `bytes`.
    pub fn hex(self, bytes: &[u8]) -> String {
        match self {
            Algo::Md5 => hex::encode(md5::Md5::digest(bytes)),
            Algo::Sha1 => hex::encode(sha1::Sha1::digest(bytes)),
            Algo::Sha256 => hex::encode(sha2::Sha256::digest(bytes)),
            Algo::Sha512 => hex::encode(sha2::Sha512::digest(bytes)),
        }
    }
}

/// `(base, algo)` of a checksum sidecar path.
pub fn checksum_of(path: &str) -> Option<(&str, Algo)> {
    [
        (".md5", Algo::Md5),
        (".sha1", Algo::Sha1),
        (".sha256", Algo::Sha256),
        (".sha512", Algo::Sha512),
    ]
    .into_iter()
    .find_map(|(ext, a)| path.strip_suffix(ext).map(|b| (b, a)))
}

/// Whether `path` (leading `/`) is a `maven-metadata.xml` below a directory.
pub fn is_metadata(path: &str) -> bool {
    path.len() > METADATA.len() && path.ends_with(METADATA)
}

/// Whether `path` is the repository's archetype catalog.
pub fn is_catalog(path: &str) -> bool {
    path == "/archetype-catalog.xml"
}

/// Whether `path` lies in the repository index directory.
pub fn is_index(path: &str) -> bool {
    path.starts_with("/.index/")
}

/// The native target of an `.index/` file on a hosted repository: a plain
/// file of the generic routes (it names no GAV the maven upload accepts).
pub fn native_target(kind: NexusType, method: &Method, repo: &str, path: &str) -> Option<String> {
    if kind != NexusType::Hosted || !is_index(path) {
        return None;
    }
    crate::compat::nexus::content::dispatch::native_target("raw", method, repo, path)
}

/// Nexus's `404` of a maven2 path: the path as the text body (`HEAD`: the
/// HTML page's headers, no body).
pub fn not_found(path: &str, head: bool) -> Response {
    if head {
        let (parts, _) = NexusError::html(StatusCode::NOT_FOUND)
            .into_response()
            .into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    NexusError::plain(StatusCode::NOT_FOUND, path.trim_start_matches('/')).into_response()
}

/// A `200` of `bytes` with `content_type` (`HEAD`: the length, no body).
fn ok(bytes: Vec<u8>, content_type: &'static str, etag: bool, head: bool) -> Response {
    let len = bytes.len();
    let tag = etag.then(|| format!("\"{}\"", Algo::Sha1.hex(&bytes)));
    let body = if head {
        Body::empty()
    } else {
        Body::from(bytes)
    };
    let mut resp = (StatusCode::OK, body).into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    if let Some(tag) = tag.and_then(|t| HeaderValue::from_str(&t).ok()) {
        h.insert(header::ETAG, tag);
    }
    resp
}

/// The reads Nexus answers itself on a maven2 repository; the request back
/// when the native route serves it.
pub(crate) async fn intercept(
    db: &StorePool,
    native: &axum::Router,
    repo: &Resolved,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return Err(Box::new(request));
    }
    let head = *method == Method::HEAD;
    if is_catalog(path) {
        let hosted = repo.kind == NexusType::Hosted;
        return Ok(ok(
            EMPTY_CATALOG.as_bytes().to_vec(),
            "application/xml",
            hosted,
            head,
        ));
    }
    match repo.kind {
        NexusType::Group if is_index(path) => Ok(not_found(path, head)),
        NexusType::Group => {
            let (base, algo) = match checksum_of(path) {
                Some((b, a)) => (b, Some(a)),
                None => (path, None),
            };
            if !is_metadata(base) {
                return Err(Box::new(request));
            }
            Ok(group_metadata(native, repo, path, base, algo, head, request).await)
        }
        NexusType::Hosted => match checksum_of(path) {
            Some((base, Algo::Sha256 | Algo::Sha512))
                if is_metadata(base) && recorded(db, repo.repo.id, path).await.is_none() =>
            {
                Ok(not_found(path, head))
            }
            _ => Err(Box::new(request)),
        },
        _ => Err(Box::new(request)),
    }
}

/// The merged metadata of the group `repo` at `base` (or the `algo`
/// checksum of it).
async fn group_metadata(
    native: &axum::Router,
    repo: &Resolved,
    path: &str,
    base: &str,
    algo: Option<Algo>,
    head: bool,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let mut docs = Vec::new();
    for m in repo.members() {
        let uri = format!("/maven/{}{base}", urlencoding::encode(m));
        let Ok(mut req) = super::npm::request_like(&parts, Method::GET, &uri, Bytes::new()) else {
            continue;
        };
        for h in [
            header::ACCEPT_ENCODING,
            header::IF_NONE_MATCH,
            header::IF_MODIFIED_SINCE,
            header::RANGE,
        ] {
            req.headers_mut().remove(h);
        }
        let resp = match native.clone().oneshot(req).await {
            Ok(r) => r,
            Err(never) => match never {},
        };
        if resp.status() != StatusCode::OK {
            continue;
        }
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: a member's maven-metadata.xml, capped at MAX_METADATA (16 MiB), read to
        // merge it (#1608)
        if let Ok(bytes) = axum::body::to_bytes(resp.into_body(), MAX_METADATA).await {
            docs.push(bytes.to_vec());
        }
    }
    let Some(first) = docs.first() else {
        return not_found(path, head);
    };
    let merged = merge(&docs).map_or_else(|| first.clone(), String::into_bytes);
    match algo {
        None => ok(merged, "application/xml", false, head),
        Some(a) => ok(a.hex(&merged).into_bytes(), "text/plain", false, head),
    }
}

/// The text of the first `<tag>` element of `xml`.
fn tag_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&close)?;
    Some(xml[start..end].trim())
}

/// One member document's part of a merge.
#[derive(Debug, Default)]
struct Parsed {
    group: Option<String>,
    artifact: Option<String>,
    versions: Vec<String>,
    last_updated: Option<String>,
}

fn parse(xml: &str) -> Option<Parsed> {
    let block = tag_text(xml, "versions")?;
    let versions = block
        .split("<version>")
        .skip(1)
        .filter_map(|s| {
            s.split_once("</version>")
                .map(|(v, _)| v.trim().to_string())
        })
        .filter(|v| !v.is_empty())
        .collect();
    Some(Parsed {
        group: tag_text(xml, "groupId").map(str::to_string),
        artifact: tag_text(xml, "artifactId").map(str::to_string),
        versions,
        last_updated: tag_text(xml, "lastUpdated").map(str::to_string),
    })
}

/// The group's merge of the member documents `docs` (in member order):
/// `None` when none of them is an artifact-level version list (snapshot or
/// plugin metadata), which the group serves from the first member as is.
pub fn merge(docs: &[Vec<u8>]) -> Option<String> {
    let parsed: Vec<Parsed> = docs
        .iter()
        .filter_map(|d| parse(&String::from_utf8_lossy(d)))
        .collect();
    if parsed.is_empty() {
        return None;
    }
    let group = parsed.iter().find_map(|p| p.group.clone());
    let artifact = parsed.iter().find_map(|p| p.artifact.clone());
    let mut all: Vec<String> = Vec::new();
    for v in parsed.iter().flat_map(|p| p.versions.iter()) {
        if !all.contains(v) {
            all.push(v.clone());
        }
    }
    let versions = crate::formats::maven_version::sort_maven_versions(&all);
    let latest = crate::formats::maven_version::latest_version(&versions).cloned();
    let release = crate::formats::maven_version::latest_release(&versions).cloned();
    let last = parsed.iter().filter_map(|p| p.last_updated.clone()).max();

    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<metadata modelVersion=\"1.1.0\">\n");
    if let Some(g) = group {
        out.push_str(&format!("  <groupId>{g}</groupId>\n"));
    }
    if let Some(a) = artifact {
        out.push_str(&format!("  <artifactId>{a}</artifactId>\n"));
    }
    out.push_str("  <versioning>\n");
    if let Some(l) = latest {
        out.push_str(&format!("    <latest>{l}</latest>\n"));
    }
    if let Some(r) = release {
        out.push_str(&format!("    <release>{r}</release>\n"));
    }
    out.push_str("    <versions>\n");
    for v in &versions {
        out.push_str(&format!("      <version>{v}</version>\n"));
    }
    out.push_str("    </versions>\n");
    if let Some(l) = last {
        out.push_str(&format!("    <lastUpdated>{l}</lastUpdated>\n"));
    }
    out.push_str("  </versioning>\n</metadata>\n");
    Some(out)
}

/// When the row-less file at `path` was last uploaded through Nexus.
async fn recorded(db: &StorePool, repository_id: Uuid, path: &str) -> Option<DateTime<Utc>> {
    arsenal_store::query_scalar::<_, DateTime<Utc>>(
        "SELECT updated_at FROM nexus_maven_files WHERE repository_id = $1 AND path = $2",
    )
    .bind(repository_id)
    .bind(path.trim_start_matches('/'))
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// Records the upload of a row-less file (metadata, checksum sidecar).
async fn record(db: &StorePool, repository_id: Uuid, path: &str) {
    let bare = path.trim_start_matches('/');
    if !crate::api::handlers::maven::is_rowless_maven_path(bare) {
        return;
    }
    let _ = arsenal_store::query(
        "INSERT INTO nexus_maven_files (repository_id, path) VALUES ($1, $2) \
         ON CONFLICT (repository_id, path) DO UPDATE SET updated_at = NOW()",
    )
    .bind(repository_id)
    .bind(bare)
    .execute(db)
    .await;
}

/// The content type Nexus gives a maven2 file the native route types
/// otherwise (`None`: keep the native one).
pub fn content_type(path: &str) -> Option<&'static str> {
    if is_metadata(path) || path.ends_with(".pom") {
        Some("application/xml")
    } else if path.ends_with(".properties") {
        Some("text/x-java-properties")
    } else {
        None
    }
}

/// The Nexus finish of a native maven2 answer: the recorded upload of a
/// row-less file, the metadata read headers and content types.
pub(crate) async fn finish(
    db: &StorePool,
    repo: &Resolved,
    method: &Method,
    path: &str,
    mut response: Response,
) -> Response {
    if !response.status().is_success() {
        return response;
    }
    if *method == Method::PUT && repo.kind == NexusType::Hosted {
        record(db, repo.repo.id, path).await;
        return response;
    }
    if !matches!(*method, Method::GET | Method::HEAD) {
        return response;
    }
    let h = response.headers_mut();
    if let Some(ct) = content_type(path) {
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    }
    if is_metadata(path) && repo.kind != NexusType::Group {
        if let Some(sha1) = h
            .get("x-checksum-sha1")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| HeaderValue::from_str(&format!("\"{s}\"")).ok())
        {
            h.insert(header::ETAG, sha1);
        }
        let at = recorded(db, repo.repo.id, path)
            .await
            .unwrap_or_else(Utc::now);
        let stamp = crate::compat::nexus::content::headers::Stored::new(None, "", at);
        if let Ok(v) = HeaderValue::from_str(&stamp.last_modified()) {
            response.headers_mut().insert(header::LAST_MODIFIED, v);
        }
    }
    response
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_classified() {
        assert!(is_metadata("/g/a/maven-metadata.xml"));
        assert!(!is_metadata("/maven-metadata.xml"));
        assert!(is_catalog("/archetype-catalog.xml"));
        assert!(!is_catalog("/g/archetype-catalog.xml"));
        assert!(is_index("/.index/nexus-maven-repository-index.properties"));
        assert_eq!(
            checksum_of("/g/a/maven-metadata.xml.sha512"),
            Some(("/g/a/maven-metadata.xml", Algo::Sha512))
        );
        assert_eq!(checksum_of("/g/a/maven-metadata.xml"), None);
        assert_eq!(content_type("/g/a/1/a-1.pom"), Some("application/xml"));
        assert_eq!(
            content_type("/.index/x.properties"),
            Some("text/x-java-properties")
        );
        assert_eq!(content_type("/g/a/1/a-1.jar"), None);
    }

    #[test]
    fn digests_have_their_lengths() {
        for (a, n) in [
            (Algo::Md5, 32),
            (Algo::Sha1, 40),
            (Algo::Sha256, 64),
            (Algo::Sha512, 128),
        ] {
            assert_eq!(a.hex(b"x").len(), n);
        }
        assert_eq!(
            Algo::Sha1.hex(b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn only_hosted_index_files_go_to_the_generic_routes() {
        assert_eq!(
            native_target(NexusType::Hosted, &Method::PUT, "m", "/.index/x").as_deref(),
            Some("/compat-generic/m/.index/x")
        );
        assert_eq!(
            native_target(NexusType::Hosted, &Method::GET, "m", "/.index/x").as_deref(),
            Some("/general/m/.index/x")
        );
        assert_eq!(
            native_target(NexusType::Proxy, &Method::GET, "m", "/.index/x"),
            None
        );
        assert_eq!(
            native_target(NexusType::Hosted, &Method::GET, "m", "/g/a"),
            None
        );
    }

    fn doc(release: &str, versions: &[&str], updated: &str) -> Vec<u8> {
        let vs: String = versions
            .iter()
            .map(|v| format!("<version>{v}</version>"))
            .collect();
        format!(
            "<?xml version=\"1.0\"?>\n<metadata><groupId>g</groupId><artifactId>a</artifactId>\
             <versioning><release>{release}</release><versions>{vs}</versions>\
             <lastUpdated>{updated}</lastUpdated></versioning></metadata>\n"
        )
        .into_bytes()
    }

    #[test]
    fn groups_merge_versions_whatever_the_member_order() {
        let a = doc("1.0", &["1.0"], "20250101000000");
        let b = doc("2.0", &["0.5", "2.0"], "20260101000000");
        let ab = merge(&[a.clone(), b.clone()]).unwrap();
        let ba = merge(&[b, a]).unwrap();
        assert_eq!(ab, ba);
        let flat: String = ab.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(flat.contains(
            "<versioning><latest>2.0</latest><release>2.0</release><versions>\
             <version>0.5</version><version>1.0</version><version>2.0</version></versions>\
             <lastUpdated>20260101000000</lastUpdated></versioning>"
        ));
        assert!(ab.contains("<metadata modelVersion=\"1.1.0\">"));
        assert!(ab.contains("<groupId>g</groupId>"));
    }

    #[test]
    fn snapshots_count_for_latest_not_release() {
        let m = merge(&[doc("1.0", &["1.0", "1.1-SNAPSHOT"], "1")]).unwrap();
        assert!(m.contains("<latest>1.1-SNAPSHOT</latest>"));
        assert!(m.contains("<release>1.0</release>"));
    }

    #[test]
    fn documents_without_a_version_list_are_not_merged() {
        let plugins =
            b"<metadata><plugins><plugin><prefix>x</prefix></plugin></plugins></metadata>";
        assert_eq!(merge(&[plugins.to_vec()]), None);
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn the_catalog_and_missing_files_answer_like_nexus() {
        let r = ok(
            EMPTY_CATALOG.as_bytes().to_vec(),
            "application/xml",
            true,
            true,
        );
        assert_eq!(
            r.headers()[header::CONTENT_LENGTH],
            EMPTY_CATALOG.len().to_string()
        );
        assert!(r.headers()[header::ETAG].to_str().unwrap().starts_with('"'));
        assert!(axum::body::to_bytes(r.into_body(), 64)
            .await
            .unwrap()
            .is_empty());
        let r = not_found("/a/maven-metadata.xml.sha256", false);
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let body = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"a/maven-metadata.xml.sha256");
        let r = not_found("/x", true);
        assert!(axum::body::to_bytes(r.into_body(), 1024)
            .await
            .unwrap()
            .is_empty());
    }
}
