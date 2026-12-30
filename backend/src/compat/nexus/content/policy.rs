//! Hosted upload rules Nexus applies before storing (N3.0): the write
//! policy (`ALLOW` / `ALLOW_ONCE` / `DENY`) and strict content-type
//! validation. The native routes know neither, so the dispatcher checks
//! them before it forwards a `PUT`.

use arsenal_store::StorePool;
use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use futures::{stream, StreamExt};
use uuid::Uuid;

use crate::compat::nexus::error::NexusError;

/// How many leading bytes of an upload the content-type sniffer reads.
const SNIFF_BYTES: usize = 8192;

/// Formats whose hosted uploads are addressed by path, where Nexus enforces
/// the write policy and the strict content type on `PUT`.
pub fn applies_to(format: &str) -> bool {
    matches!(format, "raw" | "maven2")
}

/// The answer of the write policy for `<repo>/<path>` (`path` without the
/// leading `/`), or `None` when the upload may go on.
pub fn write_policy_refusal(
    policy: &str,
    format: &str,
    repo: &str,
    path: &str,
    exists: bool,
) -> Option<Response> {
    let at = format!("{repo}/{path}");
    let text = match (policy, exists) {
        ("DENY", false) => {
            return Some(
                NexusError::plain(StatusCode::BAD_REQUEST, format!("{at} is read-only"))
                    .into_response(),
            )
        }
        ("DENY", true) => format!("{at} -  cannot be updated"),
        ("ALLOW_ONCE", true) if !redeployable(format, path) => {
            format!("{at} -  cannot be updated as asset already exists and redeploy is not allowed")
        }
        _ => return None,
    };
    Some(NexusError::plain(StatusCode::CONFLICT, text).into_response())
}

/// Sidecar extensions a maven2 path may carry on top of its file.
const MAVEN_SIDECARS: &[&str] = &[".sha1", ".md5", ".sha256", ".sha512", ".asc"];

/// Whether `path` (no leading `/`) names a Maven 2 layout file: a GAV
/// artifact, `maven-metadata.xml` under at least one directory, the
/// archetype catalog or the repository index, each optionally with a
/// checksum or signature sidecar.
fn maven_layout_ok(path: &str) -> bool {
    let mut file_path = path;
    for ext in MAVEN_SIDECARS {
        if let Some(stripped) = path.strip_suffix(ext) {
            file_path = stripped;
            break;
        }
    }
    let file = file_path.rsplit('/').next().unwrap_or(file_path);
    if file == "maven-metadata.xml" {
        return file_path.contains('/');
    }
    file_path == "archetype-catalog.xml"
        || file_path.starts_with(".index/")
        || file_path.starts_with(".meta/")
        || super::components::maven_coordinates(file_path).is_some()
}

/// The maven2 hosted refusal of a `PUT` of `path` (no leading `/`) under
/// the repository's `versionPolicy` / `layoutPolicy`, or `None`. STRICT
/// layout refuses a non-Maven path; the version policy judges the version
/// of an artifact path (metadata has none).
pub fn maven_refusal(version_policy: &str, layout_policy: &str, path: &str) -> Option<Response> {
    if layout_policy == "STRICT" && !maven_layout_ok(path) {
        return Some(
            NexusError::plain(
                StatusCode::BAD_REQUEST,
                " Invalid mavenPath for a Maven 2 repository",
            )
            .into_response(),
        );
    }
    let version = super::components::maven_coordinates(path)?.version;
    let snapshot = version.ends_with("-SNAPSHOT");
    let refused = match version_policy {
        "RELEASE" => snapshot,
        "SNAPSHOT" => !snapshot,
        _ => false,
    };
    refused.then(|| {
        NexusError::plain(
            StatusCode::BAD_REQUEST,
            format!(
                "Repository version policy: {version_policy} does not allow version: {version}"
            ),
        )
        .into_response()
    })
}

/// Maven metadata (and its checksums) is rewritten on every deploy, so
/// `ALLOW_ONCE` lets it through.
fn redeployable(format: &str, path: &str) -> bool {
    format == "maven2"
        && path
            .rsplit('/')
            .next()
            .is_some_and(|f| f.starts_with("maven-metadata.xml"))
}

/// The SHA-256 of the live artifact stored at `path` (with or without the
/// leading `/` the format stores it under), `None` when the path is free.
pub async fn current(
    db: &StorePool,
    repository_id: Uuid,
    path: &str,
) -> Result<Option<String>, arsenal_store::Error> {
    let bare = path.trim_start_matches('/');
    arsenal_store::query_scalar::<_, String>(
        "SELECT checksum_sha256 FROM artifacts WHERE repository_id = $1 \
         AND path IN ($2, '/' || $2) AND is_deleted = false LIMIT 1",
    )
    .bind(repository_id)
    .bind(bare)
    .fetch_optional(db)
    .await
    .map(|c| c.map(|c| c.trim().to_string()))
}

/// Nexus raw has no versions, but the native generic upload guesses one
/// from the path (`a/b/f.txt` → name `a`, version `b`) and then guards that
/// "released" coordinate against new bytes. Before a raw replace the guess
/// is dropped so the `If-Match` swap goes through (the upload makes the same
/// guess again; nothing in Nexus raw reads it).
pub async fn unversion_raw(
    db: &StorePool,
    repository_id: Uuid,
    path: &str,
) -> Result<(), arsenal_store::Error> {
    let bare = path.trim_start_matches('/');
    arsenal_store::query(
        "UPDATE artifacts SET version = NULL WHERE repository_id = $1 \
         AND path IN ($2, '/' || $2) AND version IS NOT NULL",
    )
    .bind(repository_id)
    .bind(bare)
    .execute(db)
    .await
    .map(|_| ())
}

/// Under `ALLOW` a `PUT` onto an occupied path replaces it: the native
/// upload refuses a second write to a path unless it is a compare-and-swap,
/// so the forwarded request names the current content in `If-Match` (unless
/// the client sent its own precondition).
pub fn replace_current(request: &mut Request, sha256: &str) {
    let h = request.headers_mut();
    if h.contains_key(header::IF_MATCH) || h.contains_key(header::IF_NONE_MATCH) {
        return;
    }
    if let Ok(v) = HeaderValue::from_str(&format!("\"{sha256}\"")) {
        h.insert(header::IF_MATCH, v);
    }
}

/// The MIME type sniffed from the leading bytes of a body, or `None` when
/// the bytes say nothing reliable (an unknown binary, an empty body).
pub fn sniff(head: &[u8]) -> Option<&'static str> {
    const MAGIC: &[(&[u8], &str)] = &[
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF87a", "image/gif"),
        (b"GIF89a", "image/gif"),
        (b"%PDF-", "application/pdf"),
        (b"PK\x03\x04", "application/zip"),
        (b"PK\x05\x06", "application/zip"),
        (b"\x1f\x8b", "application/gzip"),
        (b"BZh", "application/x-bzip2"),
        (b"\xfd7zXZ\x00", "application/x-xz"),
        (b"7z\xbc\xaf\x27\x1c", "application/x-7z-compressed"),
        (b"\x00asm", "application/wasm"),
    ];
    if head.is_empty() {
        return None;
    }
    if let Some((_, mime)) = MAGIC.iter().find(|(m, _)| head.starts_with(m)) {
        return Some(mime);
    }
    if is_text(head) {
        return Some("text/plain");
    }
    None
}

/// UTF-8 (a multi-byte sequence may be cut at the end) without NUL bytes.
fn is_text(head: &[u8]) -> bool {
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && head.len() - e.valid_up_to() < 4,
    }
}

/// The MIME type Nexus expects from the file name, if the extension has one.
pub fn expected(path: &str) -> Option<String> {
    let file = path.rsplit('/').next().unwrap_or(path);
    if !file.contains('.') {
        return None;
    }
    mime_guess::from_path(file)
        .first()
        .map(|m| m.essence_str().to_string())
        .filter(|m| m != "application/octet-stream")
}

/// Types whose content is never plain text.
fn binary(mime: &str) -> bool {
    ["image/", "audio/", "video/", "font/"]
        .iter()
        .any(|p| mime.starts_with(p))
        || matches!(
            mime,
            "application/java-archive"
                | "application/zip"
                | "application/gzip"
                | "application/x-gzip"
                | "application/x-tar"
                | "application/x-bzip2"
                | "application/x-xz"
                | "application/x-7z-compressed"
                | "application/pdf"
                | "application/wasm"
                | "application/x-rpm"
                | "application/vnd.debian.binary-package"
                | "application/x-msdownload"
        )
}

/// Whether the detected type is one the expected type may carry (Tika's
/// type hierarchy: a jar is a zip, a `.tgz` is gzip, text formats are text).
fn compatible(detected: &str, expected: &str) -> bool {
    if detected == expected {
        return true;
    }
    match detected {
        "text/plain" => !binary(expected),
        "application/zip" => {
            expected.contains("zip")
                || expected == "application/java-archive"
                || expected.starts_with("application/vnd.openxmlformats")
                || expected.starts_with("application/vnd.oasis")
                || expected.starts_with("application/vnd.android")
        }
        "application/gzip" => ["gzip", "tar", "compressed"]
            .iter()
            .any(|k| expected.contains(k)),
        // Any other recognised binary only clashes with an expected image
        // or text type.
        _ => !(expected.starts_with("image/") || expected.starts_with("text/")),
    }
}

/// The strict content-type refusal for `head` uploaded as `path` (leading
/// `/`), or `None` when it matches.
pub fn content_type_refusal(path: &str, head: &[u8]) -> Option<Response> {
    let expected = expected(path)?;
    let detected = sniff(head)?;
    if compatible(detected, &expected) {
        return None;
    }
    Some(
        NexusError::plain(
            StatusCode::BAD_REQUEST,
            format!("Detected content type [{detected}], but expected [{expected}]: {path}"),
        )
        .into_response(),
    )
}

/// Reads up to [`SNIFF_BYTES`] of the request body and gives back those
/// bytes with the request, its body still whole (the head is chained back
/// in front of the rest of the stream, nothing more is buffered).
pub async fn peek(request: Request) -> Result<(Bytes, Request), Response> {
    let (parts, body) = request.into_parts();
    let (head, body) = peek_body(body, SNIFF_BYTES).await.map_err(|_| {
        NexusError::plain(StatusCode::BAD_REQUEST, "Unreadable request body").into_response()
    })?;
    Ok((head, Request::from_parts(parts, body)))
}

/// Reads at least `n` bytes of `body` (fewer when it is shorter) and gives
/// them back with the body still whole: the head is chained back in front of
/// the rest of the stream, nothing more is buffered. `Err` when the body
/// fails before `n` bytes.
pub async fn peek_body(body: Body, n: usize) -> Result<(Bytes, Body), axum::Error> {
    let mut body = body.into_data_stream();
    let mut head = Vec::new();
    while head.len() < n {
        match body.next().await {
            Some(Ok(chunk)) => head.extend_from_slice(&chunk),
            Some(Err(e)) => return Err(e),
            None => break,
        }
    }
    let head = Bytes::from(head);
    let rest = stream::once({
        let h = head.clone();
        async move { Ok::<Bytes, axum::Error>(h) }
    })
    .chain(body);
    Ok((head, Body::from_stream(rest)))
}

/// Collects a response body as text (tests).
#[cfg(test)]
async fn text(resp: Response) -> String {
    use http_body_util::BodyExt;
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    #[tokio::test]
    async fn allow_once_refuses_an_existing_path() {
        let r = write_policy_refusal("ALLOW_ONCE", "raw", "r", "a/x.txt", true).unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(
            text(r).await,
            "r/a/x.txt -  cannot be updated as asset already exists and redeploy is not allowed"
        );
        assert!(write_policy_refusal("ALLOW_ONCE", "raw", "r", "a/x.txt", false).is_none());
    }

    #[tokio::test]
    async fn deny_refuses_new_and_existing_paths() {
        let r = write_policy_refusal("DENY", "raw", "r", "a/y.txt", false).unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(text(r).await, "r/a/y.txt is read-only");
        let r = write_policy_refusal("DENY", "raw", "r", "a/x.txt", true).unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(text(r).await, "r/a/x.txt -  cannot be updated");
    }

    #[test]
    fn allow_lets_everything_through() {
        assert!(write_policy_refusal("ALLOW", "raw", "r", "a", true).is_none());
        assert!(write_policy_refusal("ALLOW", "raw", "r", "a", false).is_none());
    }

    #[test]
    fn maven_metadata_is_redeployable_once() {
        for p in ["g/a/maven-metadata.xml", "g/a/maven-metadata.xml.sha1"] {
            assert!(write_policy_refusal("ALLOW_ONCE", "maven2", "m", p, true).is_none());
            assert!(write_policy_refusal("ALLOW_ONCE", "raw", "m", p, true).is_some());
        }
        assert!(write_policy_refusal("ALLOW_ONCE", "maven2", "m", "g/a/1/a-1.jar", true).is_some());
    }

    #[test]
    fn sniffing_recognises_text_and_magic() {
        assert_eq!(sniff(b"plain text, not an image\n"), Some("text/plain"));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff(b"PK\x03\x04...."), Some("application/zip"));
        assert_eq!(sniff(b"\x1f\x8b\x08"), Some("application/gzip"));
        assert_eq!(sniff(b"\x00\x01\x02\xff"), None);
        assert_eq!(sniff(b""), None);
        // a multi-byte character cut at the sniff boundary is still text
        assert_eq!(sniff("é".as_bytes().get(..1).unwrap()), Some("text/plain"));
    }

    #[tokio::test]
    async fn text_uploaded_as_an_image_is_refused() {
        let r = content_type_refusal("/fake.png", b"plain text, not an image\n").unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            text(r).await,
            "Detected content type [text/plain], but expected [image/png]: /fake.png"
        );
        let r = content_type_refusal("/io/ep/a/1.0/a-1.0.jar", b"x\n").unwrap();
        assert_eq!(
            text(r).await,
            "Detected content type [text/plain], but expected [application/java-archive]: /io/ep/a/1.0/a-1.0.jar"
        );
    }

    #[test]
    fn matching_content_passes() {
        assert!(content_type_refusal("/a.jar", b"PK\x03\x04xx").is_none());
        assert!(content_type_refusal("/a.tgz", b"\x1f\x8b\x08").is_none());
        assert!(content_type_refusal("/a.txt", b"hello").is_none());
        assert!(content_type_refusal("/a.json", b"{}").is_none());
        assert!(content_type_refusal("/a.xml", b"<a/>").is_none());
        assert!(content_type_refusal("/a.pom", b"<project/>").is_none());
        assert!(content_type_refusal("/a/b", b"no extension").is_none());
        assert!(content_type_refusal("/a.png", b"\x89PNG\r\n\x1a\n").is_none());
        // unknown binary bytes are not judged
        assert!(content_type_refusal("/a.png", b"\x00\x01\x02").is_none());
        assert!(content_type_refusal("/a.txt", b"\x89PNG\r\n\x1a\n").is_some());
    }

    #[tokio::test]
    async fn peek_keeps_the_whole_body() {
        let big = vec![b'a'; SNIFF_BYTES * 3 + 5];
        let req = Request::builder()
            .method("PUT")
            .uri("/x")
            .body(Body::from(big.clone()))
            .unwrap();
        let (head, req) = peek(req).await.unwrap();
        assert!(!head.is_empty() && head.len() <= big.len());
        let all = req.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(all.to_vec(), big);
    }

    #[test]
    fn allow_replaces_through_if_match() {
        let mut req = Request::builder().body(Body::empty()).unwrap();
        replace_current(&mut req, "abc");
        assert_eq!(req.headers()[header::IF_MATCH], "\"abc\"");
        let mut req = Request::builder()
            .header(header::IF_NONE_MATCH, "*")
            .body(Body::empty())
            .unwrap();
        replace_current(&mut req, "abc");
        assert!(!req.headers().contains_key(header::IF_MATCH));
    }

    #[tokio::test]
    async fn maven_version_policy_texts() {
        let r = maven_refusal(
            "RELEASE",
            "STRICT",
            "io/ep/a/1.0-SNAPSHOT/a-1.0-SNAPSHOT.jar",
        )
        .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            text(r).await,
            "Repository version policy: RELEASE does not allow version: 1.0-SNAPSHOT"
        );
        let r = maven_refusal("SNAPSHOT", "STRICT", "io/ep/a/1.0/a-1.0.jar").unwrap();
        assert_eq!(
            text(r).await,
            "Repository version policy: SNAPSHOT does not allow version: 1.0"
        );
        // timestamped snapshot files and metadata pass a SNAPSHOT repository
        for p in [
            "io/ep/a/1.0-SNAPSHOT/a-1.0-20261123.120000-1.jar",
            "io/ep/a/1.0-SNAPSHOT/a-1.0-20261123.120000-1.pom.sha1",
            "io/ep/a/1.0-SNAPSHOT/maven-metadata.xml",
            "io/ep/a/maven-metadata.xml.md5",
        ] {
            assert!(maven_refusal("SNAPSHOT", "STRICT", p).is_none(), "{p}");
        }
        for p in [
            "io/ep/a/1.0/a-1.0.jar",
            "io/ep/a/1.0/a-1.0-sources.jar.sha1",
            "io/ep/a/maven-metadata.xml",
        ] {
            assert!(maven_refusal("RELEASE", "STRICT", p).is_none(), "{p}");
        }
        assert!(
            maven_refusal("MIXED", "STRICT", "io/ep/a/1.0-SNAPSHOT/a-1.0-SNAPSHOT.jar").is_none()
        );
    }

    #[tokio::test]
    async fn maven_strict_layout_refuses_other_paths() {
        let r = maven_refusal("RELEASE", "STRICT", "not-a-maven-path.jar").unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(text(r).await, " Invalid mavenPath for a Maven 2 repository");
        assert!(maven_refusal("RELEASE", "STRICT", "maven-metadata.xml").is_some());
        assert!(maven_refusal("RELEASE", "STRICT", "io/ep/a/1.0/b-1.0.jar").is_some());
        assert!(maven_refusal("RELEASE", "STRICT", "archetype-catalog.xml").is_none());
        assert!(maven_refusal("RELEASE", "PERMISSIVE", "not-a-maven-path.jar").is_none());
    }

    #[test]
    fn only_path_addressed_formats() {
        assert!(applies_to("raw") && applies_to("maven2"));
        assert!(!applies_to("npm") && !applies_to("docker"));
    }
}
