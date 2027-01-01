//! The docker registry protocol as Nexus speaks it (PLAN-nexus N6.1,
//! REQ-NEXUS-FMT-A-020..032), on top of the native OCI registry that
//! [`super::docker`] routes `/repository/<name>/v2/...` onto:
//!
//! - registry error bodies carry Nexus' (docker distribution's) messages and
//!   `detail` values ([`translate_error`]);
//! - upload `Location`s are relative to the registry root (`/v2/<image>/...`),
//!   a manifest PUT answers the absolute URL of the reference as sent;
//! - `GET /v2/` answers an empty body;
//! - the catalog pages with `n`/`last` (docker) or an opaque signed `cursor`
//!   (oci);
//! - blob reads carry `ETag: "<sha1>"`, kept in `nexus_docker_blob_sha1`;
//! - a blob DELETE answers `409 BLOB_REFERENCED` for a blob a live manifest
//!   uses and `202` otherwise; a manifest PUT naming a blob the repository
//!   does not hold is `400 BLOB_UNKNOWN`; an image without tags is
//!   `NAME_UNKNOWN`.

use std::sync::OnceLock;

use arsenal_store::StorePool;
use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use base64::Engine;
use futures::StreamExt;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use uuid::Uuid;

use crate::compat::nexus::CONTENT_PREFIX;
use crate::compat::spool;

/// `Docker-Distribution-Api-Version`.
pub const API_VERSION: &str = "registry/2.0";
/// The message of `UNAUTHORIZED`.
pub const UNAUTHORIZED_MESSAGE: &str = "access to the requested resource is not authorized";

/// Largest blob whose sha1 is computed while it is served.
const ETAG_MAX: usize = 64 << 20;
/// Largest manifest checked for its blobs before the native PUT.
const MANIFEST_MAX: usize = 4 << 20;
/// Largest native error body read back for translation.
const ERROR_MAX: usize = 64 << 10;

/// What a path below `/v2` addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `/v2/`.
    Base,
    /// `/v2/_catalog`.
    Catalog,
    /// `/v2/<image>/tags/list`.
    Tags { image: String },
    /// `/v2/<image>/manifests/<reference>`.
    Manifest { image: String, reference: String },
    /// `/v2/<image>/blobs/<digest>`.
    Blob { image: String, digest: String },
    /// `/v2/<image>/blobs/uploads/[<uuid>]`.
    Upload { image: String, uuid: Option<String> },
    /// `/v2/<image>/referrers/<digest>`.
    Referrers { image: String, digest: String },
    /// Anything else.
    Other,
}

/// The [`Op`] of `path` (below the repository, decoded, leading `/`).
pub fn parse(path: &str) -> Op {
    let Some(rest) = path.strip_prefix("/v2") else {
        return Op::Other;
    };
    if rest.is_empty() || rest == "/" {
        return Op::Base;
    }
    let Some(rest) = rest.strip_prefix('/') else {
        return Op::Other;
    };
    if matches!(rest, "_catalog" | "_catalog/") {
        return Op::Catalog;
    }
    let tail = |i: usize, marker: &str| rest[i + marker.len()..].to_string();
    if let Some(i) = rest.rfind("/blobs/uploads") {
        let uuid = rest[i + "/blobs/uploads".len()..].trim_matches('/');
        return Op::Upload {
            image: rest[..i].to_string(),
            uuid: (!uuid.is_empty()).then(|| uuid.to_string()),
        };
    }
    if let Some(i) = rest.rfind("/blobs/") {
        return Op::Blob {
            image: rest[..i].to_string(),
            digest: tail(i, "/blobs/"),
        };
    }
    if let Some(i) = rest.rfind("/manifests/") {
        return Op::Manifest {
            image: rest[..i].to_string(),
            reference: tail(i, "/manifests/"),
        };
    }
    if let Some(image) = rest.strip_suffix("/tags/list") {
        return Op::Tags {
            image: image.to_string(),
        };
    }
    if let Some(i) = rest.rfind("/referrers/") {
        return Op::Referrers {
            image: rest[..i].to_string(),
            digest: tail(i, "/referrers/"),
        };
    }
    Op::Other
}

/// Whether `reference` is a digest rather than a tag.
pub fn is_digest(reference: &str) -> bool {
    reference.contains(':')
}

/// A registry error: `{"errors":[{code,message,detail}]}` as JSON with the
/// API version header.
pub fn registry_error(status: StatusCode, code: &str, message: &str, detail: Value) -> Response {
    let body = json!({"errors":[{"code":code,"message":message,"detail":detail}]});
    let mut resp = (status, body.to_string()).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    h.insert(
        "Docker-Distribution-Api-Version",
        HeaderValue::from_static(API_VERSION),
    );
    resp
}

/// The Nexus answer of a proxy read the native registry could not resolve
/// because its upstream is unreachable (the native `MANIFEST_UNKNOWN` marked
/// [`UpstreamUnavailable`]): `503` `UNKNOWN`/`unknown`, no body for `HEAD`.
/// `None` for any other response.
///
/// [`UpstreamUnavailable`]: crate::api::handlers::oci_v2::UpstreamUnavailable
pub fn upstream_unavailable(method: &Method, response: &Response) -> Option<Response> {
    response
        .extensions()
        .get::<crate::api::handlers::oci_v2::UpstreamUnavailable>()?;
    let resp = registry_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "UNKNOWN",
        "unknown",
        Value::Null,
    );
    Some(if *method == Method::HEAD {
        let (parts, _) = resp.into_parts();
        Response::from_parts(parts, Body::empty())
    } else {
        resp
    })
}

/// `[{"Name":<image>},{"Tag":<reference>}]`.
fn name_tag(image: &str, reference: &str) -> Value {
    json!([{"Name": image}, {"Tag": reference}])
}

/// Nexus' `(code, message, detail)` for a native error `code` (with its
/// native `message`) on `op`.
pub fn nexus_error(op: &Op, method: &Method, code: &str, native: &str) -> (String, String, Value) {
    let own = |c: &str, m: &str, d: Value| (c.to_string(), m.to_string(), d);
    match code {
        "BLOB_UPLOAD_UNKNOWN" => {
            let detail = match op {
                Op::Upload { uuid: Some(u), .. } => json!(format!("Missing upload with uuid: {u}")),
                _ => Value::Null,
            };
            own(code, "blob upload unknown to registry", detail)
        }
        "DIGEST_INVALID" => match op {
            Op::Referrers { digest, .. } => own(
                code,
                "subject digest reference is not well-formed",
                json!({"digest": digest, "expected": "sha256:<64-hex> or sha512:<128-hex>"}),
            ),
            _ => {
                let lower = native.to_ascii_lowercase();
                let detail = if lower.contains("required") || lower.contains("missing") {
                    "digest missing"
                } else {
                    "digest mismatch"
                };
                own(
                    code,
                    "provided digest did not match uploaded content",
                    json!(detail),
                )
            }
        },
        "BLOB_UNKNOWN" => {
            let detail = match op {
                Op::Blob { digest, .. } => json!(digest),
                _ => Value::Null,
            };
            own(code, "blob unknown to registry", detail)
        }
        "MANIFEST_UNKNOWN" => match op {
            Op::Manifest { image, reference }
                if *method == Method::DELETE && !is_digest(reference) =>
            {
                own("TAG_UNKNOWN", "tag unknown", name_tag(image, reference))
            }
            Op::Manifest { image, reference } => {
                own(code, "manifest unknown", name_tag(image, reference))
            }
            _ => own(code, "manifest unknown", Value::Null),
        },
        "NAME_UNKNOWN" => {
            let detail = match op {
                Op::Tags { image }
                | Op::Manifest { image, .. }
                | Op::Blob { image, .. }
                | Op::Upload { image, .. }
                | Op::Referrers { image, .. } => json!([{ "Name": image }]),
                _ => Value::Null,
            };
            own(code, "repository name not known to registry", detail)
        }
        "UNAUTHORIZED" => own(code, UNAUTHORIZED_MESSAGE, Value::Null),
        _ => own(code, native, Value::Null),
    }
}

/// A native registry error response in Nexus' words; other responses pass.
pub async fn translate_error(op: &Op, method: &Method, response: Response) -> Response {
    let status = response.status();
    if !status.is_client_error() || *method == Method::HEAD {
        return response;
    }
    let (parts, body) = response.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a registry error document, capped at ERROR_MAX (64 KiB) (#1608)
    let bytes = match axum::body::to_bytes(body, ERROR_MAX).await {
        Ok(b) => b,
        Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
    };
    let first = serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| {
        let e = v.get("errors")?.get(0)?;
        Some((
            e.get("code")?.as_str()?.to_string(),
            e.get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ))
    });
    let Some((code, native)) = first else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    let (code, message, detail) = nexus_error(op, method, &code, &native);
    let mut out = registry_error(status, &code, &message, detail);
    for (k, v) in parts.headers.iter() {
        if k != header::CONTENT_LENGTH && k != header::CONTENT_TYPE {
            out.headers_mut().insert(k.clone(), v.clone());
        }
    }
    out
}

/// The `Location` a Nexus client sees for a native `location` on `op`.
/// `registry` is the absolute registry root of the repository
/// (`<base>/repository/<name>/v2`), `key` its native key.
pub fn location(op: &Op, method: &Method, key: &str, registry: &str, native: &str) -> String {
    if let (Op::Manifest { image, reference }, &Method::PUT) = (op, method) {
        return format!("{registry}/{image}/manifests/{reference}");
    }
    let prefix = format!("/v2/{}/", urlencoding::encode(key));
    match native.strip_prefix(&prefix) {
        Some(rest) => format!("/v2/{rest}"),
        None => native.to_string(),
    }
}

/// The absolute registry root of `key` under `base`.
pub fn registry_root(base: &str, key: &str) -> String {
    format!(
        "{}{CONTENT_PREFIX}/{}/v2",
        base.trim_end_matches('/'),
        urlencoding::encode(key)
    )
}

// ------------------------------------------------------------------ catalog

/// The query parameters of a catalog page.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub n: Option<usize>,
    pub last: Option<String>,
    pub cursor: Option<String>,
}

/// The [`Page`] of a query string.
pub fn page(query: Option<&str>) -> Page {
    let mut p = Page::default();
    for (k, v) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match k.as_ref() {
            "n" => p.n = v.parse().ok(),
            "last" => p.last = Some(v.into_owned()),
            "cursor" => p.cursor = Some(v.into_owned()),
            _ => {}
        }
    }
    p
}

fn cursor_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(|| {
        let mut k = [0u8; 32];
        k[..16].copy_from_slice(Uuid::new_v4().as_bytes());
        k[16..].copy_from_slice(Uuid::new_v4().as_bytes());
        k
    })
}

fn cursor_mac(name: &[u8]) -> [u8; 16] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(cursor_key()).expect("any key length");
    mac.update(name);
    let full = mac.finalize().into_bytes();
    let mut out = [0u8; 16];
    out.copy_from_slice(&full[..16]);
    out
}

/// The opaque cursor after `name`: base64url(name ‖ MAC).
pub fn cursor_for(name: &str) -> String {
    let mut raw = name.as_bytes().to_vec();
    raw.extend_from_slice(&cursor_mac(name.as_bytes()));
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

/// The name a cursor stands for, `None` for a forged one.
pub fn cursor_name(cursor: &str) -> Option<String> {
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()?;
    if raw.len() < 16 {
        return None;
    }
    let (name, mac) = raw.split_at(raw.len() - 16);
    let want = cursor_mac(name);
    // Constant-time enough for a 16-byte tag compared once per request.
    if want.iter().zip(mac).fold(0u8, |acc, (a, b)| acc | (a ^ b)) != 0 {
        return None;
    }
    String::from_utf8(name.to_vec()).ok()
}

/// One catalog page of the sorted `names`: the names and, when more follow,
/// the name the next page starts after.
pub fn paginate(
    names: Vec<String>,
    after: Option<&str>,
    n: Option<usize>,
) -> (Vec<String>, Option<String>) {
    let mut rest: Vec<String> = names
        .into_iter()
        .filter(|name| after.is_none_or(|a| name.as_str() > a))
        .collect();
    let Some(n) = n else {
        return (rest, None);
    };
    let more = rest.len() > n;
    rest.truncate(n);
    let next = if more { rest.last().cloned() } else { None };
    (rest, next)
}

/// The `Link` of the next catalog page: docker names `last` on the absolute
/// registry root, oci an opaque cursor relative to `/v2`.
pub fn next_link(oci: bool, registry: &str, n: usize, after: &str) -> String {
    if oci {
        format!(
            "</v2/_catalog?n={n}&cursor={}>; rel=\"next\"",
            cursor_for(after)
        )
    } else {
        format!(
            "<{registry}/_catalog?n={n}&last={}>; rel=\"next\"",
            urlencoding::encode(after)
        )
    }
}

// --------------------------------------------------------------------- blobs

/// The cached sha1 of the blob `digest`.
pub async fn cached_sha1(db: &StorePool, digest: &str) -> Option<String> {
    arsenal_store::query_scalar::<_, String>(
        "SELECT sha1 FROM nexus_docker_blob_sha1 WHERE digest = $1",
    )
    .bind(digest)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

async fn store_sha1(db: &StorePool, digest: &str, sha1: &str) {
    let _ = arsenal_store::query(
        "INSERT INTO nexus_docker_blob_sha1 (digest, sha1) VALUES ($1, $2) \
         ON CONFLICT (digest) DO NOTHING",
    )
    .bind(digest)
    .bind(sha1)
    .execute(db)
    .await;
}

fn set_etag(headers: &mut HeaderMap, sha1: &str) {
    if let Ok(v) = HeaderValue::from_str(&format!("\"{sha1}\"")) {
        headers.insert(header::ETAG, v);
    }
}

/// A blob read answered with its `ETag`. A `HEAD` whose sha1 is not cached
/// yet was forwarded as a `GET` (see [`head_as_get`]): its body is hashed
/// and dropped here.
pub async fn with_etag(db: &StorePool, digest: &str, head: bool, response: Response) -> Response {
    if response.status() != StatusCode::OK {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    if let Some(sha1) = cached_sha1(db, digest).await {
        set_etag(&mut parts.headers, &sha1);
        let body = if head { Body::empty() } else { body };
        return Response::from_parts(parts, body);
    }
    let len = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if len.is_none_or(|l| l > ETAG_MAX) {
        let body = if head { Body::empty() } else { body };
        return Response::from_parts(parts, body);
    }
    // At most ETAG_MAX bytes, bounded by the Content-Length checked above. A
    // `HEAD` only needs the digest, a `GET` sends the blob after it.
    let (sha1, body) = if head {
        let mut hasher = Sha1::new();
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(c) => hasher.update(&c),
                Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
            }
        }
        (hex::encode(hasher.finalize()), Body::empty())
    } else {
        match spool::hold(body, ETAG_MAX).await {
            Ok(b) => (hex::encode(Sha1::digest(&b)), spool::body(b)),
            Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
        }
    };
    store_sha1(db, digest, &sha1).await;
    set_etag(&mut parts.headers, &sha1);
    Response::from_parts(parts, body)
}

/// Whether a blob `HEAD` must be forwarded as a `GET` to learn the sha1.
pub async fn head_as_get(db: &StorePool, digest: &str) -> bool {
    cached_sha1(db, digest).await.is_none()
}

async fn holds_blob(
    db: &StorePool,
    repository: Uuid,
    digest: &str,
) -> Result<bool, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM oci_blobs WHERE repository_id = $1 AND digest = $2 \
           AND pending_delete_at IS NULL)",
    )
    .bind(repository)
    .bind(digest)
    .fetch_one(db)
    .await
}

/// Whether a live manifest of `repository` (tagged, a child of an index or a
/// referrer) uses the blob `digest`.
async fn blob_referenced(
    db: &StorePool,
    repository: Uuid,
    digest: &str,
) -> Result<bool, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM manifest_blob_refs b \
           WHERE b.repository_id = $1 AND b.blob_digest = $2 AND ( \
             EXISTS(SELECT 1 FROM oci_tags t WHERE t.repository_id = $1 \
                    AND t.manifest_digest = b.manifest_digest) \
          OR EXISTS(SELECT 1 FROM oci_manifest_refs m WHERE m.repository_id = $1 \
                    AND m.child_digest = b.manifest_digest) \
          OR EXISTS(SELECT 1 FROM oci_manifest_subjects s WHERE s.repository_id = $1 \
                    AND s.manifest_digest = b.manifest_digest)))",
    )
    .bind(repository)
    .bind(digest)
    .fetch_one(db)
    .await
}

fn db_failure(e: arsenal_store::Error) -> Response {
    crate::compat::nexus::error::NexusError::from(crate::error::AppError::Database(e.to_string()))
        .into_response()
}

/// `DELETE /v2/<image>/blobs/<digest>` on a hosted repository.
pub async fn delete_blob(db: &StorePool, repository: Uuid, digest: &str) -> Response {
    let unknown = || {
        registry_error(
            StatusCode::NOT_FOUND,
            "BLOB_UNKNOWN",
            "blob unknown to registry",
            json!(digest),
        )
    };
    match holds_blob(db, repository, digest).await {
        Ok(true) => {}
        Ok(false) => return unknown(),
        Err(e) => return db_failure(e),
    }
    match blob_referenced(db, repository, digest).await {
        Ok(false) => {}
        Ok(true) => {
            return registry_error(
                StatusCode::CONFLICT,
                "BLOB_REFERENCED",
                "blob is referenced by one or more live manifests",
                json!(digest),
            )
        }
        Err(e) => return db_failure(e),
    }
    // The row only: the storage object is shared by digest and swept by the
    // native blob GC once no repository holds it.
    if let Err(e) =
        arsenal_store::query("DELETE FROM oci_blobs WHERE repository_id = $1 AND digest = $2")
            .bind(repository)
            .bind(digest)
            .execute(db)
            .await
    {
        return db_failure(e);
    }
    let mut resp = StatusCode::ACCEPTED.into_response();
    resp.headers_mut().insert(
        "Docker-Distribution-Api-Version",
        HeaderValue::from_static(API_VERSION),
    );
    resp.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
    resp
}

/// The blobs an image manifest names (config first, then the layers; a
/// foreign layer with `urls` is not stored and so not required). An index
/// names manifests, not blobs: none.
pub fn manifest_blobs(doc: &Value) -> Vec<String> {
    if doc.get("manifests").is_some() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(d) = doc.pointer("/config/digest").and_then(Value::as_str) {
        out.push(d.to_string());
    }
    for layer in doc
        .get("layers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if layer.get("urls").is_some() {
            continue;
        }
        if let Some(d) = layer.get("digest").and_then(Value::as_str) {
            out.push(d.to_string());
        }
    }
    out
}

/// A manifest PUT whose blobs the repository does not all hold is
/// `400 BLOB_UNKNOWN` (detail: the first missing digest); otherwise the
/// request goes on with its body intact.
pub async fn check_manifest_blobs(
    db: &StorePool,
    repository: Uuid,
    request: Request,
) -> Result<Request, Response> {
    let (parts, body) = request.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a manifest PUT body, capped at MANIFEST_MAX (4 MiB); never a blob (#1608)
    let bytes: Bytes = match axum::body::to_bytes(body, MANIFEST_MAX).await {
        Ok(b) => b,
        Err(_) => {
            return Err(registry_error(
                StatusCode::BAD_REQUEST,
                "MANIFEST_INVALID",
                "manifest invalid",
                Value::Null,
            ))
        }
    };
    if let Ok(doc) = serde_json::from_slice::<Value>(&bytes) {
        for digest in manifest_blobs(&doc) {
            match holds_blob(db, repository, &digest).await {
                Ok(true) => {}
                Ok(false) => {
                    return Err(registry_error(
                        StatusCode::BAD_REQUEST,
                        "BLOB_UNKNOWN",
                        "blob unknown to registry",
                        json!(digest),
                    ))
                }
                Err(e) => return Err(db_failure(e)),
            }
        }
    }
    Ok(Request::from_parts(parts, Body::from(bytes)))
}

/// `GET /v2/` (and HEAD): `200`, no body.
pub fn base_answer(response: Response) -> Response {
    if response.status() != StatusCode::OK {
        return response;
    }
    let (mut parts, _) = response.into_parts();
    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
    parts.headers.insert(
        "Docker-Distribution-Api-Version",
        HeaderValue::from_static(API_VERSION),
    );
    Response::from_parts(parts, Body::empty())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_parse_into_registry_operations() {
        assert_eq!(parse("/v2/"), Op::Base);
        assert_eq!(parse("/v2"), Op::Base);
        assert_eq!(parse("/v2/_catalog"), Op::Catalog);
        assert_eq!(
            parse("/v2/lib/img/tags/list"),
            Op::Tags {
                image: "lib/img".into()
            }
        );
        assert_eq!(
            parse("/v2/img/manifests/1.0"),
            Op::Manifest {
                image: "img".into(),
                reference: "1.0".into()
            }
        );
        assert_eq!(
            parse("/v2/img/blobs/sha256:ab"),
            Op::Blob {
                image: "img".into(),
                digest: "sha256:ab".into()
            }
        );
        assert_eq!(
            parse("/v2/img/blobs/uploads/"),
            Op::Upload {
                image: "img".into(),
                uuid: None
            }
        );
        assert_eq!(
            parse("/v2/img/blobs/uploads/u-1"),
            Op::Upload {
                image: "img".into(),
                uuid: Some("u-1".into())
            }
        );
        assert_eq!(
            parse("/v2/app/referrers/sha256:1234"),
            Op::Referrers {
                image: "app".into(),
                digest: "sha256:1234".into()
            }
        );
        assert_eq!(parse("/other"), Op::Other);
        assert_eq!(parse("/v2x"), Op::Other);
    }

    #[test]
    fn native_errors_become_the_nexus_texts() {
        let m = |p: &str, method: Method, code: &str, native: &str| {
            nexus_error(&parse(p), &method, code, native)
        };
        assert_eq!(
            m(
                "/v2/img/blobs/uploads/u1",
                Method::GET,
                "BLOB_UPLOAD_UNKNOWN",
                "x"
            ),
            (
                "BLOB_UPLOAD_UNKNOWN".into(),
                "blob upload unknown to registry".into(),
                json!("Missing upload with uuid: u1")
            )
        );
        assert_eq!(
            m(
                "/v2/img/blobs/uploads/u1",
                Method::PUT,
                "DIGEST_INVALID",
                "digest mismatch: a != b"
            )
            .2,
            json!("digest mismatch")
        );
        assert_eq!(
            m(
                "/v2/img/blobs/uploads/u1",
                Method::PUT,
                "DIGEST_INVALID",
                "digest query parameter required"
            )
            .2,
            json!("digest missing")
        );
        assert_eq!(
            m(
                "/v2/app/referrers/sha256:1234",
                Method::GET,
                "DIGEST_INVALID",
                "x"
            ),
            (
                "DIGEST_INVALID".into(),
                "subject digest reference is not well-formed".into(),
                json!({"digest":"sha256:1234","expected":"sha256:<64-hex> or sha512:<128-hex>"})
            )
        );
        assert_eq!(
            m(
                "/v2/img/manifests/nope",
                Method::GET,
                "MANIFEST_UNKNOWN",
                "x"
            ),
            (
                "MANIFEST_UNKNOWN".into(),
                "manifest unknown".into(),
                json!([{"Name":"img"},{"Tag":"nope"}])
            )
        );
        assert_eq!(
            m(
                "/v2/img/manifests/nope",
                Method::DELETE,
                "MANIFEST_UNKNOWN",
                "x"
            )
            .0,
            "TAG_UNKNOWN"
        );
        assert_eq!(
            m(
                "/v2/img/manifests/sha256:a",
                Method::DELETE,
                "MANIFEST_UNKNOWN",
                "x"
            )
            .0,
            "MANIFEST_UNKNOWN"
        );
        assert_eq!(
            m("/v2/nope/tags/list", Method::GET, "NAME_UNKNOWN", "x"),
            (
                "NAME_UNKNOWN".into(),
                "repository name not known to registry".into(),
                json!([{"Name":"nope"}])
            )
        );
        assert_eq!(
            m("/v2/img/blobs/sha256:0", Method::GET, "BLOB_UNKNOWN", "x").2,
            json!("sha256:0")
        );
        assert_eq!(
            m("/v2/", Method::GET, "UNSUPPORTED", "native text"),
            ("UNSUPPORTED".into(), "native text".into(), Value::Null)
        );
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn an_error_response_is_rewritten_and_others_pass() {
        let native = (
            StatusCode::NOT_FOUND,
            r#"{"errors":[{"code":"MANIFEST_UNKNOWN","message":"manifest not found"}]}"#,
        )
            .into_response();
        let op = parse("/v2/img/manifests/x");
        let out = translate_error(&op, &Method::GET, native).await;
        assert_eq!(out.status(), StatusCode::NOT_FOUND);
        let b = axum::body::to_bytes(out.into_body(), 1 << 16)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["errors"][0]["message"], "manifest unknown");
        let ok = (StatusCode::OK, "body").into_response();
        let out = translate_error(&op, &Method::GET, ok).await;
        let b = axum::body::to_bytes(out.into_body(), 1 << 16)
            .await
            .unwrap();
        assert_eq!(&b[..], b"body");
        let html = (StatusCode::NOT_FOUND, "<html/>").into_response();
        let out = translate_error(&op, &Method::GET, html).await;
        let b = axum::body::to_bytes(out.into_body(), 1 << 16)
            .await
            .unwrap();
        assert_eq!(&b[..], b"<html/>");
    }

    #[test]
    fn locations_are_registry_relative_and_manifests_absolute() {
        let reg = registry_root("http://h:1/", "dh");
        assert_eq!(reg, "http://h:1/repository/dh/v2");
        let up = parse("/v2/img/blobs/uploads/");
        assert_eq!(
            location(&up, &Method::POST, "dh", &reg, "/v2/dh/img/blobs/uploads/u"),
            "/v2/img/blobs/uploads/u"
        );
        let man = parse("/v2/img/manifests/1.0");
        assert_eq!(
            location(
                &man,
                &Method::PUT,
                "dh",
                &reg,
                "/v2/dh/img/manifests/sha256:x"
            ),
            "http://h:1/repository/dh/v2/img/manifests/1.0"
        );
        assert_eq!(
            location(&up, &Method::POST, "dh", &reg, "https://s3/x"),
            "https://s3/x"
        );
    }

    #[test]
    fn catalogs_page_by_name_or_signed_cursor() {
        let names = || vec!["app".to_string(), "bpp".into(), "cpp".into()];
        assert_eq!(paginate(names(), None, None), (names(), None));
        assert_eq!(
            paginate(names(), None, Some(1)),
            (vec!["app".into()], Some("app".into()))
        );
        assert_eq!(
            paginate(names(), Some("app"), Some(2)),
            (vec!["bpp".into(), "cpp".into()], None)
        );
        let c = cursor_for("app1");
        assert!(c
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'));
        assert_eq!(cursor_name(&c).as_deref(), Some("app1"));
        assert_eq!(cursor_name("forged"), None);
        assert_eq!(
            next_link(false, "http://h/repository/r/v2", 1, "app"),
            "<http://h/repository/r/v2/_catalog?n=1&last=app>; rel=\"next\""
        );
        assert!(next_link(true, "x", 1, "app").starts_with("</v2/_catalog?n=1&cursor="));
        assert_eq!(
            page(Some("n=2&last=app&cursor=c")),
            Page {
                n: Some(2),
                last: Some("app".into()),
                cursor: Some("c".into())
            }
        );
    }

    #[test]
    fn manifests_name_config_and_stored_layers() {
        let doc = json!({"config":{"digest":"sha256:c"},
            "layers":[{"digest":"sha256:l"},{"digest":"sha256:f","urls":["http://x"]}]});
        assert_eq!(manifest_blobs(&doc), vec!["sha256:c", "sha256:l"]);
        assert!(manifest_blobs(&json!({"manifests":[{"digest":"sha256:m"}]})).is_empty());
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn the_base_endpoint_has_no_body() {
        let out = base_answer((StatusCode::OK, "{}").into_response());
        assert_eq!(
            out.headers()["Docker-Distribution-Api-Version"],
            API_VERSION
        );
        let b = axum::body::to_bytes(out.into_body(), 16).await.unwrap();
        assert!(b.is_empty());
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn registry_errors_carry_detail_and_version() {
        let r = registry_error(StatusCode::CONFLICT, "BLOB_REFERENCED", "m", json!("d"));
        assert_eq!(r.headers()["Docker-Distribution-Api-Version"], API_VERSION);
        let b = axum::body::to_bytes(r.into_body(), 1 << 10).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&b).unwrap(),
            json!({"errors":[{"code":"BLOB_REFERENCED","message":"m","detail":"d"}]})
        );
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn an_unreachable_upstream_is_a_503_not_a_miss() {
        let plain = registry_error(StatusCode::NOT_FOUND, "MANIFEST_UNKNOWN", "m", Value::Null);
        assert!(upstream_unavailable(&Method::GET, &plain).is_none());
        let mut marked = plain;
        marked
            .extensions_mut()
            .insert(crate::api::handlers::oci_v2::UpstreamUnavailable);
        let out = upstream_unavailable(&Method::GET, &marked).unwrap();
        assert_eq!(out.status(), StatusCode::SERVICE_UNAVAILABLE);
        let b = axum::body::to_bytes(out.into_body(), 1 << 10)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&b).unwrap(),
            json!({"errors":[{"code":"UNKNOWN","message":"unknown","detail":null}]})
        );
        let head = upstream_unavailable(&Method::HEAD, &marked).unwrap();
        assert_eq!(head.status(), StatusCode::SERVICE_UNAVAILABLE);
        let b = axum::body::to_bytes(head.into_body(), 16).await.unwrap();
        assert!(b.is_empty());
    }
}
