//! RubyGems (plan L4): the gems API `$AF/api/gems/<key>/...`.
//!
//! The native handler serves push, the Marshal specs indexes, quick
//! gemspecs, the dependency API, downloads and a remote's compact index.
//! What Artifactory adds on top:
//!
//! - any `.gem` stored in a local repository (pushed, deployed by path or
//!   the `rubygems-update` seed of a new repository) is indexed from its own
//!   gemspec ([`GemsHooks`]), so the native indexes list it;
//! - the compact index (`versions`, `info/<gem>`) of locals, and of
//!   virtuals over their members (a local member's generated document, a
//!   remote member's upstream one);
//! - `api/v1/gems/<gem>.json` with `platform`, also for a virtual's local
//!   members; `api/v1/search.json`;
//! - `api/v1/api_key.yaml` (the key `gem push` sends back as its
//!   `Authorization`);
//! - `DELETE api/v1/gems/yank` answers `200` and changes no index, as the
//!   original does (LANG-045 is [LATER]).
//!
//! Every document built here from the database first checks that the caller
//! may read the repository (and each local member of a virtual) through the
//! storage API, with the caller's own credentials.

use std::collections::BTreeMap;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;
use crate::compat::formats::urls::Bases;
use crate::formats::rubygems::{coordinates_from_gem_filename, GemSpec, RubygemsHandler};
use crate::models::repository::RepositoryType;

use super::{readable, sub_request};

/// A gems API operation this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op<'a> {
    /// Compact index `versions`.
    Versions,
    /// Compact index `info/<gem>`.
    Info(&'a str),
    /// `api/v1/gems/<gem>.json`.
    GemJson(&'a str),
    /// `api/v1/search.json?query=`.
    Search,
    /// `api/v1/api_key[.yaml|.json]`.
    ApiKey(KeyFormat),
    /// `DELETE api/v1/gems/yank`.
    Yank,
    /// The API root: the client's login check.
    Root,
    /// `HEAD` / `DELETE gems/<file>.gem`: the stored gem file.
    File(&'a str),
    /// Any other `api/v1/<call>`: not a gems API call.
    UnknownCall,
}

/// The representation of `api/v1/api_key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFormat {
    /// No extension: the bare key line.
    Plain,
    Yaml,
    Json,
}

/// The `api/v1/<call>` routes the gems API serves (here or natively).
const V1_CALLS: [&str; 6] = [
    "gems",
    "versions",
    "dependencies",
    "search",
    "api_key",
    "owners",
];

/// The operation of `<method> <rest>`, `None` for what the native handler
/// serves unchanged.
pub fn parse<'a>(method: &Method, rest: &'a str) -> Option<Op<'a>> {
    let gem_file = rest
        .strip_prefix("gems/")
        .filter(|f| f.ends_with(".gem") && valid_name(f));
    if *method == Method::DELETE {
        if rest.trim_end_matches('/') == "api/v1/gems/yank" {
            return Some(Op::Yank);
        }
        return gem_file.map(Op::File);
    }
    if *method == Method::HEAD {
        if let Some(file) = gem_file {
            return Some(Op::File(file));
        }
    }
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    match rest {
        "" => Some(Op::Root),
        "versions" => Some(Op::Versions),
        "api/v1/api_key" => Some(Op::ApiKey(KeyFormat::Plain)),
        "api/v1/api_key.yaml" => Some(Op::ApiKey(KeyFormat::Yaml)),
        "api/v1/api_key.json" => Some(Op::ApiKey(KeyFormat::Json)),
        "api/v1/search.json" | "api/v1/search" => Some(Op::Search),
        _ => {
            if let Some(name) = rest.strip_prefix("info/") {
                return valid_name(name).then_some(Op::Info(name));
            }
            let call = rest.strip_prefix("api/v1/")?;
            if let Some(gem) = call.strip_prefix("gems/") {
                let name = gem.strip_suffix(".json").unwrap_or(gem);
                return valid_name(name).then_some(Op::GemJson(name));
            }
            let first = call.split('/').next().unwrap_or_default();
            let first = first.split('.').next().unwrap_or_default();
            (!V1_CALLS.contains(&first)).then_some(Op::UnknownCall)
        }
    }
}

/// A gem name as RubyGems allows it.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// One indexed gem version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GemRow {
    pub name: String,
    pub version: String,
    /// `ruby` for a pure-Ruby gem.
    pub platform: String,
    pub sha256: String,
    /// Runtime dependencies: `(name, "op ver, op ver")`.
    pub deps: Vec<(String, String)>,
    pub required_ruby: Option<String>,
    pub summary: String,
    /// The stored file name (`<name>-<version>[-<platform>].gem`).
    pub file: String,
}

/// A gem row from an artifact: its gemspec metadata when indexed, else the
/// coordinates of its file name. `None` for anything but a `.gem`.
pub fn gem_row(path: &str, sha256: &str, metadata: Option<&Value>) -> Option<GemRow> {
    let file = store::file_name(path);
    if !file.ends_with(".gem") {
        return None;
    }
    let spec = metadata
        .and_then(|m| m.get("gemspec"))
        .and_then(|g| serde_json::from_value::<GemSpec>(g.clone()).ok())
        .filter(|s| !s.name.is_empty() && !s.version.is_empty());
    let (name, version, platform, deps, required_ruby, summary) = match spec {
        Some(s) => {
            let deps = s
                .dependencies
                .unwrap_or_default()
                .into_iter()
                .filter(|d| d.dep_type.is_empty() || d.dep_type == "runtime")
                .map(|d| (d.name, d.requirements))
                .collect();
            (
                s.name,
                s.version,
                s.platform.unwrap_or_default(),
                deps,
                s.required_ruby_version,
                s.summary.unwrap_or_default(),
            )
        }
        None => {
            let (n, v) = coordinates_from_gem_filename(file)?;
            (n, v, String::new(), vec![], None, String::new())
        }
    };
    let platform = if platform.is_empty() {
        "ruby".to_string()
    } else {
        platform
    };
    Some(GemRow {
        name,
        version,
        platform,
        sha256: sha256.trim().to_string(),
        deps,
        required_ruby,
        summary,
        file: file.to_string(),
    })
}

impl GemRow {
    /// The compact-index version: `<version>[-<platform>]`.
    pub fn full_version(&self) -> String {
        if self.platform == "ruby" {
            self.version.clone()
        } else {
            format!("{}-{}", self.version, self.platform)
        }
    }

    /// The compact-index `info` line of this version.
    pub fn info_line(&self) -> String {
        let deps: Vec<String> = self
            .deps
            .iter()
            .map(|(n, r)| format!("{n}:{}", requirement(r)))
            .collect();
        let mut line = format!(
            "{} {}|checksum:{}",
            self.full_version(),
            deps.join(","),
            self.sha256
        );
        if let Some(ruby) = self.required_ruby.as_deref().map(requirement) {
            if !ruby.is_empty() && ruby != ">= 0" {
                line.push_str(&format!(",ruby:{ruby}"));
            }
        }
        line
    }
}

/// `">= 1.0, < 2"` → `">= 1.0&< 2"` (the compact-index separator).
fn requirement(r: &str) -> String {
    r.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("&")
}

/// The compact-index `info/<gem>` document of `rows` (one gem, in push
/// order).
pub fn info_doc(rows: &[GemRow]) -> String {
    let mut doc = String::from("---\n");
    for row in rows {
        doc.push_str(&row.info_line());
        doc.push('\n');
    }
    doc
}

/// The compact-index `versions` document: one line per gem with its
/// versions and the MD5 of its `info` document.
pub fn versions_doc(created_at: &str, rows: &[GemRow]) -> String {
    let mut by_name: BTreeMap<&str, Vec<&GemRow>> = BTreeMap::new();
    for row in rows {
        by_name.entry(row.name.as_str()).or_default().push(row);
    }
    let mut doc = format!("created_at: {created_at}\n---\n");
    for (name, gems) in by_name {
        let owned: Vec<GemRow> = gems.iter().map(|g| (*g).clone()).collect();
        let versions: Vec<String> = owned.iter().map(GemRow::full_version).collect();
        doc.push_str(&format!(
            "{name} {} {}\n",
            versions.join(","),
            md5_hex(info_doc(&owned).as_bytes())
        ));
    }
    doc
}

fn md5_hex(data: &[u8]) -> String {
    use md5::{Digest, Md5};
    hex::encode(Md5::digest(data))
}

/// The `api/v1/gems/<gem>.json` / `search.json` entry of a version.
pub fn gem_json(af: &str, key: &str, row: &GemRow) -> Value {
    json!({
        "name": row.name,
        "version": row.version,
        "platform": row.platform,
        "info": row.summary,
        "sha": row.sha256,
        "gem_uri": format!("{af}/api/gems/{key}/gems/{}", row.file),
        "project_uri": format!("{af}/api/gems/{key}/gems/{}", row.name),
        "dependencies": {
            "runtime": row.deps.iter()
                .map(|(n, r)| json!({ "name": n, "requirements": r }))
                .collect::<Vec<_>>(),
            "development": [],
        },
    })
}

/// The `api/v1/api_key.yaml` document: the key is the caller's own
/// `Authorization`, which `gem push` sends back verbatim.
pub fn api_key_yaml(authorization: &str) -> String {
    format!("---\n:rubygems_api_key: {authorization}\n")
}

/// The `query` parameter of a search.
fn search_query(query: Option<&str>) -> String {
    query
        .unwrap_or("")
        .split('&')
        .find_map(|p| p.strip_prefix("query="))
        .map(|q| {
            urlencoding::decode(&q.replace('+', " "))
                .map(|d| d.into_owned())
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

/// The latest version of each gem, in name order.
fn latest_per_name(rows: Vec<GemRow>) -> Vec<GemRow> {
    let mut latest: BTreeMap<String, GemRow> = BTreeMap::new();
    for row in rows {
        latest.insert(row.name.clone(), row); // rows are in push order
    }
    latest.into_values().collect()
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

// ------------------------------------------------------------------ serve ----

/// Answer a gems request this module owns; `Err` hands it to the native
/// handler.
pub async fn serve(
    state: &SharedState,
    native: &Router,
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
    if repo.package_type != "gems" {
        return Err(Box::new(request));
    }
    match op {
        Op::Root => return Ok(super::login_check(request.headers(), key).await),
        Op::UnknownCall => {
            return Ok(ArtifactoryError::not_found("Not Found").into_response());
        }
        Op::File(file) => {
            let target = super::content_uri(key, &format!("gems/{file}"));
            return Ok(super::stored(request, &target).await);
        }
        _ => {}
    }
    let virtual_repo = repo.rclass == "virtual";
    if !hosted(&repo.rclass) && !virtual_repo {
        return Err(Box::new(request)); // remote: native proxy
    }
    let headers = request.headers().clone();
    let head = request.method() == Method::HEAD;
    let bases = Bases::of_request(&headers, request.uri());
    let query = request.uri().query().map(str::to_string);
    match op {
        Op::ApiKey(format) => Ok(api_key(&headers, format)),
        Op::Yank => Ok(yank(&headers, &repo)),
        Op::Versions => {
            let rows = match readable_rows(state, &headers, &repo, None).await {
                Ok(r) => r,
                Err(resp) => return Ok(resp),
            };
            let at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
            Ok(text(head, versions_doc(&at, &rows)))
        }
        Op::Info(name) => Ok(info(state, native, &headers, &repo, name, head).await),
        Op::Search => {
            let q = search_query(query.as_deref()).to_lowercase();
            let rows = match readable_rows(state, &headers, &repo, None).await {
                Ok(r) => r,
                Err(resp) => return Ok(resp),
            };
            let hits: Vec<Value> = latest_per_name(rows)
                .iter()
                .filter(|r| r.name.to_lowercase().contains(&q))
                .map(|r| gem_json(&bases.af, key, r))
                .collect();
            Ok(json_response(head, &Value::Array(hits)))
        }
        Op::GemJson(name) => {
            let rows = match readable_rows(state, &headers, &repo, Some(name)).await {
                Ok(r) => r,
                Err(resp) => return Ok(resp),
            };
            match rows.last() {
                Some(row) => Ok(json_response(head, &gem_json(&bases.af, key, row))),
                // A virtual's remote members answer through the native proxy.
                None if virtual_repo => Err(Box::new(request)),
                None => Ok(
                    ArtifactoryError::not_found("This rubygem could not be found.").into_response(),
                ),
            }
        }
        // Answered above.
        Op::Root | Op::UnknownCall | Op::File(_) => Err(Box::new(request)),
    }
}

fn api_key(headers: &HeaderMap, format: KeyFormat) -> Response {
    let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return ArtifactoryError::unauthorized("Authentication is required").into_response();
    };
    let (content_type, body) = match format {
        KeyFormat::Plain => ("text/plain; charset=utf-8", auth.to_string()),
        KeyFormat::Yaml => ("text/x-yaml; charset=utf-8", api_key_yaml(auth)),
        KeyFormat::Json => (
            "application/json",
            json!({ "rubygems_api_key": auth }).to_string(),
        ),
    };
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

fn yank(headers: &HeaderMap, repo: &FmtRepo) -> Response {
    if !hosted(&repo.rclass) {
        return ArtifactoryError::bad_request("Yank is supported on local repositories only")
            .into_response();
    }
    if headers.get(header::AUTHORIZATION).is_none() {
        return ArtifactoryError::unauthorized("Authentication is required").into_response();
    }
    (StatusCode::OK, "Successfully yanked").into_response()
}

fn text(head: bool, body: String) -> Response {
    let len = body.len();
    let body = if head {
        Body::empty()
    } else {
        Body::from(body)
    };
    (
        [
            (
                header::CONTENT_TYPE,
                "text/plain; charset=utf-8".to_string(),
            ),
            (header::CONTENT_LENGTH, len.to_string()),
        ],
        body,
    )
        .into_response()
}

fn json_response(head: bool, value: &Value) -> Response {
    let mut resp = text(head, value.to_string());
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    resp
}

/// `info/<gem>`: a local's generated document; a virtual's first member
/// that has the gem (a local member generated, a remote member upstream).
async fn info(
    state: &SharedState,
    native: &Router,
    headers: &HeaderMap,
    repo: &FmtRepo,
    name: &str,
    head: bool,
) -> Response {
    if hosted(&repo.rclass) {
        if let Err(resp) = readable(headers, &repo.key).await {
            return resp;
        }
        return match local_rows(state, repo.id, Some(name)).await {
            Ok(rows) if !rows.is_empty() => text(head, info_doc(&rows)),
            Ok(_) => {
                ArtifactoryError::not_found("This rubygem could not be found.").into_response()
            }
            Err(e) => ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        };
    }
    if let Err(resp) = readable(headers, &repo.key).await {
        return resp;
    }
    let members = match proxy_helpers::fetch_virtual_members(&state.db, repo.id).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    for member in members {
        if member.repo_type == RepositoryType::Remote {
            let uri = format!("/gems/{}/info/{name}", member.key);
            let Some(request) = sub_request(headers, &Method::GET, &uri) else {
                continue;
            };
            let resp = match native.clone().oneshot(request).await {
                Ok(r) => r,
                Err(never) => match never {},
            };
            if resp.status() == StatusCode::OK {
                return resp;
            }
            continue;
        }
        if readable(headers, &member.key).await.is_err() {
            continue;
        }
        if let Ok(rows) = local_rows(state, member.id, Some(name)).await {
            if !rows.is_empty() {
                return text(head, info_doc(&rows));
            }
        }
    }
    ArtifactoryError::not_found("This rubygem could not be found.").into_response()
}

/// The gem rows of a local, or of a virtual's readable local members.
async fn readable_rows(
    state: &SharedState,
    headers: &HeaderMap,
    repo: &FmtRepo,
    name: Option<&str>,
) -> Result<Vec<GemRow>, Response> {
    readable(headers, &repo.key).await?;
    let db_err =
        |e: String| ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    if hosted(&repo.rclass) {
        return local_rows(state, repo.id, name).await.map_err(db_err);
    }
    let members = proxy_helpers::fetch_virtual_members(&state.db, repo.id).await?;
    let mut rows = Vec::new();
    for member in members {
        if member.repo_type == RepositoryType::Remote
            || readable(headers, &member.key).await.is_err()
        {
            continue;
        }
        rows.extend(local_rows(state, member.id, name).await.map_err(db_err)?);
    }
    Ok(rows)
}

/// The gem rows of one repository (all gems, or one by name), in push order.
async fn local_rows(
    state: &SharedState,
    repo_id: Uuid,
    name: Option<&str>,
) -> Result<Vec<GemRow>, String> {
    type Row = (String, String, Option<Value>);
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT a.path, btrim(a.checksum_sha256::text), m.metadata \
         FROM artifacts a LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND a.path LIKE '%.gem' \
           AND ($2::text IS NULL OR LOWER(a.name) = LOWER($2) \
                OR a.path LIKE '%/' || $3 || '-%.gem' ESCAPE '\\' \
                OR a.path LIKE $3 || '-%.gem' ESCAPE '\\') \
         ORDER BY a.created_at, a.path",
    )
    .bind(repo_id)
    .bind(name)
    .bind(crate::api::handlers::escape_like_literal(
        name.unwrap_or(""),
    ))
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .iter()
        .filter_map(|(path, sha, meta)| gem_row(path, sha, meta.as_ref()))
        .filter(|r| name.is_none_or(|n| r.name.eq_ignore_ascii_case(n)))
        .collect())
}

// ------------------------------------------------------------------ hooks ----

/// Index a stored `.gem` from its own gemspec: the row gets the gem's name
/// and version and the native push metadata, so every native index lists
/// it. `Ok(false)` for anything that is not a readable gem.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    if !path.ends_with(".gem") {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Ok(spec) = RubygemsHandler::extract_gemspec(&bytes) else {
        return Ok(false);
    };
    if spec.name.is_empty() || spec.version.is_empty() {
        return Ok(false);
    }
    let row: Option<(Uuid, i64, String)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false \
         RETURNING id, size_bytes, btrim(checksum_sha256::text)",
    )
    .bind(repo.id)
    .bind(path)
    .bind(&spec.name)
    .bind(&spec.version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id, size, sha256)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let metadata = json!({
        "gemspec": serde_json::to_value(&spec).unwrap_or_default(),
        "filename": store::file_name(path),
    });
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'rubygems', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    crate::services::package_service::PackageService::new(state.db.clone())
        .try_create_or_update_from_artifact(
            repo.id,
            &spec.name,
            &spec.version,
            size,
            &sha256,
            spec.summary.as_deref(),
            Some(json!({ "format": "rubygems" })),
        )
        .await;
    Ok(true)
}

/// Hooks of `gems` repositories.
pub struct GemsHooks;

#[async_trait]
impl FormatHooks for GemsHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Gem not indexed");
        }
    }

    /// A stored gem (the seed of a new repository among them) is indexed by
    /// the queue when no client deploy indexed it first.
    fn index_scope(&self, path: &str) -> Option<String> {
        path.ends_with(".gem").then(String::new)
    }

    /// Index every stored gem that has no gemspec metadata yet.
    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT a.path FROM artifacts a \
             LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND a.path LIKE '%.gem' AND a.is_deleted = false \
               AND (m.artifact_id IS NULL OR m.metadata->'gemspec' IS NULL)",
        )
        .bind(repo.id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        for path in &paths {
            index_stored(state, repo, path).await?;
        }
        Ok(())
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn row(version: &str, deps: &[(&str, &str)]) -> GemRow {
        GemRow {
            name: "demo".into(),
            version: version.into(),
            platform: "ruby".into(),
            sha256: "abc".into(),
            deps: deps
                .iter()
                .map(|(n, r)| (n.to_string(), r.to_string()))
                .collect(),
            required_ruby: None,
            summary: "s".into(),
            file: format!("demo-{version}.gem"),
        }
    }

    #[test]
    fn parses_the_operations_this_module_owns() {
        let get = Method::GET;
        assert_eq!(parse(&get, "versions"), Some(Op::Versions));
        assert_eq!(parse(&get, "info/rake"), Some(Op::Info("rake")));
        assert_eq!(parse(&get, "info/../x"), None);
        assert_eq!(
            parse(&get, "api/v1/gems/rake.json"),
            Some(Op::GemJson("rake"))
        );
        assert_eq!(parse(&get, "api/v1/gems/rake"), Some(Op::GemJson("rake")));
        assert_eq!(parse(&get, "api/v1/search.json"), Some(Op::Search));
        assert_eq!(parse(&get, "api/v1/search"), Some(Op::Search));
        assert_eq!(
            parse(&get, "api/v1/api_key.yaml"),
            Some(Op::ApiKey(KeyFormat::Yaml))
        );
        assert_eq!(
            parse(&get, "api/v1/api_key"),
            Some(Op::ApiKey(KeyFormat::Plain))
        );
        assert_eq!(
            parse(&get, "api/v1/api_key.json"),
            Some(Op::ApiKey(KeyFormat::Json))
        );
        assert_eq!(parse(&get, "api/v1/ep-no-such-call"), Some(Op::UnknownCall));
        assert_eq!(parse(&get, "api/v1/versions/rake.json"), None);
        assert_eq!(parse(&get, "api/v1/dependencies"), None);
        assert_eq!(parse(&get, ""), Some(Op::Root));
        assert_eq!(parse(&Method::DELETE, "api/v1/gems/yank"), Some(Op::Yank));
        assert_eq!(parse(&Method::DELETE, "api/v1/gems/x"), None);
        assert_eq!(
            parse(&Method::DELETE, "gems/a-1.0.gem"),
            Some(Op::File("a-1.0.gem"))
        );
        assert_eq!(
            parse(&Method::HEAD, "gems/a-1.0.gem"),
            Some(Op::File("a-1.0.gem"))
        );
        assert_eq!(parse(&get, "gems/a-1.0.gem"), None);
        assert_eq!(parse(&Method::DELETE, "gems/../x.gem"), None);
        assert_eq!(parse(&Method::POST, "api/v1/gems"), None);
        assert_eq!(parse(&get, "specs.4.8.gz"), None);
    }

    #[test]
    fn info_lines_follow_the_compact_index_format() {
        let mut r = row("0.1.0", &[("rake", ">= 1.0"), ("json", ">= 2, < 3")]);
        assert_eq!(
            r.info_line(),
            "0.1.0 rake:>= 1.0,json:>= 2&< 3|checksum:abc"
        );
        r.required_ruby = Some(">= 2.7".into());
        r.platform = "java".into();
        assert_eq!(
            r.info_line(),
            "0.1.0-java rake:>= 1.0,json:>= 2&< 3|checksum:abc,ruby:>= 2.7"
        );
        let plain = row("1.0", &[]);
        assert_eq!(plain.info_line(), "1.0 |checksum:abc");
        assert_eq!(info_doc(&[plain]), "---\n1.0 |checksum:abc\n");
    }

    #[test]
    fn versions_lists_each_gem_with_the_md5_of_its_info() {
        let rows = vec![row("0.1.0", &[]), row("0.2.0", &[])];
        let doc = versions_doc("2026-01-01T00:00:00Z", &rows);
        let md5 = md5_hex(info_doc(&rows).as_bytes());
        assert_eq!(
            doc,
            format!("created_at: 2026-01-01T00:00:00Z\n---\ndemo 0.1.0,0.2.0 {md5}\n")
        );
    }

    #[test]
    fn rows_come_from_the_gemspec_or_the_file_name() {
        let meta = json!({"gemspec": {
            "name": "demo", "version": "0.1.0", "summary": "S",
            "dependencies": [
                {"name": "rake", "requirements": ">= 1.0", "dep_type": "runtime"},
                {"name": "rspec", "requirements": "~> 3", "dep_type": "development"}
            ]
        }});
        let r = gem_row("demo/0.1.0/demo-0.1.0.gem", " abc ", Some(&meta)).unwrap();
        assert_eq!(r.platform, "ruby");
        assert_eq!(r.sha256, "abc");
        assert_eq!(r.deps, vec![("rake".to_string(), ">= 1.0".to_string())]);
        assert_eq!(r.summary, "S");
        let f = gem_row("gems/rubygems-update-0.0.1.gem", "x", None).unwrap();
        assert_eq!(
            (f.name.as_str(), f.version.as_str()),
            ("rubygems-update", "0.0.1")
        );
        assert!(gem_row("gems/readme.txt", "x", None).is_none());
    }

    #[test]
    fn gem_json_carries_platform_and_a_download_uri() {
        let v = gem_json(
            "http://h/artifactory",
            "k",
            &row("0.1.0", &[("rake", ">= 1")]),
        );
        assert_eq!(v["platform"], "ruby");
        assert_eq!(
            v["gem_uri"],
            "http://h/artifactory/api/gems/k/gems/demo-0.1.0.gem"
        );
        assert_eq!(v["dependencies"]["runtime"][0]["name"], "rake");
    }

    #[test]
    fn api_key_yaml_and_search_query() {
        assert_eq!(
            api_key_yaml("Basic eDp5"),
            "---\n:rubygems_api_key: Basic eDp5\n"
        );
        assert_eq!(search_query(Some("a=1&query=my+gem")), "my gem");
        assert_eq!(search_query(None), "");
    }

    #[test]
    fn latest_keeps_the_last_pushed_version_per_name() {
        let mut other = row("9", &[]);
        other.name = "aaa".into();
        let latest = latest_per_name(vec![row("1", &[]), other, row("2", &[])]);
        let got: Vec<_> = latest
            .iter()
            .map(|r| (r.name.as_str(), r.version.as_str()))
            .collect();
        assert_eq!(got, vec![("aaa", "9"), ("demo", "2")]);
    }

    #[test]
    fn yank_needs_a_local_and_credentials() {
        let mut repo = FmtRepo {
            id: Uuid::nil(),
            key: "k".into(),
            rclass: "local".into(),
            package_type: "gems".into(),
            config: json!({}),
        };
        let mut h = HeaderMap::new();
        assert_eq!(yank(&h, &repo).status(), StatusCode::UNAUTHORIZED);
        h.insert(header::AUTHORIZATION, "Basic eDp5".parse().unwrap());
        assert_eq!(yank(&h, &repo).status(), StatusCode::OK);
        assert_eq!(api_key(&h, KeyFormat::Plain).status(), StatusCode::OK);
        repo.rclass = "virtual".into();
        assert_eq!(yank(&h, &repo).status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            api_key(&HeaderMap::new(), KeyFormat::Plain).status(),
            StatusCode::UNAUTHORIZED
        );
    }
}
