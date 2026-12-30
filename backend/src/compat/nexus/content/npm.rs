//! npm under `/repository/<r>/` (N3.5): what the native npm handler answers
//! differently from Nexus.
//!
//! - Packuments name their tarballs on the native mount
//!   (`<base>/npm/<r>/<pkg>/-/<file>`); Nexus clients must see
//!   `<base>/repository/<r>/<pkg>/-/<file>`, or `npm install` records (and
//!   later fetches) a URL outside the Nexus layout. The dispatcher asks the
//!   native handler for an uncompressed packument and rewrites every
//!   `versions.*.dist.tarball` below the native prefix.
//! - A publish answers `200 {"success":true}`. Under writePolicy `ALLOW` a
//!   version that already exists is replaced: the native handler refuses it
//!   (`409`), so its tarballs are unpublished through the native route and
//!   the document is sent again.
//! - Nexus refuses to move `latest` through the dist-tags endpoint
//!   (`400 {"success":false,"error":"Unable to update latest tag"}`); only a
//!   publish moves it.

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};

use crate::compat::spool;

/// The text of a refused `latest` dist-tag change.
pub const LATEST_REFUSED: &str = "Unable to update latest tag";

/// The largest packument the dispatcher rewrites in memory.
const MAX_PACKUMENT: usize = 256 << 20;
/// The largest publish document the dispatcher holds for an `ALLOW` replace
/// (the native publish reads the whole document into memory as well).
const MAX_PUBLISH: usize = 1 << 30;

/// Whether `method` on `path` (decoded) is a publish: a `PUT` of the package
/// document itself, not an unpublish (`/-rev/`) or a `/-/` endpoint.
pub fn is_publish(method: &Method, path: &str) -> bool {
    *method == Method::PUT && !path.starts_with("/-/") && !path.contains("/-rev/")
}

/// Nexus's answer to a publish that went through.
pub fn published() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"success": true}).to_string(),
    )
        .into_response()
}

/// The native tarball-unpublish paths (below the native repository mount,
/// leading `/`) of every attachment of the publish document `doc`.
pub fn replaced_tarballs(doc: &Value) -> Vec<String> {
    let Some(name) = doc.get("name").and_then(Value::as_str) else {
        return Vec::new();
    };
    let Some(attachments) = doc.get("_attachments").and_then(Value::as_object) else {
        return Vec::new();
    };
    attachments
        .keys()
        .filter(|k| !k.contains(".."))
        .filter_map(|k| k.rsplit('/').next())
        .filter(|f| !f.is_empty())
        .map(|f| format!("/{name}/-/{}/-rev/0", urlencoding::encode(f)))
        .collect()
}

/// The package name and the `latest` dist-tag a publish document sets.
pub fn published_latest(doc: &[u8]) -> Option<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Head {
        name: Option<String>,
        #[serde(rename = "dist-tags")]
        dist_tags: Option<serde_json::Map<String, Value>>,
    }
    let head: Head = serde_json::from_slice(doc).ok()?;
    let latest = head.dist_tags?.get("latest")?.as_str()?.to_string();
    Some((head.name?, latest))
}

/// The native dist-tag `PUT` path of `latest` for `name` in the native
/// repository mount `mount`, with its JSON body.
pub fn latest_tag_put(mount: &str, name: &str, version: &str) -> (String, Bytes) {
    (
        format!(
            "{mount}/-/package/{}/dist-tags/latest",
            urlencoding::encode(name)
        ),
        Bytes::from(Value::String(version.to_string()).to_string()),
    )
}

/// Reads a publish request's body whole (capped), for a possible second send.
pub async fn hold_body(request: Request) -> Result<(axum::http::request::Parts, Bytes), Response> {
    let (parts, body) = request.into_parts();
    match spool::hold(body, MAX_PUBLISH).await {
        Ok(b) => Ok((parts, b)),
        Err(spool::SpoolError::Disk(e)) => {
            tracing::error!(error = %e, "an npm publish could not be written to temporary storage");
            Err(StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Err(_) => Err(StatusCode::PAYLOAD_TOO_LARGE.into_response()),
    }
}

/// A native request at `uri` with `parts`' headers (authentication) and the
/// given method and body; the outer route state is dropped as
/// [`crate::compat::content::rebuild`] drops it.
pub fn request_like(
    parts: &axum::http::request::Parts,
    method: Method,
    uri: &str,
    body: Bytes,
) -> Result<Request, Response> {
    request_with(parts, method, uri, spool::body(body))
}

/// [`request_like`] for a body that is not one run of bytes.
pub fn request_with(
    parts: &axum::http::request::Parts,
    method: Method,
    uri: &str,
    body: Body,
) -> Result<Request, Response> {
    let mut req = Request::new(body);
    *req.method_mut() = method;
    *req.uri_mut() = parts.uri.path().parse().unwrap_or_default();
    *req.version_mut() = parts.version;
    *req.headers_mut() = parts.headers.clone();
    req.headers_mut().remove(header::CONTENT_LENGTH);
    *req.extensions_mut() = parts.extensions.clone();
    crate::compat::content::rebuild(req, uri)
}

/// Whether `method` on `path` (decoded, below the repository) moves the
/// `latest` dist-tag through `/-/package/<pkg>/dist-tags/latest`.
pub fn moves_latest(method: &Method, path: &str) -> bool {
    *method == Method::PUT
        && path.starts_with("/-/package/")
        && path.trim_end_matches('/').ends_with("/dist-tags/latest")
}

/// Nexus's answer to a `latest` dist-tag change.
pub fn latest_refused() -> Response {
    (
        StatusCode::BAD_REQUEST,
        [(header::CONTENT_TYPE, "application/json")],
        super::npm_doc::error_body(LATEST_REFUSED),
    )
        .into_response()
}

/// Whether a `GET` of `path` may answer a packument (anything but a tarball,
/// the `/-/` endpoints and the dist-tags document).
pub fn is_packument_read(method: &Method, path: &str) -> bool {
    *method == Method::GET && !path.starts_with("/-/") && !path.contains("/-/")
}

/// Rewrites every `versions.*.dist.tarball` of `doc` starting with `from`
/// to start with `to`. Returns whether anything changed.
pub fn rewrite_tarballs(doc: &mut Value, from: &str, to: &str) -> bool {
    let Some(versions) = doc.get_mut("versions").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut changed = false;
    for v in versions.values_mut() {
        let Some(t) = v.pointer_mut("/dist/tarball") else {
            continue;
        };
        if let Some(rest) = t.as_str().and_then(|s| s.strip_prefix(from)) {
            *t = Value::String(format!("{to}{rest}"));
            changed = true;
        }
    }
    changed
}

/// The packument `response` of repository `repo` with its tarball URLs moved
/// from the native mount to `/repository/<repo>/` under `base`. Anything
/// that is not a plain JSON `200` goes back untouched.
pub async fn rewrite_packument(response: Response, base: &str, repo: &str) -> Response {
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("json"));
    if response.status() != StatusCode::OK
        || !is_json
        || response.headers().contains_key(header::CONTENT_ENCODING)
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a packument (JSON) the native handler built, capped at MAX_PACKUMENT
    // (256 MiB) (#1608)
    let read = axum::body::to_bytes(body, MAX_PACKUMENT).await;
    let bytes = match read {
        Ok(b) => b,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let base = base.trim_end_matches('/');
    let from = format!("{base}/npm/{repo}/");
    let to = format!("{base}{}/{repo}/", crate::compat::nexus::CONTENT_PREFIX);
    let rewritten = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|mut doc| rewrite_tarballs(&mut doc, &from, &to).then_some(doc))
        .and_then(|doc| serde_json::to_vec(&doc).ok());
    let body = match rewritten {
        Some(b) => {
            parts.headers.remove(header::CONTENT_LENGTH);
            if let Ok(len) = HeaderValue::from_str(&b.len().to_string()) {
                parts.headers.insert(header::CONTENT_LENGTH, len);
            }
            Body::from(b)
        }
        None => Body::from(bytes),
    };
    Response::from_parts(parts, body)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_put_of_latest_moves_it() {
        let p = "/-/package/@s/hello/dist-tags/latest";
        assert!(moves_latest(&Method::PUT, p));
        assert!(!moves_latest(&Method::DELETE, p));
        assert!(!moves_latest(
            &Method::PUT,
            "/-/package/@s/hello/dist-tags/beta"
        ));
        assert!(!moves_latest(&Method::PUT, "/@s/hello"));
    }

    #[test]
    fn publishes_are_document_puts() {
        assert!(is_publish(&Method::PUT, "/@s/hello"));
        assert!(!is_publish(&Method::PUT, "/@s/hello/-rev/3-abc"));
        assert!(!is_publish(&Method::PUT, "/-/package/x/dist-tags/beta"));
        assert!(!is_publish(&Method::DELETE, "/@s/hello"));
        assert_eq!(published().status(), StatusCode::OK);
    }

    #[test]
    fn a_publish_names_its_latest() {
        let doc =
            br#"{"name":"@s/a","dist-tags":{"beta":"1.1.0","latest":"1.0.0"},"_attachments":{}}"#;
        assert_eq!(
            published_latest(doc),
            Some(("@s/a".to_string(), "1.0.0".to_string()))
        );
        assert_eq!(
            published_latest(br#"{"name":"a","dist-tags":{"beta":"1"}}"#),
            None
        );
        assert_eq!(published_latest(b"nope"), None);
        let (uri, body) = latest_tag_put("/npm/r", "@s/a", "1.0.0");
        assert_eq!(uri, "/npm/r/-/package/%40s%2Fa/dist-tags/latest");
        assert_eq!(&body[..], br#""1.0.0""#);
    }

    #[test]
    fn replaced_tarballs_come_from_the_attachments() {
        let doc = json!({"name": "@s/hello", "_attachments": {
            "@s/hello-1.0.0.tgz": {}, "../x": {}}});
        assert_eq!(
            replaced_tarballs(&doc),
            vec!["/@s/hello/-/hello-1.0.0.tgz/-rev/0".to_string()]
        );
        assert!(replaced_tarballs(&json!({"name": "a"})).is_empty());
        assert!(replaced_tarballs(&json!({})).is_empty());
    }

    #[tokio::test]
    async fn a_held_body_can_be_sent_again() {
        let req = Request::builder()
            .method(Method::PUT)
            .uri("/repository/r/a")
            .header(header::AUTHORIZATION, "Basic x")
            .header(header::CONTENT_LENGTH, "2")
            .body(Body::from("{}"))
            .unwrap();
        let (parts, body) = hold_body(req).await.unwrap();
        assert_eq!(&body[..], b"{}");
        let again = request_like(
            &parts,
            Method::DELETE,
            "/npm/r/a/-/a-1.tgz/-rev/0",
            Bytes::new(),
        )
        .unwrap();
        assert_eq!(again.method(), Method::DELETE);
        assert_eq!(again.uri(), "/npm/r/a/-/a-1.tgz/-rev/0");
        assert_eq!(again.headers()[header::AUTHORIZATION], "Basic x");
        assert!(again.headers().get(header::CONTENT_LENGTH).is_none());
    }

    #[test]
    fn packument_reads_exclude_tarballs_and_endpoints() {
        assert!(is_packument_read(&Method::GET, "/@s/hello"));
        assert!(is_packument_read(&Method::GET, "/hello"));
        assert!(!is_packument_read(
            &Method::GET,
            "/@s/hello/-/hello-1.0.0.tgz"
        ));
        assert!(!is_packument_read(&Method::GET, "/-/package/x/dist-tags"));
        assert!(!is_packument_read(&Method::PUT, "/@s/hello"));
    }

    #[test]
    fn tarballs_move_to_the_content_prefix() {
        let mut doc = json!({"versions": {
            "1.0.0": {"dist": {"tarball": "http://h/npm/r/@s/a/-/a-1.0.0.tgz"}},
            "2.0.0": {"dist": {"tarball": "https://elsewhere/a-2.0.0.tgz"}},
            "3.0.0": {"dist": {}}
        }});
        assert!(rewrite_tarballs(
            &mut doc,
            "http://h/npm/r/",
            "http://h/repository/r/"
        ));
        assert_eq!(
            doc["versions"]["1.0.0"]["dist"]["tarball"],
            "http://h/repository/r/@s/a/-/a-1.0.0.tgz"
        );
        assert_eq!(
            doc["versions"]["2.0.0"]["dist"]["tarball"],
            "https://elsewhere/a-2.0.0.tgz"
        );
        assert!(!rewrite_tarballs(&mut json!({}), "a", "b"));
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn a_packument_response_is_rewritten() {
        let body = json!({"versions": {"1.0.0": {"dist": {
            "tarball": "http://h/npm/r/a/-/a-1.0.0.tgz"}}}})
        .to_string();
        let resp = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            body,
        )
            .into_response();
        let out = rewrite_packument(resp, "http://h/", "r").await;
        let len: usize = out.headers()[header::CONTENT_LENGTH]
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let b = axum::body::to_bytes(out.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(b.len(), len);
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(
            v["versions"]["1.0.0"]["dist"]["tarball"],
            "http://h/repository/r/a/-/a-1.0.0.tgz"
        );
        let miss = rewrite_packument(StatusCode::NOT_FOUND.into_response(), "h", "r").await;
        assert_eq!(miss.status(), StatusCode::NOT_FOUND);
        let refused = latest_refused();
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    }
}
