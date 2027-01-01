//! Artifactory operations on container repositories that the registry API
//! does not have under these names:
//!
//! - the generic delete of a tag folder, `DELETE /artifactory/<key>/<image>/<tag>`
//!   (REQ-OCI-033), over the synthetic layout of [`crate::compat::oci_storage`];
//! - the multi-arch delete, `DELETE /artifactory/api/docker/<key>/v2/delete`
//!   (REQ-OCI-032);
//! - promotion, `POST /artifactory/api/docker/<key>/v2/promote` (REQ-OCI-042).
//!
//! Each one is a sequence of native registry calls made as the caller
//! (manifest GET/PUT/DELETE, blob HEAD, cross-repository mount, upload), so
//! authentication, permissions, download gates and quota are the registry's
//! own.

use axum::{
    body::Body,
    extract::Request,
    http::{header, request::Parts, HeaderValue, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

use super::deploy::CloneParts;
use super::{read_capped, rebuild, translate};
use crate::api::SharedState;
use crate::compat::auth::CompatAuthState;
use crate::compat::error::ArtifactoryError;
use crate::compat::events::docker as docker_events;
use crate::compat::oci_storage::{self, TagRow};
use crate::compat::security::path_grants::PathGrant;

/// Every manifest media type the registry stores.
const ACCEPT_MANIFESTS: &str = "application/vnd.oci.image.manifest.v1+json, \
application/vnd.oci.image.index.v1+json, \
application/vnd.docker.distribution.manifest.v2+json, \
application/vnd.docker.distribution.manifest.list.v2+json";

/// Largest manifest the promotion reads.
const MANIFEST_CAP: usize = 4 * 1024 * 1024;

/// Which docker API under `/artifactory/api/docker/<key>/` a request names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockerApi {
    Promote,
    Delete,
}

impl DockerApi {
    /// `v2/promote` (POST) and `v2/delete` (DELETE).
    pub fn classify(method: &Method, rest: &str) -> Option<Self> {
        match (method, rest.trim_end_matches('/')) {
            (&Method::POST, "v2/promote") => Some(Self::Promote),
            (&Method::DELETE, "v2/delete") => Some(Self::Delete),
            _ => None,
        }
    }
}

/// The promotion request body.
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Promotion {
    pub target_repo: String,
    pub docker_repository: String,
    pub tag: String,
    #[serde(default)]
    pub target_docker_repository: Option<String>,
    #[serde(default)]
    pub target_tag: Option<String>,
    #[serde(default)]
    pub copy: bool,
}

impl Promotion {
    /// `(source image, target image, target tag)`. A target left out, or
    /// sent empty (`jf rt docker-promote` sends `""` for the options not
    /// given, REQ-JF-CLI-018), is the source's.
    pub fn names(&self) -> (String, String, String) {
        let image = self.docker_repository.trim_matches('/').to_string();
        let dst_image = self
            .target_docker_repository
            .as_deref()
            .map(|s| s.trim_matches('/'))
            .filter(|s| !s.is_empty())
            .map_or_else(|| image.clone(), str::to_string);
        let dst_tag = self
            .target_tag
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.tag)
            .to_string();
        (image, dst_image, dst_tag)
    }
}

/// The multi-arch delete request body.
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagDelete {
    pub docker_repository: String,
    pub tag: String,
}

/// The config and (non-foreign) layer digests of an image manifest; the
/// child manifest digests are not blobs and are not listed.
pub fn blob_digests(manifest: &Value) -> Vec<String> {
    let foreign = |d: &Value| {
        d.get("mediaType")
            .and_then(Value::as_str)
            .is_some_and(|t| t.contains("foreign"))
            || d.get("urls")
                .and_then(Value::as_array)
                .is_some_and(|u| !u.is_empty())
    };
    let mut out: Vec<String> = Vec::new();
    let config = manifest.get("config").into_iter();
    let layers = manifest
        .get("layers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    for d in config.chain(layers) {
        if foreign(d) {
            continue;
        }
        if let Some(digest) = d.get("digest").and_then(Value::as_str) {
            if !out.iter().any(|x| x == digest) {
                out.push(digest.to_string());
            }
        }
    }
    out
}

/// The path (and query) of an upload `Location`, absolute or not.
pub fn location_path(location: &str) -> Option<String> {
    if location.starts_with('/') {
        return Some(location.to_string());
    }
    let uri: Uri = location.parse().ok()?;
    uri.path_and_query().map(|p| p.as_str().to_string())
}

fn with_query(path: &str, key: &str, value: &str) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };
    format!("{path}{sep}{key}={}", urlencoding::encode(value))
}

/// One native call as the caller of `parts`.
pub(super) async fn call(
    native: &Router,
    parts: &Parts,
    method: Method,
    target: &str,
    headers: &[(header::HeaderName, &str)],
    body: Body,
) -> Response {
    let mut p = parts.clone_without_body();
    p.method = method;
    let Ok(uri) = target.parse::<Uri>() else {
        return ArtifactoryError::bad_request("Invalid registry path").into_response();
    };
    let path = uri.path().to_string();
    p.uri = uri;
    for h in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::ACCEPT,
        header::RANGE,
        header::TRANSFER_ENCODING,
    ] {
        p.headers.remove(h);
    }
    for (name, value) in headers {
        if let Ok(v) = HeaderValue::from_str(value) {
            p.headers.insert(name.clone(), v);
        }
    }
    let request = match rebuild(Request::from_parts(p, body), &path) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match native.clone().oneshot(request).await {
        Ok(r) => r,
        Err(never) => match never {},
    }
}

/// `/v2/<key>/<image>/<kind>/<reference>`, every segment percent-encoded
/// (the image keeps its `/` separators, a reference its `:`), so a body value can never add a
/// path segment or a query to the native call (third review, item 27).
pub(super) fn v2_url(key: &str, image: &str, kind: &str, reference: &str) -> String {
    let image: Vec<String> = image
        .split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect();
    format!(
        "/v2/{}/{}/{kind}/{}",
        urlencoding::encode(key),
        image.join("/"),
        // `:` is a valid path character and a digest's separator.
        urlencoding::encode(reference).replace("%3A", ":")
    )
}

fn manifests_url(key: &str, image: &str, reference: &str) -> String {
    v2_url(key, image, "manifests", reference)
}

/// Whether a request names a usable image and tag: no empty, `.` or `..`
/// segment (encoding keeps those as they are).
fn names_ok(image: &str, tag: &str) -> bool {
    let bad = |s: &str| s.is_empty() || s == "." || s == "..";
    !bad(tag) && !image.split('/').any(bad)
}

fn bad_names(image: &str, tag: &str) -> Response {
    ArtifactoryError::bad_request(format!("Invalid image or tag '{image}:{tag}'")).into_response()
}

/// A fetched manifest: body, media type.
struct Manifest {
    body: Vec<u8>,
    content_type: String,
}

async fn get_manifest(
    native: &Router,
    parts: &Parts,
    key: &str,
    image: &str,
    reference: &str,
) -> Result<Manifest, Response> {
    let resp = call(
        native,
        parts,
        Method::GET,
        &manifests_url(key, image, reference),
        &[(header::ACCEPT, ACCEPT_MANIFESTS)],
        Body::empty(),
    )
    .await;
    if resp.status() != StatusCode::OK {
        return Err(translate(&Method::GET, resp).await);
    }
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = crate::compat::oci::capped_body(resp.into_body(), MANIFEST_CAP)
        .await
        .ok_or_else(|| {
            ArtifactoryError::bad_request(format!("Manifest {image}:{reference} is too large"))
                .into_response()
        })?;
    Ok(Manifest {
        body: body.to_vec(),
        content_type,
    })
}

async fn put_manifest(
    native: &Router,
    parts: &Parts,
    key: &str,
    image: &str,
    reference: &str,
    m: &Manifest,
) -> Result<(), Response> {
    let resp = call(
        native,
        parts,
        Method::PUT,
        &manifests_url(key, image, reference),
        &[(header::CONTENT_TYPE, &m.content_type)],
        Body::from(m.body.clone()),
    )
    .await;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(translate(&Method::PUT, resp).await)
    }
}

/// Make blob `digest` of `src/image` present in `dst/dst_image`: already
/// there, mounted, or streamed through an upload session.
#[allow(clippy::too_many_arguments)]
async fn copy_blob(
    native: &Router,
    parts: &Parts,
    src: &str,
    image: &str,
    dst: &str,
    dst_image: &str,
    digest: &str,
) -> Result<(), Response> {
    let head = call(
        native,
        parts,
        Method::HEAD,
        &v2_url(dst, dst_image, "blobs", digest),
        &[],
        Body::empty(),
    )
    .await;
    if head.status() == StatusCode::OK {
        return Ok(());
    }
    let start = v2_url(dst, dst_image, "blobs", "uploads") + "/";
    let start = with_query(
        &with_query(&start, "mount", digest),
        "from",
        &format!("{src}/{image}"),
    );
    let mount = call(native, parts, Method::POST, &start, &[], Body::empty()).await;
    match mount.status() {
        StatusCode::CREATED => return Ok(()),
        StatusCode::ACCEPTED => {}
        _ => return Err(translate(&Method::POST, mount).await),
    }
    let Some(location) = mount
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .and_then(location_path)
    else {
        return Err(ArtifactoryError::new(
            StatusCode::BAD_GATEWAY,
            "The registry opened an upload without a location",
        )
        .into_response());
    };
    let blob = call(
        native,
        parts,
        Method::GET,
        &v2_url(src, image, "blobs", digest),
        &[],
        Body::empty(),
    )
    .await;
    if blob.status() != StatusCode::OK {
        return Err(translate(&Method::GET, blob).await);
    }
    let length = blob
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut headers = vec![(header::CONTENT_TYPE, "application/octet-stream")];
    if let Some(l) = length.as_deref() {
        headers.push((header::CONTENT_LENGTH, l));
    }
    let put = call(
        native,
        parts,
        Method::PUT,
        &with_query(&location, "digest", digest),
        &headers,
        blob.into_body(),
    )
    .await;
    if put.status().is_success() {
        Ok(())
    } else {
        Err(translate(&Method::PUT, put).await)
    }
}

async fn repo_id(state: &SharedState, key: &str) -> Option<(Uuid, String, String)> {
    arsenal_store::query_as(
        "SELECT id, format::text, repo_type::text FROM repositories \
         WHERE key = $1 AND key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

async fn read_json<T: for<'de> Deserialize<'de>>(body: Body) -> Result<T, Response> {
    let bytes = read_capped(body)
        .await
        .ok_or_else(|| ArtifactoryError::bad_request("Request body too large").into_response())?;
    serde_json::from_slice(&bytes).map_err(|e| {
        ArtifactoryError::bad_request(format!("Malformed request body: {e}")).into_response()
    })
}

/// `POST /artifactory/api/docker/<key>/v2/promote` (REQ-OCI-042).
pub async fn promote(state: &SharedState, native: Router, request: Request, src: &str) -> Response {
    let (parts, body) = request.into_parts();
    let p: Promotion = match read_json(body).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    let (image, dst_image, dst_tag) = p.names();
    for (image, tag) in [(&image, &p.tag), (&dst_image, &dst_tag)] {
        if !names_ok(image, tag) {
            return bad_names(image, tag);
        }
    }
    // The source read goes first: it authenticates the caller.
    let root = match get_manifest(&native, &parts, src, &image, &p.tag).await {
        Ok(m) => m,
        Err(r) => return r,
    };
    let dst = p.target_repo.as_str();
    match repo_id(state, dst).await {
        Some((_, format, rtype))
            if oci_storage::is_container_format(&format) && rtype == "local" => {}
        _ => {
            return ArtifactoryError::bad_request(format!(
                "Target repository '{dst}' does not exist or is not a local docker repository"
            ))
            .into_response()
        }
    }
    let root_json: Value = serde_json::from_slice(&root.body).unwrap_or(Value::Null);
    let mut images = Vec::new();
    if oci_storage::is_index_type(&root.content_type) {
        for child in crate::api::handlers::oci_v2::extract_child_digests(&root.body) {
            match get_manifest(&native, &parts, src, &image, &child).await {
                Ok(m) => images.push((child, m)),
                Err(r) => return r,
            }
        }
    }
    let mut blobs: Vec<String> = blob_digests(&root_json);
    for (_, m) in &images {
        let v: Value = serde_json::from_slice(&m.body).unwrap_or(Value::Null);
        blobs.extend(blob_digests(&v));
    }
    let mut seen = std::collections::HashSet::new();
    blobs.retain(|d| seen.insert(d.clone()));
    for d in &blobs {
        if let Err(r) = copy_blob(&native, &parts, src, &image, dst, &dst_image, d).await {
            return r;
        }
    }
    for (digest, m) in &images {
        if let Err(r) = put_manifest(&native, &parts, dst, &dst_image, digest, m).await {
            return r;
        }
    }
    if let Err(r) = put_manifest(&native, &parts, dst, &dst_image, &dst_tag, &root).await {
        return r;
    }
    let same = src == dst && image == dst_image && p.tag == dst_tag;
    if !p.copy && !same {
        let resp = call(
            &native,
            &parts,
            Method::DELETE,
            &manifests_url(src, &image, &p.tag),
            &[],
            Body::empty(),
        )
        .await;
        if !resp.status().is_success() {
            return translate(&Method::DELETE, resp).await;
        }
    }
    let promoted = docker_events::ImageRef {
        repo: src,
        image: &image,
        tag: &p.tag,
    };
    docker_events::promoted(
        state,
        &parts,
        &promoted,
        dst,
        &dst_tag,
        (&root.body, &root.content_type),
    )
    .await;
    Json(json!({
        "messages": [{"level": "INFO", "message": "Promotion ended successfully"}]
    }))
    .into_response()
}

/// Whether manifest `child` of index `parent` is still needed by something
/// else in the repository: another tag, or another index.
async fn child_in_use(state: &SharedState, repo: Uuid, parent: &str, child: &str) -> bool {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM oci_tags WHERE repository_id = $1 \
                AND manifest_digest = $3 AND tag <> $3) \
             OR EXISTS (SELECT 1 FROM oci_manifest_refs WHERE repository_id = $1 \
                AND child_digest = $3 AND parent_digest <> $2)",
    )
    .bind(repo)
    .bind(parent)
    .bind(child)
    .fetch_one(&state.db)
    .await
    .unwrap_or(true)
}

/// Delete one tag (or by-digest reference) through the registry; for an
/// index no longer tagged anywhere, also its children nothing else uses.
/// `Ok(true)` when the registry deleted the reference, `Ok(false)` when it
/// answered `404` (already gone, or hidden from the caller): nothing more
/// is done for it then (R20).
async fn delete_tag(
    state: &SharedState,
    native: &Router,
    parts: &Parts,
    key: &str,
    repo: Uuid,
    row: &TagRow,
) -> Result<bool, Response> {
    let children = if oci_storage::is_index_type(&row.content_type) {
        oci_storage::index_children(state, repo, &row.digest).await
    } else {
        Vec::new()
    };
    let resp = call(
        native,
        parts,
        Method::DELETE,
        &manifests_url(key, &row.name, &row.tag),
        &[],
        Body::empty(),
    )
    .await;
    match super::folder::outcome(resp.status()) {
        super::folder::FileDelete::Deleted => {}
        super::folder::FileDelete::Gone => return Ok(false),
        super::folder::FileDelete::Failed => return Err(translate(&Method::DELETE, resp).await),
    }
    if children.is_empty() {
        return Ok(true);
    }
    let index_tagged: bool = arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM oci_tags WHERE repository_id = $1 AND manifest_digest = $2)",
    )
    .bind(repo)
    .bind(&row.digest)
    .fetch_one(&state.db)
    .await
    .unwrap_or(true);
    if index_tagged {
        return Ok(true);
    }
    for child in children {
        if child_in_use(state, repo, &row.digest, &child).await {
            continue;
        }
        let resp = call(
            native,
            parts,
            Method::DELETE,
            &manifests_url(key, &row.name, &child),
            &[],
            Body::empty(),
        )
        .await;
        if !resp.status().is_success() && resp.status() != StatusCode::NOT_FOUND {
            return Err(translate(&Method::DELETE, resp).await);
        }
    }
    Ok(true)
}

/// Delete the given tags: named tags first, then by-digest references (a
/// by-digest delete also drops every tag pointing at it). The number of
/// references the registry deleted; `0` when every one answered `404`.
async fn delete_rows(
    state: &SharedState,
    native: &Router,
    parts: &Parts,
    key: &str,
    repo: Uuid,
    mut rows: Vec<TagRow>,
) -> Result<usize, Response> {
    rows.sort_by_key(|r| r.tag.starts_with("sha256:"));
    let mut deleted = 0;
    for row in &rows {
        if delete_tag(state, native, parts, key, repo, row).await? {
            deleted += 1;
        }
    }
    Ok(deleted)
}

/// `DELETE /artifactory/<key>/<folder>` on a local container repository
/// (REQ-OCI-033): the tags below the folder go through the registry.
/// The caller must read and delete every tag's manifest path (its
/// path-scoped grant or a native repository-wide permission) before any
/// tag is deleted (R20): a caller who cannot read the repository gets the
/// `404` of a missing folder, one who cannot delete `403`; nothing is
/// deleted either way. `404` also when every tag was already gone.
pub async fn delete_folder(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    request: Request,
    grant: &PathGrant,
    key: &str,
    path: &str,
) -> Response {
    let (parts, _) = request.into_parts();
    let folder = super::folder::folder_of(path).unwrap_or_default();
    let missing = || {
        ArtifactoryError::not_found(format!("Could not locate artifact '{key}/{path}'"))
            .into_response()
    };
    if folder.is_empty() {
        return ArtifactoryError::bad_request("Deleting a repository root is not supported")
            .into_response();
    }
    let Some((repo, _, _)) = repo_id(state, key).await else {
        return missing();
    };
    let rows: Vec<TagRow> = oci_storage::tags(state, repo, &folder)
        .await
        .into_iter()
        .filter(|r| r.deleted_by(&folder))
        .collect();
    if rows.is_empty() {
        return missing();
    }
    let paths: Vec<String> = rows.iter().map(TagRow::manifest_path).collect();
    let user = match super::access::caller(auth, grant, &parts).await {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    if let Err(refusal) =
        super::access::multi_delete(state, user.as_ref(), grant, repo, key, &paths).await
    {
        return refusal.unwrap_or_else(missing);
    }
    let removed = rows.clone();
    let deleted = grant
        .clone()
        .scope(delete_rows(state, &native, &parts, key, repo, rows))
        .await;
    match deleted {
        Ok(0) => missing(),
        Ok(_) => {
            docker_events::deleted(state, &parts, user.as_ref(), key, repo, &removed).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(r) => r,
    }
}

/// `DELETE /artifactory/api/docker/<key>/v2/delete` (REQ-OCI-032).
pub async fn delete_api(
    state: &SharedState,
    native: Router,
    request: Request,
    key: &str,
) -> Response {
    let (parts, body) = request.into_parts();
    let d: TagDelete = match read_json(body).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    let image = d.docker_repository.trim_matches('/');
    if !names_ok(image, &d.tag) {
        return bad_names(image, &d.tag);
    }
    let folder = format!("{image}/{}", d.tag);
    let missing = || {
        ArtifactoryError::not_found(format!("Tag {image}:{} not found in '{key}'", d.tag))
            .into_response()
    };
    let Some((repo, _, _)) = repo_id(state, key).await else {
        return missing();
    };
    let rows: Vec<TagRow> = oci_storage::tags(state, repo, &folder)
        .await
        .into_iter()
        .filter(|r| r.folder() == folder)
        .collect();
    if rows.is_empty() {
        // Let the registry decide between 401/403 and 404.
        let probe = call(
            &native,
            &parts,
            Method::HEAD,
            &manifests_url(key, image, &d.tag),
            &[(header::ACCEPT, ACCEPT_MANIFESTS)],
            Body::empty(),
        )
        .await;
        return match probe.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                translate(&Method::GET, probe).await
            }
            _ => missing(),
        };
    }
    match delete_rows(state, &native, &parts, key, repo, rows).await {
        Ok(0) => missing(),
        Ok(_) => Json(json!({"messages": [{"level": "INFO",
            "message": format!("Deleted {image}:{}", d.tag)}]}))
        .into_response(),
        Err(r) => r,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promote_urls_encode_every_segment() {
        assert_eq!(
            manifests_url("d", "library/nginx", "1.25"),
            "/v2/d/library/nginx/manifests/1.25"
        );
        assert_eq!(
            manifests_url("d", "a b/c?x=1", "t#f"),
            "/v2/d/a%20b/c%3Fx%3D1/manifests/t%23f"
        );
        assert_eq!(
            v2_url("d", "img", "blobs", "sha256:ab"),
            "/v2/d/img/blobs/sha256:ab"
        );
        assert!(names_ok("library/nginx", "latest"));
        for (image, tag) in [
            ("a/../b", "t"),
            ("a//b", "t"),
            ("", "t"),
            ("a", ".."),
            ("a", ""),
        ] {
            assert!(!names_ok(image, tag), "{image}:{tag}");
        }
    }

    #[test]
    fn docker_api_paths() {
        assert_eq!(
            DockerApi::classify(&Method::POST, "v2/promote"),
            Some(DockerApi::Promote)
        );
        assert_eq!(
            DockerApi::classify(&Method::POST, "v2/promote/"),
            Some(DockerApi::Promote)
        );
        assert_eq!(
            DockerApi::classify(&Method::DELETE, "v2/delete"),
            Some(DockerApi::Delete)
        );
        assert_eq!(DockerApi::classify(&Method::GET, "v2/promote"), None);
        assert_eq!(DockerApi::classify(&Method::DELETE, "v2/app/x"), None);
    }

    #[test]
    fn promotion_body_defaults() {
        let p: Promotion = serde_json::from_value(json!({
            "targetRepo": "dst", "dockerRepository": "app", "tag": "1"
        }))
        .unwrap();
        assert_eq!(p.target_repo, "dst");
        assert!(!p.copy);
        assert_eq!(p.target_tag, None);
        let p: Promotion = serde_json::from_value(json!({
            "targetRepo": "dst", "dockerRepository": "app", "tag": "1",
            "targetTag": "promoted", "copy": true, "targetDockerRepository": "b/c"
        }))
        .unwrap();
        assert!(p.copy);
        assert_eq!(p.target_tag.as_deref(), Some("promoted"));
        assert_eq!(p.target_docker_repository.as_deref(), Some("b/c"));
        assert!(serde_json::from_value::<Promotion>(json!({"tag": "1"})).is_err());
    }

    #[test]
    fn promotion_targets_default_to_the_source_when_absent_or_empty() {
        let p: Promotion = serde_json::from_value(json!({
            "targetRepo": "dst", "dockerRepository": "/app/", "tag": "1",
            "targetDockerRepository": "", "targetTag": "1-promoted"
        }))
        .unwrap();
        assert_eq!(p.names(), ("app".into(), "app".into(), "1-promoted".into()));
        let p: Promotion = serde_json::from_value(json!({
            "targetRepo": "dst", "dockerRepository": "app", "tag": "1",
            "targetDockerRepository": "b/c/", "targetTag": ""
        }))
        .unwrap();
        assert_eq!(p.names(), ("app".into(), "b/c".into(), "1".into()));
    }

    #[test]
    fn blob_digests_skip_foreign_layers_and_duplicates() {
        let m = json!({
            "config": {"mediaType": "c", "digest": "sha256:c"},
            "layers": [
                {"mediaType": "l", "digest": "sha256:a"},
                {"mediaType": "application/vnd.docker.image.rootfs.foreign.diff.tar.gzip",
                 "digest": "sha256:f"},
                {"mediaType": "l", "digest": "sha256:u", "urls": ["https://x"]},
                {"mediaType": "l", "digest": "sha256:a"}
            ]
        });
        assert_eq!(blob_digests(&m), vec!["sha256:c", "sha256:a"]);
        assert!(blob_digests(&json!({"manifests": [{"digest": "sha256:x"}]})).is_empty());
    }

    #[test]
    fn upload_locations_become_paths() {
        assert_eq!(
            location_path("/v2/r/i/blobs/uploads/u?x=1").as_deref(),
            Some("/v2/r/i/blobs/uploads/u?x=1")
        );
        assert_eq!(
            location_path("http://h:8080/v2/r/i/blobs/uploads/u").as_deref(),
            Some("/v2/r/i/blobs/uploads/u")
        );
        assert_eq!(
            with_query("/a", "digest", "sha256:x"),
            "/a?digest=sha256%3Ax"
        );
        assert_eq!(with_query("/a?u=1", "k", "v/w"), "/a?u=1&k=v%2Fw");
    }
}
