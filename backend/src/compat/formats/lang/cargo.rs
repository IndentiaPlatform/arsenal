//! Cargo (plan L2): the sparse-index registry `$AF/api/cargo/<key>/...`
//! over crates stored at `crates/<name>/<name>-<version>.crate`.
//!
//! The native handler serves `config.json`, the sparse index, downloads and
//! search: they read the `artifacts` rows by crate name and version, with
//! the index line from `artifact_metadata`. What Artifactory adds:
//!
//! - a crate lives at `crates/<n>/<n>-<v>.crate`. `cargo publish` is a
//!   content deploy to that path, and a `.crate` deployed there by path is
//!   indexed from its own manifest (the same file elsewhere is not);
//! - `cargo yank` / `cargo yank --undo` set `cargo.yanked` on the file and
//!   flip `yanked` in its index line;
//! - `cargoInternalIndex:false` refuses the index (`404`, "Git index is
//!   deprecated");
//! - `POST api/cargo/<key>/reindex` (re)indexes stored crates that have no
//!   index line yet ([`CargoHooks::build_index`]).

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::handlers::cargo as native_cargo;
use crate::api::SharedState;
use crate::compat::content;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;
use crate::compat::formats::{authz, selfupstream};
use crate::compat::spool;
use crate::formats::cargo::{CargoHandler, CargoToml};

use super::sub_request;

/// The largest `cargo publish` payload accepted (crates.io allows 10 MiB;
/// private registries carry larger ones).
const MAX_PUBLISH: usize = 1 << 30;

/// The storage path of a crate.
pub fn crate_path(name: &str, version: &str) -> String {
    format!("crates/{name}/{name}-{version}.crate")
}

/// `(name, version)` of a `crates/<n>/<n>-<v>.crate` path (the version as
/// the path spells it), `None` for any other path.
pub fn parse_crate_path(path: &str) -> Option<(&str, &str)> {
    let mut parts = path.trim_start_matches('/').split('/');
    let (Some("crates"), Some(name), Some(file), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let version = file
        .strip_suffix(".crate")?
        .strip_prefix(name)?
        .strip_prefix('-')?;
    (valid_name(name) && !version.is_empty()).then_some((name, version))
}

/// A crate name as cargo allows it.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A version that may be spliced into a path.
fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// A client-API operation this module answers itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op<'a> {
    /// `PUT api/v1/crates/new`
    Publish,
    /// `DELETE api/v1/crates/<n>/<v>/yank` (`true`) or
    /// `PUT api/v1/crates/<n>/<v>/unyank` (`false`)
    Yank {
        name: &'a str,
        version: &'a str,
        yanked: bool,
    },
    /// Any read of the index (`config.json` or a crate's index file).
    Index,
    /// `POST init`: (re)initialise the index.
    Init,
}

/// The answer to `POST init`.
pub fn init_text(key: &str) -> String {
    format!("Init of cargo repo {key} was scheduled to run")
}

/// The operation `rest` (the path after the key) names.
pub fn parse<'a>(method: &Method, rest: &'a str) -> Option<Op<'a>> {
    let rest = rest.trim_start_matches('/');
    if *method == Method::POST && rest.trim_end_matches('/') == "init" {
        return Some(Op::Init);
    }
    if matches!(*method, Method::GET | Method::HEAD)
        && (rest == "index" || rest.starts_with("index/"))
    {
        return Some(Op::Index);
    }
    let api = rest.strip_prefix("api/v1/crates/")?;
    if *method == Method::PUT && api == "new" {
        return Some(Op::Publish);
    }
    let parts: Vec<&str> = api.split('/').collect();
    let [name, version, action] = parts.as_slice() else {
        return None;
    };
    let yanked = match (method, *action) {
        (&Method::DELETE, "yank") => true,
        (&Method::PUT, "unyank") => false,
        _ => return None,
    };
    Some(Op::Yank {
        name,
        version,
        yanked,
    })
}

/// `cargoInternalIndex:false`: the repository serves no index.
pub fn index_disabled(config: &Value) -> bool {
    config.get("cargoInternalIndex").and_then(Value::as_bool) == Some(false)
}

fn hosted(repo: &FmtRepo) -> bool {
    matches!(repo.rclass.as_str(), "local" | "federated")
}

/// Publish metadata (the shape `cargo publish` sends) from a crate's
/// manifest: the native index builder turns it into an index line.
pub fn manifest_metadata(manifest: &CargoToml) -> Option<Value> {
    let package = manifest.package.as_ref()?;
    let mut deps = Vec::new();
    for (kind, table) in [
        ("normal", &manifest.dependencies),
        ("dev", &manifest.dev_dependencies),
        ("build", &manifest.build_dependencies),
    ] {
        let mut entries: Vec<_> = table.iter().flatten().collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        deps.extend(
            entries
                .into_iter()
                .map(|(name, spec)| dependency(kind, name, spec)),
        );
    }
    Some(json!({
        "name": package.name.to_lowercase(),
        "vers": package.version,
        "deps": deps,
        "features": manifest.features.clone().unwrap_or_default(),
        "description": package.description,
        "license": package.license,
        "keywords": package.keywords.clone().unwrap_or_default(),
        "categories": package.categories.clone().unwrap_or_default(),
        "links": Value::Null,
        "rust_version": package.rust_version,
    }))
}

/// One dependency in publish form (`version_req`, a rename as
/// `explicit_name_in_toml`).
fn dependency(kind: &str, toml_name: &str, spec: &toml::Value) -> Value {
    let table = spec.as_table();
    let field = |k: &str| table.and_then(|t| t.get(k));
    let req = spec
        .as_str()
        .or_else(|| field("version").and_then(toml::Value::as_str))
        .unwrap_or("*");
    let features: Vec<&str> = field("features")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .collect();
    let default_features = field("default-features")
        .or_else(|| field("default_features"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(true);
    let optional = field("optional")
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    let package = field("package").and_then(toml::Value::as_str);
    let mut dep = json!({
        "name": package.unwrap_or(toml_name),
        "version_req": req,
        "features": features,
        "optional": optional,
        "default_features": default_features,
        "target": Value::Null,
        "kind": kind,
        "registry": field("registry-index").and_then(toml::Value::as_str),
    });
    if package.is_some() {
        dep["explicit_name_in_toml"] = json!(toml_name);
    }
    dep
}

/// Serve `/artifactory/api/cargo/<key>/<rest>`, or hand the request back
/// for the native handler.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(op) = parse(request.method(), rest) else {
        return Err(Box::new(request));
    };
    let Some(repo) = hooks::repo(state, key).await else {
        return Err(Box::new(request));
    };
    if repo.package_type != "cargo" {
        return Err(Box::new(request));
    }
    // A repository the caller cannot see answers exactly like a missing
    // one: the native route decides (review finding 3).
    if authz::hidden(request.headers(), key).await {
        return Err(Box::new(request));
    }
    match op {
        Op::Index if index_disabled(&repo.config) => Ok(ArtifactoryError::not_found(format!(
            "Git index is deprecated: the internal index of repository '{key}' is disabled"
        ))
        .into_response()),
        Op::Publish if hosted(&repo) => Ok(publish(state, &repo, request).await),
        Op::Init if hosted(&repo) => Ok(init(state, &repo, request).await),
        Op::Yank {
            name,
            version,
            yanked,
        } if hosted(&repo) => {
            let (name, version) = (name.to_string(), version.to_string());
            let headers = request.headers().clone();
            drop(request);
            Ok(yank(state, &repo, &headers, &name, &version, yanked).await)
        }
        _ => Err(Box::new(request)),
    }
}

/// `POST init`: an admin call that schedules the rebuild of the index
/// (the sparse index stays served meanwhile).
async fn init(state: &SharedState, repo: &FmtRepo, request: Request) -> Response {
    if let Err(refused) = crate::compat::formats::authz::admin(request.headers()).await {
        return refused;
    }
    crate::compat::formats::reindex::schedule(state, repo, None).await;
    crate::compat::security::text_ok(StatusCode::OK, init_text(&repo.key))
}

fn cargo_error(status: StatusCode, detail: impl Into<String>) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "errors": [{ "detail": detail.into() }] }).to_string(),
    )
        .into_response()
}

fn json_ok(body: Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

/// `cargo publish`: the crate becomes a content deploy at its storage path
/// (the repository's own permissions and deploy rules apply), then its
/// index line is the publish metadata.
async fn publish(state: &SharedState, repo: &FmtRepo, request: Request) -> Response {
    let headers = request.headers().clone();
    let body = match spool::hold(request.into_body(), MAX_PUBLISH).await {
        Ok(b) => b,
        Err(spool::SpoolError::Disk(e)) => {
            return cargo_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        }
        Err(_) => return cargo_error(StatusCode::PAYLOAD_TOO_LARGE, "Payload too large"),
    };
    let parsed = match native_cargo::parse_publish_payload(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let name = parsed.crate_name.to_lowercase();
    let version = parsed.crate_version.clone();
    if !valid_name(&name) || !valid_version(&version) {
        return cargo_error(StatusCode::BAD_REQUEST, "invalid crate name or version");
    }
    let path = crate_path(&name, &version);
    match exists(state, repo.id, &name, &version, &path).await {
        Ok(false) => {}
        Ok(true) => {
            return cargo_error(
                StatusCode::CONFLICT,
                format!("crate version `{name}@{version}` already exists"),
            )
        }
        Err(e) => return cargo_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
    let Some(mut put) = sub_request(
        &headers,
        &Method::PUT,
        &format!("/artifactory/{}/{path}", repo.key),
    ) else {
        return cargo_error(StatusCode::BAD_REQUEST, "invalid crate path");
    };
    put.headers_mut()
        .insert(header::CONTENT_LENGTH, parsed.crate_bytes.len().into());
    let (parts, _) = put.into_parts();
    let put = Request::from_parts(parts, spool::body(parsed.crate_bytes));
    let deployed = selfupstream::oneshot(put)
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response());
    if !deployed.status().is_success() {
        return content::translate(&Method::PUT, deployed).await;
    }
    if let Err(e) = record(state, repo, &path, &name, &version, &parsed.metadata).await {
        tracing::warn!(error = %e, key = %repo.key, path, "Cargo publish could not be indexed");
        return cargo_error(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    json_ok(json!({
        "warnings": { "invalid_categories": [], "invalid_badges": [], "other": [] }
    }))
}

async fn exists(
    state: &SharedState,
    repo_id: Uuid,
    name: &str,
    version: &str,
    path: &str,
) -> Result<bool, String> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM artifacts WHERE repository_id = $1 \
         AND ((name = $2 AND version = $3) OR path = $4) AND is_deleted = false)",
    )
    .bind(repo_id)
    .bind(name)
    .bind(version)
    .bind(path)
    .fetch_one(&state.db)
    .await
    .map_err(|e| e.to_string())
}

/// Make the file at `path` the crate `name@version` with `metadata` (publish
/// form) as its index line.
async fn record(
    state: &SharedState,
    repo: &FmtRepo,
    path: &str,
    name: &str,
    version: &str,
    metadata: &Value,
) -> Result<(), String> {
    let row: Option<(Uuid, String)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false \
         RETURNING id, checksum_sha256::text",
    )
    .bind(repo.id)
    .bind(path)
    .bind(name)
    .bind(version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((id, checksum)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let line = native_cargo::build_cargo_metadata(metadata, name, version, checksum.trim());
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, 'cargo', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(id)
    .bind(&line)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    invalidate(state, repo, name).await;
    Ok(())
}

/// Forget the cached index of `name` in the repository and every virtual
/// above it.
async fn invalidate(state: &SharedState, repo: &FmtRepo, name: &str) {
    let ancestors = crate::services::repository_service::RepositoryService::new(state.db.clone())
        .virtual_ancestor_keys(repo.id)
        .await;
    for key in std::iter::once(&repo.key).chain(&ancestors) {
        native_cargo::index_cache_invalidate(&state.index_cache, &format!("{key}:{name}")).await;
    }
}

/// Index the crate stored at `path` from its own manifest. `Ok(false)` when
/// the file is not a crate whose manifest names the folder's crate.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let Some((dir, _)) = parse_crate_path(path) else {
        return Ok(false);
    };
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Some(metadata) = metadata_of(&bytes) else {
        return Ok(false);
    };
    let name = metadata["name"].as_str().unwrap_or_default().to_string();
    let version = metadata["vers"].as_str().unwrap_or_default().to_string();
    if !name.eq_ignore_ascii_case(dir) || !valid_version(&version) {
        return Ok(false);
    }
    record(state, repo, path, &name, &version, &metadata).await?;
    Ok(true)
}

/// Publish metadata from a `.crate` (gzipped tar with the manifest).
pub fn metadata_of(bytes: &Bytes) -> Option<Value> {
    let manifest = CargoHandler::extract_cargo_toml(bytes).ok()?;
    manifest_metadata(&manifest)
}

/// `cargo yank` / `cargo yank --undo`: needs `delete` on the crate file;
/// `cargo.yanked` is then set on the file with the caller's credentials
/// (annotate permission), and the index line follows.
async fn yank(
    state: &SharedState,
    repo: &FmtRepo,
    headers: &HeaderMap,
    name: &str,
    version: &str,
    yanked: bool,
) -> Response {
    let name = name.to_lowercase();
    let row: Option<(Uuid, String)> = arsenal_store::query_as(
        "SELECT a.id, a.path FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.name = $2 AND a.version = $3 AND a.is_deleted = false \
         LIMIT 1",
    )
    .bind(repo.id)
    .bind(&name)
    .bind(version)
    .fetch_optional(&state.db)
    .await
    .unwrap_or(None);
    let Some((id, path)) = row else {
        return cargo_error(
            StatusCode::NOT_FOUND,
            format!("crate `{name}@{version}` not found"),
        );
    };
    // Yanking changes what the index serves: it needs `delete` on the
    // crate, as on Artifactory (review finding 7), on top of the property
    // write below.
    let hidden = || cargo_error(StatusCode::NOT_FOUND, "Not Found");
    if let Err(refused) = authz::permit(headers, &repo.key, "delete", &path, hidden).await {
        return refused;
    }
    let encoded: Vec<String> = path
        .split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect();
    let uri = format!(
        "/artifactory/api/storage/{}/{}?properties=cargo.yanked={yanked}",
        repo.key,
        encoded.join("/")
    );
    let Some(props) = sub_request(headers, &Method::PUT, &uri) else {
        return cargo_error(StatusCode::BAD_REQUEST, "invalid crate path");
    };
    let answered = selfupstream::oneshot(props)
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response());
    if !answered.status().is_success() {
        return content::translate(&Method::PUT, answered).await;
    }
    let updated = arsenal_store::query(
        "UPDATE artifact_metadata SET metadata = jsonb_set(metadata, '{yanked}', to_jsonb($2::bool)) \
         WHERE artifact_id = $1",
    )
    .bind(id)
    .bind(yanked)
    .execute(&state.db)
    .await;
    if let Err(e) = updated {
        return cargo_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    invalidate(state, repo, &name).await;
    json_ok(json!({ "ok": true }))
}

/// Hooks of `cargo` repositories.
pub struct CargoHooks;

#[async_trait]
impl FormatHooks for CargoHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Cargo crate not indexed");
        }
    }

    async fn after_delete(&self, state: &SharedState, repo: &FmtRepo, path: &str) {
        let mut parts = path.trim_start_matches('/').split('/');
        if let (Some("crates"), Some(name)) = (parts.next(), parts.next()) {
            invalidate(state, repo, &name.to_lowercase()).await;
        }
    }

    /// Index every stored crate whose index line is missing or stale.
    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT a.path FROM artifacts a \
             LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND a.path LIKE 'crates/%' AND a.is_deleted = false \
               AND (m.artifact_id IS NULL \
                    OR m.metadata->>'cksum' IS DISTINCT FROM btrim(a.checksum_sha256::text))",
        )
        .bind(repo.id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        for path in paths.iter().filter(|p| parse_crate_path(p).is_some()) {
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
    fn crate_paths_are_recognised() {
        assert_eq!(
            parse_crate_path("crates/serde/serde-1.0.0.crate"),
            Some(("serde", "1.0.0"))
        );
        assert_eq!(
            parse_crate_path("/crates/my-crate/my-crate-0.1.0-rc.1.crate"),
            Some(("my-crate", "0.1.0-rc.1"))
        );
        assert_eq!(parse_crate_path("misc/serde-1.0.0.crate"), None);
        assert_eq!(parse_crate_path("crates/serde/other-1.0.0.crate"), None);
        assert_eq!(parse_crate_path("crates/serde/x/serde-1.0.0.crate"), None);
        assert_eq!(parse_crate_path("crates/serde/serde-.crate"), None);
        assert_eq!(parse_crate_path("crates/serde/serde-1.0.0.tgz"), None);
        assert_eq!(parse_crate_path("crates/../..-1.crate"), None);
        assert_eq!(crate_path("a", "1.0.0"), "crates/a/a-1.0.0.crate");
    }

    #[test]
    fn names_and_versions_are_checked() {
        assert!(valid_name("serde_json"));
        assert!(!valid_name(""));
        assert!(!valid_name("a/b"));
        assert!(!valid_name(&"a".repeat(65)));
        assert!(valid_version("1.0.0+build.1"));
        assert!(!valid_version("1.0/0"));
        assert!(!valid_version(""));
    }

    #[test]
    fn operations_are_parsed() {
        assert_eq!(parse(&Method::GET, "index/config.json"), Some(Op::Index));
        assert_eq!(parse(&Method::HEAD, "index/se/rd/serde"), Some(Op::Index));
        assert_eq!(parse(&Method::PUT, "index/config.json"), None);
        assert_eq!(parse(&Method::PUT, "api/v1/crates/new"), Some(Op::Publish));
        assert_eq!(parse(&Method::POST, "init"), Some(Op::Init));
        assert_eq!(parse(&Method::GET, "init"), None);
        assert_eq!(init_text("c"), "Init of cargo repo c was scheduled to run");
        assert_eq!(parse(&Method::GET, "api/v1/crates/new"), None);
        assert_eq!(
            parse(&Method::DELETE, "api/v1/crates/foo/1.0.0/yank"),
            Some(Op::Yank {
                name: "foo",
                version: "1.0.0",
                yanked: true
            })
        );
        assert_eq!(
            parse(&Method::PUT, "api/v1/crates/foo/1.0.0/unyank"),
            Some(Op::Yank {
                name: "foo",
                version: "1.0.0",
                yanked: false
            })
        );
        assert_eq!(parse(&Method::PUT, "api/v1/crates/foo/1.0.0/yank"), None);
        assert_eq!(parse(&Method::GET, "v1/crates/foo/1.0.0/download"), None);
        assert_eq!(parse(&Method::GET, "api/v1/crates"), None);
    }

    #[test]
    fn the_internal_index_switch_is_read() {
        assert!(index_disabled(&json!({"cargoInternalIndex": false})));
        assert!(!index_disabled(&json!({"cargoInternalIndex": true})));
        assert!(!index_disabled(&json!({})));
    }

    const MANIFEST: &str = r#"
[package]
name = "Demo"
version = "0.3.0"
description = "d"
license = "MIT"
keywords = ["k"]
rust-version = "1.70"

[dependencies]
serde = "1"
json = { package = "serde_json", version = "1.0", features = ["std"], optional = true, default-features = false }

[dev-dependencies]
tokio = { version = "1" }

[build-dependencies]
cc = { git = "https://example.com/cc" }

[features]
default = ["json"]
"#;

    #[test]
    fn a_manifest_becomes_publish_metadata() {
        let toml = CargoHandler::parse_cargo_toml(MANIFEST).unwrap();
        let m = manifest_metadata(&toml).unwrap();
        assert_eq!(m["name"], "demo");
        assert_eq!(m["vers"], "0.3.0");
        assert_eq!(m["rust_version"], "1.70");
        assert_eq!(m["features"]["default"], json!(["json"]));
        let deps = m["deps"].as_array().unwrap();
        assert_eq!(deps.len(), 4);
        let renamed = deps.iter().find(|d| d["name"] == "serde_json").unwrap();
        assert_eq!(renamed["explicit_name_in_toml"], "json");
        assert_eq!(renamed["version_req"], "1.0");
        assert_eq!(renamed["optional"], true);
        assert_eq!(renamed["default_features"], false);
        assert_eq!(renamed["features"], json!(["std"]));
        let plain = deps.iter().find(|d| d["name"] == "serde").unwrap();
        assert_eq!(plain["version_req"], "1");
        assert!(plain.get("explicit_name_in_toml").is_none());
        let dev = deps.iter().find(|d| d["name"] == "tokio").unwrap();
        assert_eq!(dev["kind"], "dev");
        let build = deps.iter().find(|d| d["name"] == "cc").unwrap();
        assert_eq!(build["kind"], "build");
        assert_eq!(build["version_req"], "*");
    }

    #[test]
    fn a_manifest_without_package_has_no_metadata() {
        let toml = CargoHandler::parse_cargo_toml("[workspace]\nmembers = []\n").unwrap();
        assert!(manifest_metadata(&toml).is_none());
    }

    fn crate_file(manifest: &str) -> Bytes {
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(manifest.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, "demo-0.3.0/Cargo.toml", manifest.as_bytes())
            .unwrap();
        let raw = tar.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, &raw).unwrap();
        Bytes::from(gz.finish().unwrap())
    }

    #[test]
    fn metadata_comes_from_the_crate_file() {
        let m = metadata_of(&crate_file(MANIFEST)).unwrap();
        assert_eq!(m["name"], "demo");
        assert!(metadata_of(&Bytes::from_static(b"not a crate")).is_none());
    }

    #[test]
    fn errors_use_the_cargo_shape() {
        let r = cargo_error(StatusCode::CONFLICT, "x");
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert_eq!(json_ok(json!({"ok": true})).status(), StatusCode::OK);
    }

    #[test]
    fn hosted_classes() {
        let mut repo = FmtRepo {
            id: Uuid::nil(),
            key: "k".into(),
            rclass: "federated".into(),
            package_type: "cargo".into(),
            config: json!({}),
        };
        assert!(hosted(&repo));
        repo.rclass = "virtual".into();
        assert!(!hosted(&repo));
    }
}
