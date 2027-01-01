//! Pub (plan L6): the Dart/Flutter API `$AF/api/pub/<key>/...`.
//!
//! A package archive stored in a local repository at Artifactory's layout
//! `<n>/<n>-<v>.tar.gz` (a path deploy or a `dart pub publish`) is indexed
//! from its own `pubspec.yaml` ([`PubHooks`]): the row gets the package
//! name, version and the native pub metadata, so the native package and
//! version documents and the archive route serve it unchanged. Then the
//! package's `.pub/<n>.json` is written into the repository.
//!
//! This module answers the publish flow. `api/packages/versions/new` gives
//! the `deploy` URL, and `POST deploy` turns the multipart `file` into a
//! content deploy at that layout, with the caller's credentials (a bearer
//! token registered with `dart pub token add` works like Basic). Remotes
//! and virtuals are native, with URLs rewritten by F0.5.

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::handlers::pub_registry::extract_pubspec_from_reader;
use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;
use crate::compat::formats::urls::Bases;

use super::{deploy_bytes, readable, upload_bytes, upstream};

/// The largest archive `POST deploy` accepts.
const MAX_ARCHIVE: usize = 256 << 20;

/// The pub API content type.
const PUB_JSON: &str = "application/vnd.pub.v2+json";

/// A pub API operation this module answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// `GET api/packages/versions/new`: where to upload.
    NewUpload,
    /// `POST deploy`: the upload itself.
    Deploy,
    /// `GET api/packages/versions/newUploadFinish` (or `finalizeDeployment`,
    /// the last step of the upload handshake): the publish result.
    Finish,
    /// `GET api/packages/<name>/advisories`: the security advisories.
    Advisories,
}

/// The operation of `<method> <rest>`, `None` for what the native handler
/// serves unchanged.
pub fn parse(method: &Method, rest: &str) -> Option<Op> {
    match (method, rest.trim_end_matches('/')) {
        (&Method::GET | &Method::HEAD, "api/packages/versions/new") => Some(Op::NewUpload),
        (&Method::GET | &Method::HEAD, "api/packages/versions/newUploadFinish") => Some(Op::Finish),
        (&Method::GET | &Method::HEAD, "finalizeDeployment") => Some(Op::Finish),
        (&Method::POST | &Method::PUT, "deploy") => Some(Op::Deploy),
        (&Method::GET | &Method::HEAD, r) => r
            .strip_prefix("api/packages/")
            .and_then(|r| r.strip_suffix("/advisories"))
            .filter(|n| valid_name(n))
            .map(|_| Op::Advisories),
        _ => None,
    }
}

/// The upstream path of an advisories request (`api/packages/<n>/advisories`).
fn advisories_path(rest: &str) -> String {
    rest.trim_matches('/').to_string()
}

/// A pub package name: lowercase letters, digits and `_`, not starting with
/// a digit.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `<n>/<n>-<v>.tar.gz` → `(n, v)`; `None` for any other path.
pub fn layout(path: &str) -> Option<(&str, &str)> {
    let (name, file) = path.trim_start_matches('/').split_once('/')?;
    let version = file
        .strip_suffix(".tar.gz")?
        .strip_prefix(name)?
        .strip_prefix('-')?;
    (valid_name(name) && !version.is_empty() && !version.contains('/')).then_some((name, version))
}

/// Where Artifactory stores version `v` of package `n`.
pub fn archive_path(name: &str, version: &str) -> String {
    format!("{name}/{name}-{version}.tar.gz")
}

/// The generated package file of `name`.
pub fn index_path(name: &str) -> String {
    format!(".pub/{name}.json")
}

/// One indexed version.
#[derive(Debug, Clone, PartialEq)]
pub struct Version {
    pub version: String,
    pub path: String,
    pub sha256: String,
    pub pubspec: Value,
}

/// `.pub/<n>.json`: the package's versions in deploy order, the last one
/// latest. Archive URLs are relative to the pub API base of the repository.
pub fn package_doc(name: &str, versions: &[Version]) -> Value {
    let entry = |v: &Version| {
        json!({
            "version": v.version,
            "archive_url": format!("packages/{name}/versions/{}.tar.gz", v.version),
            "archive_sha256": v.sha256,
            "path": v.path,
            "pubspec": v.pubspec,
        })
    };
    json!({
        "name": name,
        "latest": versions.last().map(entry).unwrap_or(Value::Null),
        "versions": versions.iter().map(entry).collect::<Vec<_>>(),
    })
}

/// The answer to `api/packages/versions/new`.
pub fn upload_doc(af: &str, key: &str) -> Value {
    json!({ "url": format!("{af}/api/pub/{key}/deploy"), "fields": {} })
}

fn pub_response(status: StatusCode, head: bool, value: &Value) -> Response {
    let body = if head {
        String::new()
    } else {
        value.to_string()
    };
    (status, [(header::CONTENT_TYPE, PUB_JSON)], body).into_response()
}

/// A pub-shaped error, which `dart pub` prints.
fn pub_error(status: StatusCode, message: &str) -> Response {
    pub_response(
        status,
        false,
        &json!({ "error": { "code": status.as_u16().to_string(), "message": message } }),
    )
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

// ------------------------------------------------------------------ serve ----

/// Answer a pub request this module owns; `Err` hands it to the native
/// handler.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(op) = parse(request.method(), rest) else {
        return Err(Box::new(request));
    };
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "pub")
    else {
        return Err(Box::new(request));
    };
    let headers = request.headers().clone();
    if op == Op::Advisories && matches!(repo.rclass.as_str(), "local" | "federated" | "remote") {
        if let Err(resp) = readable(&headers, key).await {
            return Ok(resp);
        }
        return Ok(advisories(state, &repo, rest, request.method() == Method::HEAD).await);
    }
    if !hosted(&repo.rclass) {
        return Err(Box::new(request));
    }
    if let Err(resp) = readable(&headers, key).await {
        return Ok(resp);
    }
    let head = request.method() == Method::HEAD;
    let af = Bases::of_request(&headers, request.uri()).af;
    Ok(match op {
        Op::NewUpload => pub_response(StatusCode::OK, head, &upload_doc(&af, key)),
        Op::Finish => pub_response(
            StatusCode::OK,
            head,
            &json!({ "success": { "message": format!(
                "Successfully uploaded package to repository '{key}'."
            ) } }),
        ),
        Op::Deploy => publish(state, &repo, &af, &headers, request).await,
        Op::Advisories => {
            ArtifactoryError::new(StatusCode::NOT_IMPLEMENTED, "Not supported").into_response()
        }
    })
}

/// `api/packages/<n>/advisories`: a remote passes the upstream document on
/// (an upstream error included); a hosted repository has none (`501`).
async fn advisories(state: &SharedState, repo: &FmtRepo, rest: &str, head: bool) -> Response {
    if hosted(&repo.rclass) {
        return ArtifactoryError::new(StatusCode::NOT_IMPLEMENTED, "Not supported").into_response();
    }
    let remote = match upstream::remote(state, &repo.key).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let Some(base) = remote.upstream_url.clone().filter(|u| !u.is_empty()) else {
        return ArtifactoryError::bad_request("The remote has no upstream URL").into_response();
    };
    let url = upstream::join(&base, &advisories_path(rest));
    match upstream::fetch_url(state, &remote, &url).await {
        Ok((body, _)) => match serde_json::from_slice::<Value>(&body) {
            Ok(doc) => pub_response(StatusCode::OK, head, &doc),
            Err(_) => ArtifactoryError::new(
                StatusCode::BAD_GATEWAY,
                "The upstream advisories are not JSON",
            )
            .into_response(),
        },
        Err(resp) => resp,
    }
}

/// `dart pub publish`'s upload: deploy the archive at `<n>/<n>-<v>.tar.gz`
/// with the caller's credentials, then send the client to the finish URL.
async fn publish(
    state: &SharedState,
    repo: &FmtRepo,
    af: &str,
    headers: &HeaderMap,
    request: Request,
) -> Response {
    let bytes = match upload_bytes(request, Some("file"), MAX_ARCHIVE).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some((name, version, _)) = parsed(&bytes).await else {
        return pub_error(
            StatusCode::BAD_REQUEST,
            "The archive has no valid pubspec.yaml (name and version)",
        );
    };
    if !valid_name(&name) {
        return pub_error(StatusCode::BAD_REQUEST, "Invalid package name");
    }
    let path = archive_path(&name, &version);
    if layout(&path).is_none() {
        return pub_error(StatusCode::BAD_REQUEST, "Invalid package version");
    }
    match store::read(state, &repo.key, &path).await {
        Ok(Some(_)) => {
            return pub_error(
                StatusCode::CONFLICT,
                &format!("Version {version} of package {name} already exists."),
            )
        }
        Ok(None) => {}
        Err(e) => return pub_error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
    if let Err(resp) = deploy_bytes(headers, &repo.key, &path, bytes).await {
        return resp;
    }
    let finish = format!(
        "{af}/api/pub/{}/api/packages/versions/newUploadFinish",
        repo.key
    );
    (StatusCode::NO_CONTENT, [(header::LOCATION, finish)]).into_response()
}

/// The pubspec `(name, version)` of an archive, with its full pubspec.
async fn parsed(bytes: &Bytes) -> Option<(String, String, Value)> {
    let bytes = bytes.clone();
    let spec = tokio::task::spawn_blocking(move || extract_pubspec_from_reader(&bytes[..]))
        .await
        .ok()?
        .ok()?;
    let (name, version) = (
        spec.name.trim().to_string(),
        spec.version.trim().to_string(),
    );
    if name.is_empty() || version.is_empty() {
        return None;
    }
    let value = serde_json::to_value(&spec).ok()?;
    Some((name, version, value))
}

// ------------------------------------------------------------------ hooks ----

/// Index the archive stored at `path` from its own pubspec, then rewrite
/// the package's `.pub/<n>.json`. `Ok(false)` for anything that is not a
/// pub package at Artifactory's layout.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    let Some((folder, _)) = layout(path) else {
        return Ok(false);
    };
    if !hosted(&repo.rclass) {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Some((name, version, pubspec)) = parsed(&bytes).await else {
        return Ok(false);
    };
    if name != folder {
        return Ok(false);
    }
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo.id)
    .bind(path)
    .bind(&name)
    .bind(&version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id,)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let metadata = json!({ "pubspec": pubspec, "filename": store::file_name(path) });
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'pub', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    write_index(state, repo, &name).await?;
    Ok(true)
}

/// Rewrite `.pub/<name>.json` from the indexed versions; remove it when
/// none is left.
async fn write_index(state: &SharedState, repo: &FmtRepo, name: &str) -> Result<(), String> {
    let versions = versions(state, repo.id, name).await?;
    let path = index_path(name);
    if versions.is_empty() {
        return store::remove(state, &repo.key, &path).await;
    }
    let doc = package_doc(name, &versions);
    store::write(
        state,
        &repo.key,
        &path,
        Bytes::from(doc.to_string()),
        "application/json",
    )
    .await
}

/// The indexed versions of `name` in repository `repo_id`, in deploy order.
async fn versions(state: &SharedState, repo_id: Uuid, name: &str) -> Result<Vec<Version>, String> {
    let rows: Vec<(String, Option<String>, Option<String>, Value)> = arsenal_store::query_as(
        "SELECT a.path, a.version, btrim(a.checksum_sha256::text), m.metadata \
         FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND a.name = $2 \
           AND m.format = 'pub' \
         ORDER BY a.created_at, a.path",
    )
    .bind(repo_id)
    .bind(name)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter_map(|(path, version, sha256, metadata)| {
            Some(Version {
                version: version.filter(|v| !v.is_empty())?,
                path,
                sha256: sha256.unwrap_or_default(),
                pubspec: metadata.get("pubspec").cloned().unwrap_or(Value::Null),
            })
        })
        .collect())
}

/// Hooks of `pub` repositories.
pub struct PubHooks;

#[async_trait]
impl FormatHooks for PubHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Pub package not indexed");
        }
    }

    async fn after_delete(&self, state: &SharedState, repo: &FmtRepo, path: &str) {
        let path = path.trim_matches('/');
        let name = match layout(path) {
            Some((name, _)) => name,
            None if valid_name(path) => path,
            None => return,
        };
        if let Err(e) = write_index(state, repo, name).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Pub index not rewritten");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        layout(path).map(|_| String::new())
    }

    /// Index every archive at the layout that has no pub metadata yet.
    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT a.path FROM artifacts a \
             LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND a.path LIKE '%.tar.gz' AND a.is_deleted = false \
               AND (m.artifact_id IS NULL OR m.format <> 'pub')",
        )
        .bind(repo.id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        for path in paths.iter().filter(|p| layout(p).is_some()) {
            index_stored(state, repo, path).await?;
        }
        Ok(())
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations() {
        let get = Method::GET;
        assert_eq!(
            parse(&get, "api/packages/versions/new"),
            Some(Op::NewUpload)
        );
        assert_eq!(
            parse(&Method::HEAD, "api/packages/versions/new/"),
            Some(Op::NewUpload)
        );
        assert_eq!(
            parse(&get, "api/packages/versions/newUploadFinish"),
            Some(Op::Finish)
        );
        assert_eq!(parse(&Method::POST, "deploy"), Some(Op::Deploy));
        assert_eq!(parse(&Method::PUT, "deploy"), Some(Op::Deploy));
        assert_eq!(parse(&get, "deploy"), None);
        assert_eq!(parse(&get, "api/packages/x"), None);
        assert_eq!(parse(&Method::POST, "api/packages/versions/new"), None);
        assert_eq!(parse(&get, "finalizeDeployment"), Some(Op::Finish));
        assert_eq!(
            parse(&get, "api/packages/http/advisories"),
            Some(Op::Advisories)
        );
        assert_eq!(parse(&get, "api/packages/a/b/advisories"), None);
        assert_eq!(parse(&Method::POST, "api/packages/http/advisories"), None);
        assert_eq!(
            advisories_path("api/packages/http/advisories/"),
            "api/packages/http/advisories"
        );
    }

    #[test]
    fn names() {
        assert!(valid_name("ep_pub1"));
        assert!(!valid_name("1ep"));
        assert!(!valid_name("Ep"));
        assert!(!valid_name(".pub"));
        assert!(!valid_name(""));
    }

    #[test]
    fn only_the_artifactory_layout_is_indexed() {
        assert_eq!(layout("ep/ep-1.0.0.tar.gz"), Some(("ep", "1.0.0")));
        assert_eq!(
            layout("/ep/ep-1.0.0-beta.1.tar.gz"),
            Some(("ep", "1.0.0-beta.1"))
        );
        assert_eq!(layout("ep/1.0.0/ep-1.0.0.tar.gz"), None);
        assert_eq!(layout("ep/other-1.0.0.tar.gz"), None);
        assert_eq!(layout("ep/ep-.tar.gz"), None);
        assert_eq!(layout("ep/ep-1.0.0.zip"), None);
        assert_eq!(layout(".pub/ep-1.tar.gz"), None);
        assert_eq!(layout("ep-1.0.0.tar.gz"), None);
        assert_eq!(archive_path("ep", "1.2.3"), "ep/ep-1.2.3.tar.gz");
        assert_eq!(index_path("ep"), ".pub/ep.json");
        assert_eq!(PubHooks.index_scope("ep/ep-1.tar.gz"), Some(String::new()));
        assert_eq!(PubHooks.index_scope("ep/x.tar.gz"), None);
    }

    #[test]
    fn package_docs_list_versions_latest_last() {
        let v = |version: &str| Version {
            version: version.into(),
            path: archive_path("ep", version),
            sha256: "ab".into(),
            pubspec: json!({"name": "ep", "version": version}),
        };
        let doc = package_doc("ep", &[v("1.0.0"), v("1.1.0")]);
        assert_eq!(doc["name"], "ep");
        assert_eq!(doc["latest"]["version"], "1.1.0");
        assert_eq!(doc["versions"].as_array().unwrap().len(), 2);
        assert_eq!(
            doc["versions"][0]["archive_url"],
            "packages/ep/versions/1.0.0.tar.gz"
        );
        assert_eq!(doc["versions"][0]["path"], "ep/ep-1.0.0.tar.gz");
        assert_eq!(doc["latest"]["pubspec"]["name"], "ep");
        assert_eq!(package_doc("ep", &[])["latest"], Value::Null);
    }

    #[test]
    fn upload_url_is_the_deploy_endpoint() {
        let doc = upload_doc("http://h/artifactory", "p");
        assert_eq!(doc["url"], "http://h/artifactory/api/pub/p/deploy");
        assert!(doc["fields"].is_object());
    }

    #[tokio::test]
    async fn responses_are_pub_json() {
        let resp = pub_error(StatusCode::CONFLICT, "dup");
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], PUB_JSON);
        let body = super::super::body_text(resp).await;
        assert!(body.contains("\"message\":\"dup\""));
        let resp = pub_response(StatusCode::OK, true, &json!({"a": 1}));
        assert!(super::super::body_text(resp).await.is_empty());
    }

    #[tokio::test]
    async fn archives_without_a_pubspec_are_refused() {
        assert!(parsed(&Bytes::from_static(b"not gzip")).await.is_none());
    }
}
