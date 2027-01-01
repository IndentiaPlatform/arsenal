//! The migration asset API (N3.10): `GET /v1/configuration/assets` and
//! `POST /v1/configuration/assets/<r>/import` (REQ-NEXUS-CONTENT-096, 097,
//! REQ-NEXUS-SYSTEM-024).
//!
//! Every `/v1/configuration*` call carries `X-Nexus-Migration-Protocol-Version:
//! 2` ([`protocol_check`], shared with the rest of the migration API). The
//! listing is the `/v1/assets` document of every asset of the repository in one
//! page, newest first, optionally bounded by `newerThan` / `olderThan` (epoch
//! milliseconds, exclusive, against `lastModified`). The import stores the
//! multipart `asset` part at `/<part filename>` as a raw `PUT` through the
//! content dispatcher, so the write policy and the native handler apply as for
//! a client upload. The endpoint permissions (`nexus:settings:read|update`) are
//! static rows of [`crate::compat::nexus::authz::ENDPOINTS`].

use axum::{
    extract::{multipart::MultipartRejection, Multipart, Path, Query, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Digest;
use tokio::io::AsyncWriteExt;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::base_url::NexusBaseUrl;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::handlers;

use super::assets::{self, AssetRow, Digests, RepoFacts};
use super::dispatch::NativeRouter;
use super::upload::{Caller, Content, Spooled, Write};

/// The migration protocol header and the one version this server speaks.
pub const PROTOCOL_HEADER: &str = "x-nexus-migration-protocol-version";
pub const PROTOCOL_VERSION: &str = "2";

const V1: &str = "/service/rest/v1";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{V1}/configuration/assets"), get(list))
        .route(
            &format!("{V1}/configuration/assets/{{repository}}/import"),
            post(import),
        )
}

/// `resp` with the protocol header the oracle echoes (200 and the protocol
/// 400s).
pub fn with_protocol(mut resp: Response) -> Response {
    resp.headers_mut().insert(
        HeaderName::from_static(PROTOCOL_HEADER),
        HeaderValue::from_static(PROTOCOL_VERSION),
    );
    resp
}

/// The protocol-version text of `headers`, `Ok` for version 2, else the
/// `400` error text.
pub fn protocol_error(headers: &HeaderMap) -> Option<String> {
    let Some(v) = headers.get(PROTOCOL_HEADER) else {
        return Some("Missing required header: X-Nexus-Migration-Protocol-Version".into());
    };
    let v = String::from_utf8_lossy(v.as_bytes()).trim().to_string();
    if v == PROTOCOL_VERSION {
        return None;
    }
    Some(format!(
        "Unsupported X-Nexus-Migration-Protocol-Version: {v}, this instance requires \
         {PROTOCOL_VERSION}. Use a migration tool version that speaks protocol {PROTOCOL_VERSION}."
    ))
}

/// The protocol check as the migration endpoints answer it: `400` with the
/// error text and the echoed header.
pub fn protocol_check(headers: &HeaderMap) -> Result<(), Response> {
    match protocol_error(headers) {
        None => Ok(()),
        Some(text) => Err(error_400(text)),
    }
}

fn error_400(text: impl Into<String>) -> Response {
    with_protocol(NexusError::error_obj(StatusCode::BAD_REQUEST, text).into_response())
}

#[derive(Debug, Default, Deserialize)]
pub struct MigrationQuery {
    pub repository: Option<String>,
    #[serde(rename = "continuationToken")]
    pub continuation_token: Option<String>,
    #[serde(rename = "newerThan")]
    pub newer_than: Option<String>,
    #[serde(rename = "olderThan")]
    pub older_than: Option<String>,
}

/// An epoch-millisecond bound; an unparsable one is ignored, as Nexus does
/// for an unknown long.
fn bound(v: Option<&str>) -> Option<i64> {
    v.and_then(|s| s.trim().parse().ok())
}

/// Whether an asset last updated at `at` lies strictly inside the window.
pub fn in_window(at: &DateTime<Utc>, newer: Option<i64>, older: Option<i64>) -> bool {
    let ms = at.timestamp_millis();
    newer.is_none_or(|n| ms > n) && older.is_none_or(|o| ms < o)
}

/// Newest first (last update, then path for a stable order).
fn newest_first(rows: &mut [AssetRow]) {
    rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.path.cmp(&b.path)));
}

/// `GET /v1/configuration/assets?repository=<r>[&newerThan][&olderThan]`
/// (REQ-NEXUS-CONTENT-096, REQ-NEXUS-SYSTEM-024).
pub async fn list(
    State(state): State<SharedState>,
    base: NexusBaseUrl,
    headers: HeaderMap,
    Query(q): Query<MigrationQuery>,
) -> Response {
    if let Err(resp) = protocol_check(&headers) {
        return resp;
    }
    let Some(name) = q.repository.as_deref().filter(|n| !n.is_empty()) else {
        return NexusError::siesta(StatusCode::UNPROCESSABLE_ENTITY).into_response();
    };
    let r = match handlers::find(&state, name).await {
        Ok(Some(r)) => r,
        Ok(None) => return NexusError::siesta(StatusCode::NOT_FOUND).into_response(),
        Err(e) => return e.into_response(),
    };
    let (newer, older) = (
        bound(q.newer_than.as_deref()),
        bound(q.older_than.as_deref()),
    );
    let mut rows: Vec<AssetRow> = match assets::nexus_rows(&state, &r).await {
        Ok(rows) => rows
            .into_iter()
            .filter(|a| in_window(&a.updated_at, newer, older))
            .collect(),
        Err(e) => return assets::db_err(e),
    };
    newest_first(&mut rows);
    assets::complete(&state, &r, &mut rows).await;
    let facts = RepoFacts::of(&r);
    let items: Vec<Value> = rows
        .iter()
        .map(|a| assets::render(&base, &facts, a))
        .collect();
    with_protocol(Json(json!({"items": items, "continuationToken": null})).into_response())
}

/// The import answer: the asset keys of `/v1/assets` without the format
/// object, only `path`, `repository` and `checksum` filled in.
pub fn imported(repository: &str, path: &str, checksum: Value) -> Value {
    let mut doc = serde_json::Map::new();
    for key in [
        "downloadUrl",
        "id",
        "format",
        "contentType",
        "lastModified",
        "lastDownloaded",
        "uploader",
        "uploaderIp",
        "fileSize",
        "blobCreated",
        "blobUpdated",
        "blobStoreName",
        "blobRef",
        "lastVerified",
        "registryUrl",
    ] {
        doc.insert(key.into(), Value::Null);
    }
    doc.insert("path".into(), json!(path));
    doc.insert("repository".into(), json!(repository));
    doc.insert("checksum".into(), checksum);
    Value::Object(doc)
}

/// The repository path of an imported part file name (no leading `/`;
/// empty and dot segments dropped). `None` when nothing is left.
pub fn import_path(file_name: &str) -> Option<String> {
    let segs: Vec<&str> = file_name
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect();
    (!segs.is_empty()).then(|| segs.join("/"))
}

/// What the request's media type allows: no body type is a missing part
/// (`400`), anything but multipart is `415`.
fn media_refusal(headers: &HeaderMap) -> Option<Response> {
    let ct = headers.get(header::CONTENT_TYPE)?.to_str().unwrap_or("");
    if ct
        .trim()
        .to_ascii_lowercase()
        .starts_with("multipart/form-data")
    {
        None
    } else {
        Some(NexusError::empty(StatusCode::UNSUPPORTED_MEDIA_TYPE).into_response())
    }
}

/// The spooled `asset` part with its four digests.
struct Part {
    file: Spooled,
    checksum: Value,
}

async fn read_asset(mut multipart: Multipart) -> Result<Option<Part>, Response> {
    let failed = || error_400("Asset import failed");
    let io = |e: std::io::Error| NexusError::server_text(e.to_string()).into_response();
    while let Some(mut field) = multipart.next_field().await.map_err(|_| failed())? {
        if field.name() != Some("asset") {
            continue;
        }
        let file_name = field.file_name().map(str::to_string);
        let tmp = tempfile::NamedTempFile::new().map_err(io)?.into_temp_path();
        let mut out = tokio::fs::File::create(&tmp).await.map_err(io)?;
        let (mut digests, mut sha256, mut len) = (Digests::default(), sha2::Sha256::new(), 0u64);
        while let Some(chunk) = field.chunk().await.map_err(|_| failed())? {
            len += chunk.len() as u64;
            digests.update(&chunk);
            sha256.update(&chunk);
            out.write_all(&chunk).await.map_err(io)?;
        }
        out.flush().await.map_err(io)?;
        let (md5, sha1, sha512) = digests.finish();
        return Ok(Some(Part {
            file: Spooled {
                path: tmp,
                len,
                file_name,
            },
            checksum: json!({
                "sha1": sha1,
                "sha512": sha512,
                "sha256": hex::encode(sha256.finalize()),
                "md5": md5,
            }),
        }));
    }
    Ok(None)
}

/// `POST /v1/configuration/assets/<r>/import` (multipart `asset`) → `201`
/// (REQ-NEXUS-CONTENT-097).
#[allow(clippy::too_many_arguments)]
pub async fn import(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Extension(native): Extension<NativeRouter>,
    Path(repository): Path<String>,
    headers: HeaderMap,
    multipart: Result<Multipart, MultipartRejection>,
) -> Response {
    if let Err(resp) = protocol_check(&headers) {
        return resp;
    }
    if let Some(resp) = media_refusal(&headers) {
        return resp;
    }
    let r = match handlers::find(&state, &repository).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            return NexusError::error_obj(
                StatusCode::NOT_FOUND,
                format!("Repository '{repository}' not found"),
            )
            .into_response()
        }
        Err(e) => return e.into_response(),
    };
    let Ok(multipart) = multipart else {
        return error_400("Asset import failed");
    };
    let part = match read_asset(multipart).await {
        Ok(Some(p)) => p,
        Ok(None) => return error_400("Asset import failed"),
        Err(resp) => return resp,
    };
    let Some(path) = part.file.file_name.as_deref().and_then(import_path) else {
        return error_400("Asset import failed");
    };
    let caller = Caller {
        state: &state,
        native: &native,
        headers: &headers,
        principal: NexusPrincipal::User(user.0.clone()),
        authz,
    };
    let write = Write {
        path: path.clone(),
        content: Content::File(&part.file),
    };
    let resp = caller.put(&r.repo.key, &write).await;
    if resp.status() == StatusCode::FORBIDDEN {
        return NexusError::siesta(StatusCode::FORBIDDEN).into_response();
    }
    if !resp.status().is_success() {
        tracing::info!(repo = %r.repo.key, %path, status = %resp.status(), "nexus migration import refused");
        return error_400("Asset import failed");
    }
    let doc = imported(&r.repo.key, &format!("/{path}"), part.checksum);
    with_protocol((StatusCode::CREATED, Json(doc)).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn h(v: Option<&str>) -> HeaderMap {
        let mut m = HeaderMap::new();
        if let Some(v) = v {
            m.insert(PROTOCOL_HEADER, HeaderValue::from_str(v).unwrap());
        }
        m
    }

    #[test]
    fn protocol_header_texts() {
        assert_eq!(protocol_error(&h(Some("2"))), None);
        assert_eq!(
            protocol_error(&h(None)).unwrap(),
            "Missing required header: X-Nexus-Migration-Protocol-Version"
        );
        assert_eq!(
            protocol_error(&h(Some("3"))).unwrap(),
            "Unsupported X-Nexus-Migration-Protocol-Version: 3, this instance requires 2. \
             Use a migration tool version that speaks protocol 2."
        );
    }

    #[tokio::test]
    async fn protocol_refusal_echoes_the_header() {
        let resp = protocol_check(&h(Some("1"))).unwrap_err();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(resp.headers().get(PROTOCOL_HEADER).unwrap(), "2");
    }

    #[test]
    fn window_bounds_are_exclusive() {
        let at = Utc.timestamp_millis_opt(5_000).unwrap();
        assert!(in_window(&at, None, None));
        assert!(in_window(&at, Some(4_999), Some(5_001)));
        assert!(!in_window(&at, Some(5_000), None));
        assert!(!in_window(&at, None, Some(5_000)));
        assert_eq!(bound(Some("12")), Some(12));
        assert_eq!(bound(Some("x")), None);
    }

    #[test]
    fn import_paths_keep_subdirectories() {
        assert_eq!(
            import_path("sub/dir/imp.txt").as_deref(),
            Some("sub/dir/imp.txt")
        );
        assert_eq!(import_path("/a//../b.txt").as_deref(), Some("a/b.txt"));
        assert_eq!(import_path("imp.txt").as_deref(), Some("imp.txt"));
        assert_eq!(import_path("/"), None);
    }

    #[test]
    fn imported_document_has_the_18_asset_keys() {
        let doc = imported("r", "/a.txt", json!({"md5": "m"}));
        let mut keys: Vec<_> = doc.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys.len(), 18);
        assert!(!keys.contains(&"raw".to_string()));
        assert_eq!(doc["path"], "/a.txt");
        assert_eq!(doc["repository"], "r");
        assert!(doc["fileSize"].is_null());
    }

    #[test]
    fn media_types() {
        let mut m = HeaderMap::new();
        assert!(media_refusal(&m).is_none());
        m.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        assert_eq!(
            media_refusal(&m).unwrap().status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        m.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("multipart/form-data; boundary=x"),
        );
        assert!(media_refusal(&m).is_none());
    }
}
