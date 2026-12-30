//! Language package formats (plan L1-L13).

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method};
use axum::response::{IntoResponse, Response};

use crate::compat::content;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::{authz, selfupstream};
use crate::compat::spool;

pub mod bazel;
pub mod cargo;
pub mod composer;
pub mod conan;
pub mod cran;
pub mod gems;
pub mod go;
pub mod hex;
pub mod luarocks;
pub mod nuget;
pub mod pods;
pub mod r#pub;
pub mod swift;
pub mod upstream;

/// A body-less request carrying the caller's credentials.
pub(crate) fn sub_request(headers: &HeaderMap, method: &Method, uri: &str) -> Option<Request> {
    let mut request = Request::builder()
        .method(method.clone())
        .uri(uri)
        .body(Body::empty())
        .ok()?;
    for name in [header::AUTHORIZATION, header::COOKIE, header::HOST] {
        if let Some(v) = headers.get(&name) {
            request.headers_mut().insert(name, v.clone());
        }
    }
    for (name, v) in headers {
        if name.as_str().starts_with("x-jfrog-") {
            request.headers_mut().insert(name.clone(), v.clone());
        }
    }
    Some(request)
}

/// The login check of a client API root (`$AF/api/<type>/<key>`): `200`
/// with an empty body for a caller with valid credentials who may read the
/// repository, `401` anonymously (LANG-051).
pub(crate) async fn login_check(headers: &HeaderMap, key: &str) -> Response {
    let hidden = || ArtifactoryError::not_found("Not Found").into_response();
    match authz::permit(headers, key, "read", "", hidden).await {
        Ok(p) if p.user_id.is_some() => axum::http::StatusCode::OK.into_response(),
        Ok(_) => ArtifactoryError::unauthorized("Unauthorized").into_response(),
        Err(resp) => resp,
    }
}

/// Whether a client-API path (`rest`, still percent-encoded) is safe to
/// forward as a content path: no empty, `.` or `..` segment once decoded
/// (review finding 10). A matrix-parameter suffix (`;k=v`) is part of its
/// segment.
pub(crate) fn safe_rest(rest: &str) -> bool {
    let Ok(path) = urlencoding::decode(rest.trim_matches('/')) else {
        return false;
    };
    !path.is_empty()
        && path
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != ".." && !s.contains('\\'))
}

#[allow(clippy::disallowed_methods)] // listings and version lists are small
pub(crate) async fn body_text(resp: Response) -> String {
    // STREAMING-EXEMPT: listings, version lists and metadata documents (feeds, source.json,
    // narinfo, storage-API JSON), capped at 8 MiB; never a package body (#1608)
    axum::body::to_bytes(resp.into_body(), 8 << 20)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// Run `request` as a content request on `target` (a deploy or read).
pub(crate) async fn stored(request: Request, target: &str) -> Response {
    let forwarded = match content::rebuild(request, target) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    selfupstream::oneshot(forwarded)
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response())
}

/// `Err(response)` unless the caller may read repository `key` (the storage
/// API with the caller's credentials decides).
pub(crate) async fn readable(headers: &HeaderMap, key: &str) -> Result<(), Response> {
    let uri = format!("/artifactory/api/storage/{key}");
    let request = sub_request(headers, &Method::GET, &uri)
        .ok_or_else(|| ArtifactoryError::bad_request("Invalid repository key").into_response())?;
    let resp = selfupstream::oneshot(request)
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response());
    if !resp.status().is_success() {
        return Err(resp);
    }
    // Every caller of `readable` serves the whole repository (a listing, a
    // package index): a read granted only on some paths is not enough.
    authz::whole_repository(headers, key).await
}

/// The package bytes of an upload: the multipart part named `field` (the
/// first part when `None`), or the raw body when it is not multipart.
pub(crate) async fn upload_bytes(
    request: Request,
    field: Option<&str>,
    max: usize,
) -> Result<Bytes, Response> {
    upload_part(request, field, max).await.map(|(_, b)| b)
}

/// [`upload_bytes`] with the part's file name (`None` for a raw body or a
/// part without one).
pub(crate) async fn upload_part(
    request: Request,
    field: Option<&str>,
    max: usize,
) -> Result<(Option<String>, Bytes), Response> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !content_type.contains("multipart/form-data") {
        return spool::hold(request.into_body(), max)
            .await
            .map(|b| (None, b))
            .map_err(refused);
    }
    let invalid = || ArtifactoryError::bad_request("Invalid multipart body").into_response();
    let boundary = multer::parse_boundary(&content_type).map_err(|_| invalid())?;
    let mut multipart = multer::Multipart::with_constraints(
        request.into_body().into_data_stream(),
        boundary,
        multer::Constraints::new().size_limit(multer::SizeLimit::new().whole_stream(max as u64)),
    );
    while let Some(part) = multipart.next_field().await.map_err(|_| invalid())? {
        if field.is_none_or(|f| part.name() == Some(f)) {
            let file_name = part.file_name().map(str::to_string);
            let base64 = is_base64(part.headers());
            let bytes = spool::hold_stream(part, max).await.map_err(refused)?;
            return decoded(base64, bytes)
                .await
                .map(|b| (file_name, b))
                .ok_or_else(invalid);
        }
    }
    Err(invalid())
}

/// One part of a multipart form: name, file name, (decoded) bytes.
pub(crate) type FormPart = (String, Option<String>, Bytes);

/// Every part of a multipart form, each decoded from its
/// `Content-Transfer-Encoding` (`ansible-galaxy` sends the file as base64).
pub(crate) async fn upload_form(request: Request, max: usize) -> Result<Vec<FormPart>, Response> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let invalid = || ArtifactoryError::bad_request("Invalid multipart body").into_response();
    let boundary = multer::parse_boundary(&content_type).map_err(|_| invalid())?;
    let mut multipart = multer::Multipart::with_constraints(
        request.into_body().into_data_stream(),
        boundary,
        multer::Constraints::new().size_limit(multer::SizeLimit::new().whole_stream(max as u64)),
    );
    let mut parts = Vec::new();
    while let Some(part) = multipart.next_field().await.map_err(|_| invalid())? {
        let name = part.name().unwrap_or_default().to_string();
        let file_name = part.file_name().map(str::to_string);
        let base64 = is_base64(part.headers());
        let bytes = spool::hold_stream(part, max).await.map_err(refused)?;
        let bytes = decoded(base64, bytes).await.ok_or_else(invalid)?;
        parts.push((name, file_name, bytes));
    }
    Ok(parts)
}

/// The answer to an upload that could not be held.
fn refused(e: spool::SpoolError) -> Response {
    match e {
        spool::SpoolError::Disk(e) => {
            ArtifactoryError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                .into_response()
        }
        _ => ArtifactoryError::bad_request("Package too large").into_response(),
    }
}

/// [`decode_part`] off the async threads.
async fn decoded(base64: bool, bytes: Bytes) -> Option<Bytes> {
    if !base64 {
        return Some(bytes);
    }
    tokio::task::spawn_blocking(move || decode_part(base64, bytes))
        .await
        .ok()
        .flatten()
}

fn is_base64(headers: &HeaderMap) -> bool {
    headers
        .get("content-transfer-encoding")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("base64"))
}

/// The bytes of a part, base64-decoded (line breaks ignored) when its
/// transfer encoding says so. `None` for invalid base64.
pub(crate) fn decode_part(base64: bool, bytes: Bytes) -> Option<Bytes> {
    if !base64 {
        return Some(bytes);
    }
    spool::decode_base64(spool::Compact(&bytes[..]))
}

/// `/artifactory/<key>/<path>` with every path segment percent-encoded.
pub(crate) fn content_uri(key: &str, path: &str) -> String {
    let encoded: Vec<String> = path
        .split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect();
    format!("/artifactory/{key}/{}", encoded.join("/"))
}

/// Deploy `bytes` at `path` of `key` through the content layer with the
/// caller's credentials (`headers`): the deploy hooks index it before the
/// deploy answers. `Err` is the translated refusal.
pub(crate) async fn deploy_bytes(
    headers: &HeaderMap,
    key: &str,
    path: &str,
    bytes: Bytes,
) -> Result<(), Response> {
    let len = Some(bytes.len() as u64);
    deploy_body(headers, key, path, spool::body(bytes), len, None).await
}

/// [`deploy_bytes`] for a body that streams through (`len` its declared
/// length, if any). With `sha256`, the content deploy spools the body and
/// refuses it (`409`) unless it has that digest, before anything is stored.
pub(crate) async fn deploy_body(
    headers: &HeaderMap,
    key: &str,
    path: &str,
    body: Body,
    len: Option<u64>,
    sha256: Option<&str>,
) -> Result<(), Response> {
    let Some(put) = sub_request(headers, &Method::PUT, &content_uri(key, path)) else {
        return Err(ArtifactoryError::bad_request("Invalid package path").into_response());
    };
    let (mut parts, _) = put.into_parts();
    if let Some(len) = len {
        parts.headers.insert(header::CONTENT_LENGTH, len.into());
    }
    if let Some(sum) = sha256 {
        let Ok(sum) = HeaderValue::from_str(sum) else {
            return Err(ArtifactoryError::bad_request("Invalid checksum").into_response());
        };
        parts.headers.insert("x-checksum-sha256", sum);
    }
    let deployed = selfupstream::oneshot(Request::from_parts(parts, body))
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response());
    if deployed.status().is_success() {
        Ok(())
    } else {
        Err(content::translate(&Method::PUT, deployed).await)
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_rests_are_refused() {
        assert!(safe_rest("github.com/a/b/@v/v1.0.0.zip;k=v"));
        assert!(safe_rest("/m/@v/list/"));
        for bad in ["", "a//b", "a/../b", "a/%2e%2e/b", "./a", "a\\b", "%ff"] {
            assert!(!safe_rest(bad), "{bad}");
        }
    }

    #[test]
    fn content_uris_encode_each_segment() {
        assert_eq!(
            content_uri("k", "a b/c+d.tgz"),
            "/artifactory/k/a%20b/c%2Bd.tgz"
        );
    }

    fn multipart(body: &str) -> Request {
        Request::builder()
            .method(Method::POST)
            .uri("/x")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=XX")
            .body(Body::from(body.replace('\n', "\r\n")))
            .unwrap()
    }

    const FORM: &str = "--XX\nContent-Disposition: form-data; name=\"a\"\n\nfirst\n--XX\nContent-Disposition: form-data; name=\"file\"; filename=\"p.tgz\"\n\nsecond\n--XX--\n";

    /// What `ansible-galaxy collection publish` sends: a text part and a
    /// base64 file part with folded lines.
    const GALAXY: &str = "--XX\nContent-Disposition: form-data; name=\"sha256\"\n\nabc\n--XX\nContent-Transfer-Encoding: base64\nContent-Type: application/octet-stream\nContent-Disposition: form-data; name=\"file\"; filename=\"a-b-1.tar.gz\"\n\naGVsbG8g\nd29ybGQ=\n--XX--\n";

    #[tokio::test]
    async fn base64_parts_are_decoded() {
        let parts = upload_form(multipart(GALAXY), 1 << 20).await.unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(
            (parts[0].0.as_str(), &parts[0].2[..]),
            ("sha256", &b"abc"[..])
        );
        assert_eq!(parts[1].1.as_deref(), Some("a-b-1.tar.gz"));
        assert_eq!(&parts[1].2[..], b"hello world");
        let b = upload_bytes(multipart(GALAXY), Some("file"), 1 << 20)
            .await
            .unwrap();
        assert_eq!(&b[..], b"hello world");
        let bad = GALAXY.replace("aGVsbG8g", "!!!!");
        assert!(upload_form(multipart(&bad), 1 << 20).await.is_err());
        let raw = Request::builder()
            .uri("/x")
            .body(Body::from("raw"))
            .unwrap();
        assert!(upload_form(raw, 1 << 20).await.is_err());
        assert_eq!(
            decode_part(false, Bytes::from_static(b"x")).as_deref(),
            Some(&b"x"[..])
        );
    }

    #[tokio::test]
    async fn upload_bytes_pick_the_named_part() {
        let b = upload_bytes(multipart(FORM), Some("file"), 1 << 20)
            .await
            .unwrap();
        assert_eq!(&b[..], b"second");
        let b = upload_bytes(multipart(FORM), None, 1 << 20).await.unwrap();
        assert_eq!(&b[..], b"first");
        assert!(upload_bytes(multipart(FORM), Some("zz"), 1 << 20)
            .await
            .is_err());
        let raw = Request::builder()
            .uri("/x")
            .body(Body::from("raw"))
            .unwrap();
        assert_eq!(
            &upload_bytes(raw, Some("file"), 1 << 20).await.unwrap()[..],
            b"raw"
        );
        let big = Request::builder()
            .uri("/x")
            .body(Body::from("0123456789"))
            .unwrap();
        assert!(upload_bytes(big, None, 4).await.is_err());
        let (name, b) = upload_part(multipart(FORM), Some("file"), 1 << 20)
            .await
            .unwrap();
        assert_eq!((name.as_deref(), &b[..]), (Some("p.tgz"), &b"second"[..]));
        let (name, _) = upload_part(multipart(FORM), Some("a"), 1 << 20)
            .await
            .unwrap();
        assert_eq!(name, None);
    }
}
