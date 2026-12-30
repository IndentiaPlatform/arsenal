//! The HEAD rule of the content URL space (`/repository/<name>/<path>`).
//!
//! Nexus answers a HEAD on content with the status and headers of the GET of
//! the same path (same `Content-Type`, `Content-Length` = the size of the GET
//! body) and an empty body. A few format routes answer HEAD differently on
//! the oracle; those are required as observed (nexus-fmt-a, nexus-fmt-b
//! "HEAD" conventions) and listed in [`rule`].
//!
//! The content dispatcher (N3.0) calls [`answer`] for every HEAD, so the
//! native format handlers never need a HEAD route of their own.

use std::future::Future;

use axum::{
    body::Body,
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use http_body_util::BodyExt;

use super::error::NexusError;

/// How a HEAD on a content path is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadRule {
    /// The GET's status and headers, no body.
    Mirror,
    /// A fixed status the oracle gives regardless of the GET (an observed
    /// exception of the format).
    Fixed(StatusCode),
}

/// The HEAD rule for `path` (relative to the repository base, with or
/// without a leading `/`, query excluded) in a repository of Nexus format
/// `format` ([`super::format`] spelling).
pub fn rule(format: &str, path: &str) -> HeadRule {
    let path = path.trim_start_matches('/');
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let fixed = match format {
        "conan" => conan(&segs).then_some(StatusCode::NOT_FOUND),
        // Every swift registry route.
        "swift" => Some(StatusCode::METHOD_NOT_ALLOWED),
        "terraform" => {
            (segs == [".well-known", "terraform.json"]).then_some(StatusCode::BAD_REQUEST)
        }
        "ansiblegalaxy" => ansible_document(&segs).then_some(StatusCode::NOT_FOUND),
        "gitlfs" => gitlfs_object(&segs).then_some(StatusCode::NOT_FOUND),
        "docker" => docker_listing(&segs).then_some(StatusCode::NOT_FOUND),
        _ => None,
    };
    fixed.map_or(HeadRule::Mirror, HeadRule::Fixed)
}

/// conan: the whole v2 revision API (also the unprefixed `/conans/...`
/// form: `latest`, `revisions`, file lists and downloads, `search`) and the
/// v1 `search` routes.
fn conan(segs: &[&str]) -> bool {
    match segs {
        ["v2", "conans", ..] | ["conans", ..] => true,
        ["v1", "conans", rest @ ..] => rest.last() == Some(&"search"),
        _ => false,
    }
}

const ANSIBLE_PUBLISHED: [&str; 7] = [
    "api",
    "v3",
    "plugin",
    "ansible",
    "content",
    "published",
    "collections",
];

/// ansiblegalaxy: the collection, versions and index documents of both
/// trees; artifacts (and the import task, API root) follow the rule.
fn ansible_document(segs: &[&str]) -> bool {
    if let Some(rest) = segs.strip_prefix(&ANSIBLE_PUBLISHED[..]) {
        return rest.first() == Some(&"index");
    }
    match segs {
        ["api", "v3", "collections", "artifacts", ..] => false,
        ["api", "v3", "collections", _, ..] => true,
        _ => false,
    }
}

/// gitlfs: a stored object `<b>/<oid>` (sha256 hex) and the
/// `info/lfs/objects/<oid>` form.
fn gitlfs_object(segs: &[&str]) -> bool {
    let is_oid = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    match segs {
        [oid] => is_oid(oid),
        ["info", "lfs", "objects", oid] => *oid != "batch",
        _ => false,
    }
}

/// docker: `v2/<name>/tags/list` and `v2/_catalog`.
fn docker_listing(segs: &[&str]) -> bool {
    match segs {
        ["v2", "_catalog"] => true,
        ["v2", name @ .., "tags", "list"] => !name.is_empty(),
        _ => false,
    }
}

/// The answer to a HEAD on `path`: a fixed exception (the GET is not run),
/// or the GET produced by `get`, reduced to its status and headers.
pub async fn answer<F, Fut>(format: &str, path: &str, get: F) -> Response
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Response>,
{
    match rule(format, path) {
        HeadRule::Fixed(status) => fixed(status),
        HeadRule::Mirror => mirror(get().await).await,
    }
}

/// A fixed HEAD answer: the status with the headers of Nexus's HTML error
/// page and no body.
pub(crate) fn fixed(status: StatusCode) -> Response {
    let mut resp = NexusError::html(status).into_response();
    *resp.body_mut() = Body::empty();
    resp.headers_mut().remove(header::CONTENT_LENGTH);
    resp
}

/// A GET response as a HEAD: same status and headers, empty body, and
/// `Content-Length` set to the size of the GET body. A body that already
/// declares its length is dropped unread; otherwise it is drained and
/// counted frame by frame (never buffered).
pub async fn mirror(resp: Response) -> Response {
    let (mut parts, body) = resp.into_parts();
    if !parts.headers.contains_key(header::CONTENT_LENGTH) {
        let len = match body_len(body).await {
            Some(len) => len,
            // The GET body failed mid-stream: no truthful length to give.
            None => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
        // 204/304 never carry a length.
        if !matches!(
            parts.status,
            StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
        ) {
            parts
                .headers
                .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        }
    }
    Response::from_parts(parts, Body::empty())
}

async fn body_len(body: Body) -> Option<u64> {
    let mut body = body;
    let mut len = 0u64;
    while let Some(frame) = body.frame().await {
        if let Ok(data) = frame.ok()?.into_data() {
            len += data.len() as u64;
        }
    }
    Some(len)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::disallowed_methods)]
    async fn body_is_empty(resp: Response) -> bool {
        axum::body::to_bytes(resp.into_body(), 1024)
            .await
            .unwrap()
            .is_empty()
    }

    const NF: HeadRule = HeadRule::Fixed(StatusCode::NOT_FOUND);
    const OID: &str = "4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393";

    #[test]
    fn conan_v2_api_and_v1_search_are_404() {
        for p in [
            "v2/conans/zlib/1.3/_/_/latest",
            "/v2/conans/zlib/1.3/_/_/revisions",
            "v2/conans/zlib/1.3/_/_/revisions/abc/files",
            "v2/conans/zlib/1.3/_/_/revisions/abc/files/conanfile.py",
            "v2/conans/search",
            "conans/zlib/1.3/_/_/latest",
            "v1/conans/search",
            "v1/conans/zlib/1.3/_/_/search",
        ] {
            assert_eq!(rule("conan", p), NF, "{p}");
        }
        for p in [
            "v1/ping",
            "v2/users/authenticate",
            "v1/conans/zlib/1.3/_/_/conanfile.py",
            "v1/conans/zlib/1.3/_/_/digest",
        ] {
            assert_eq!(rule("conan", p), HeadRule::Mirror, "{p}");
        }
    }

    #[test]
    fn swift_is_405_everywhere() {
        for p in ["scope/name", "scope/name/1.0.0", "scope/name/1.0.0.zip"] {
            assert_eq!(
                rule("swift", p),
                HeadRule::Fixed(StatusCode::METHOD_NOT_ALLOWED)
            );
        }
    }

    #[test]
    fn terraform_discovery_is_400_only_there() {
        assert_eq!(
            rule("terraform", ".well-known/terraform.json"),
            HeadRule::Fixed(StatusCode::BAD_REQUEST)
        );
        assert_eq!(
            rule("terraform", "v1/modules/ns/name/aws/versions"),
            HeadRule::Mirror
        );
    }

    #[test]
    fn ansible_documents_404_artifacts_mirror() {
        for p in [
            "api/v3/collections/ns/name/",
            "api/v3/collections/ns/name/versions/",
            "api/v3/collections/ns/name/versions/1.0.0/",
            "api/v3/plugin/ansible/content/published/collections/index/",
            "api/v3/plugin/ansible/content/published/collections/index/ns/",
            "api/v3/plugin/ansible/content/published/collections/index/ns/name/versions/1.0.0/",
        ] {
            assert_eq!(rule("ansiblegalaxy", p), NF, "{p}");
        }
        for p in [
            "",
            "api/v3/plugin/ansible/content/published/collections/artifacts/ns-name-1.0.0.tar.gz",
            "api/v3/collections/artifacts/",
            "ns/name/1.0.0/ns-name-1.0.0.tar.gz",
            "api/v3/imports/collections/abc/",
        ] {
            assert_eq!(rule("ansiblegalaxy", p), HeadRule::Mirror, "{p}");
        }
    }

    #[test]
    fn gitlfs_objects_404() {
        assert_eq!(rule("gitlfs", OID), NF);
        assert_eq!(rule("gitlfs", &format!("info/lfs/objects/{OID}")), NF);
        assert_eq!(rule("gitlfs", "info/lfs/objects/batch"), HeadRule::Mirror);
        assert_eq!(rule("gitlfs", "readme.txt"), HeadRule::Mirror);
    }

    #[test]
    fn docker_listings_404_rest_mirrors() {
        assert_eq!(rule("docker", "v2/_catalog"), NF);
        assert_eq!(rule("docker", "v2/library/alpine/tags/list"), NF);
        assert_eq!(rule("docker", "v2/alpine/tags/list"), NF);
        assert_eq!(rule("docker", "v2/"), HeadRule::Mirror);
        assert_eq!(
            rule("docker", "v2/alpine/manifests/latest"),
            HeadRule::Mirror
        );
        assert_eq!(rule("docker", "v2/tags/list"), HeadRule::Mirror);
    }

    #[test]
    fn other_formats_mirror() {
        for f in ["raw", "maven2", "npm", "pypi", "nuget", "helm"] {
            assert_eq!(rule(f, "v2/_catalog"), HeadRule::Mirror);
            assert_eq!(rule(f, "conans/x/latest"), HeadRule::Mirror);
        }
    }

    fn get(status: StatusCode, ctype: &str, body: Body) -> Response {
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, ctype)
            .header(header::ETAG, "\"abc\"")
            .body(body)
            .unwrap()
    }

    #[tokio::test]
    async fn mirror_keeps_status_and_headers_and_counts_body() {
        let stream = futures::stream::iter(vec![
            Ok::<_, std::io::Error>(bytes::Bytes::from_static(b"hello ")),
            Ok(bytes::Bytes::from_static(b"world")),
        ]);
        let resp = mirror(get(StatusCode::OK, "text/plain", Body::from_stream(stream))).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "text/plain");
        assert_eq!(resp.headers()[header::ETAG], "\"abc\"");
        assert_eq!(resp.headers()[header::CONTENT_LENGTH], "11");
        assert!(body_is_empty(resp).await);
    }

    #[tokio::test]
    async fn mirror_keeps_a_declared_length_and_error_status() {
        let mut r = get(StatusCode::OK, "application/zip", Body::from("xx"));
        r.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(12345u64));
        let resp = mirror(r).await;
        assert_eq!(resp.headers()[header::CONTENT_LENGTH], "12345");

        let resp = mirror(get(
            StatusCode::NOT_FOUND,
            "text/plain",
            Body::from("Repository not found"),
        ))
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(resp.headers()[header::CONTENT_LENGTH], "20");
        assert!(body_is_empty(resp).await);
    }

    #[tokio::test]
    async fn mirror_gives_no_length_on_204() {
        let r = Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .unwrap();
        let resp = mirror(r).await;
        assert!(!resp.headers().contains_key(header::CONTENT_LENGTH));
    }

    #[tokio::test]
    async fn answer_skips_the_get_on_an_exception() {
        let resp = answer("swift", "a/b", || async {
            panic!("GET must not run for a fixed HEAD answer")
        })
        .await;
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert!(body_is_empty(resp).await);

        let resp = answer("raw", "a/b.txt", || async {
            get(StatusCode::OK, "text/plain", Body::from("abc"))
        })
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_LENGTH], "3");
    }
}
