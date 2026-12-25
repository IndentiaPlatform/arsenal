//! Hangar-compatible hub features on IndentiaDB: repositories, datasets,
//! collections, discussions, likes, gated access, Git smart HTTP, Xet uploads,
//! Ollama, model/dataset indexing, viewers and Discover.
mod community;
mod datasets;
mod discover;
pub(crate) mod git;
mod imports;
mod index;
pub(crate) mod ollama;
mod store;
mod xet;

use crate::db::{sha, unavailable, ApiResult, Db};
use crate::{json, Code, Extension, Identity, Json, Router, State, Value};
use axum::extract::{OriginalUri, Path, Query};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use chrono::{SecondsFormat, Utc};
use store::{list, load, save, update, valid_part};

const REPOS: &str = "hubRepos";

pub(crate) fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(super) fn public_url(headers: &HeaderMap) -> String {
    std::env::var("ARSENAL_PUBLIC_URL")
        .or_else(|_| std::env::var("ARSENAL_MODEL_PUBLIC_URL"))
        .ok()
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .unwrap_or_else(|| {
            let host = headers
                .get("host")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("localhost:8080");
            let proto = headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .filter(|s| *s == "http" || *s == "https")
                .unwrap_or("http");
            format!("{proto}://{host}")
        })
        .trim_end_matches('/')
        .to_string()
}

pub(super) fn repo_key(rtype: &str, ns: &str, name: &str) -> String {
    format!("{rtype}/{ns}/{name}")
}

pub(super) fn valid_rtype(rtype: &str) -> bool {
    matches!(rtype, "model" | "dataset")
}

pub(super) fn valid_repo(rtype: &str, ns: &str, name: &str) -> bool {
    valid_rtype(rtype) && valid_part(ns, 96) && valid_part(name, 200)
}

pub(super) async fn repo_meta(
    db: &Db,
    rtype: &str,
    ns: &str,
    name: &str,
) -> ApiResult<Option<Value>> {
    if !valid_repo(rtype, ns, name) {
        return Ok(None);
    }
    Ok(load(db, REPOS, &repo_key(rtype, ns, name))
        .await?
        .map(|(_, v)| v))
}

pub(super) async fn ensure_repo(
    db: &Db,
    user: &Identity,
    rtype: &str,
    ns: &str,
    name: &str,
) -> ApiResult<Value> {
    if !valid_repo(rtype, ns, name) {
        return Err(Code::BAD_REQUEST);
    }
    if let Some(meta) = repo_meta(db, rtype, ns, name).await? {
        return Ok(meta);
    }
    let meta = json!({
        "repository": format!("{rtype}/{ns}/{name}"),
        "path": format!("{ns}/{name}"),
        "sha256": sha(repo_key(rtype, ns, name)),
        "id": format!("{ns}/{name}"),
        "type": rtype,
        "namespace": ns,
        "name": name,
        "visibility": "public",
        "owner": user.name,
        "description": "",
        "license": null,
        "task": null,
        "library": null,
        "tags": [],
        "gated": null,
        "mirror": false,
        "created": now(),
        "updated": now(),
    });
    save(db, REPOS, &repo_key(rtype, ns, name), &meta).await?;
    Ok(meta)
}

pub(super) async fn can_read(db: &Db, user: Option<&Identity>, meta: &Value) -> ApiResult<bool> {
    if meta["visibility"] == "public" {
        return Ok(true);
    }
    let Some(user) = user else {
        return Ok(false);
    };
    if user.admin || meta["owner"] == user.name {
        return Ok(true);
    }
    if meta["visibility"] == "internal" {
        if meta["gated"].is_object() {
            return gated_allowed(db, meta, &user.name).await;
        }
        return Ok(true);
    }
    let repo = meta["path"].as_str().unwrap_or_default();
    if !user.allows(repo, "read")
        && !user.allows(meta["repository"].as_str().unwrap_or_default(), "read")
    {
        return Ok(false);
    }
    if meta["gated"].is_object() {
        return gated_allowed(db, meta, &user.name).await;
    }
    Ok(true)
}

pub(super) async fn gated_allowed(db: &Db, meta: &Value, user: &str) -> ApiResult<bool> {
    let repo = repo_ident(meta);
    for (_, r) in list(db, community::ACCESS).await? {
        if r["repo"] == repo && r["user"] == user && r["state"] == "approved" {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn repo_ident(meta: &Value) -> String {
    format!(
        "{}/{}",
        meta["type"].as_str().unwrap_or("model"),
        meta["path"].as_str().unwrap_or_default()
    )
}

pub(super) async fn require_read_meta(
    db: &Db,
    user: Option<&Identity>,
    rtype: &str,
    ns: &str,
    name: &str,
) -> ApiResult<Value> {
    let meta = repo_meta(db, rtype, ns, name)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if !can_read(db, user, &meta).await? {
        return if user.is_none() {
            Err(Code::UNAUTHORIZED)
        } else {
            Err(Code::FORBIDDEN)
        };
    }
    if !gated_ok(db, &meta, user).await? {
        return Err(Code::FORBIDDEN);
    }
    Ok(meta)
}

/// Gated repositories require an approved access request (owners and admins
/// always pass). Metadata listing uses `can_read` so users can discover a
/// gated repo and request access.
pub(super) async fn gated_ok(db: &Db, meta: &Value, user: Option<&Identity>) -> ApiResult<bool> {
    if !meta["gated"].is_object() {
        return Ok(true);
    }
    let Some(user) = user else {
        return Ok(false);
    };
    if user.admin || meta["owner"] == user.name {
        return Ok(true);
    }
    gated_allowed(db, meta, &user.name).await
}

pub(super) async fn require_write_meta(
    db: &Db,
    user: &Identity,
    rtype: &str,
    ns: &str,
    name: &str,
) -> ApiResult<Value> {
    let meta = repo_meta(db, rtype, ns, name)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if user.admin || meta["owner"] == user.name {
        return Ok(meta);
    }
    let owner_repo = meta["path"].as_str().unwrap_or_default();
    if user.allows(owner_repo, "write")
        || user.allows(meta["repository"].as_str().unwrap_or_default(), "write")
    {
        Ok(meta)
    } else {
        Err(Code::FORBIDDEN)
    }
}

/// Optional authentication for public Hub, Git, Ollama and Xet routes.
pub(super) async fn optional_auth(db: &Db, headers: &HeaderMap) -> ApiResult<Option<Identity>> {
    let Some(raw) = headers.get("authorization").and_then(|v| v.to_str().ok()) else {
        if headers.contains_key("cookie") {
            return match super::session::authenticate(db, headers).await {
                Ok(u) => Ok(Some(u)),
                Err(_) => Ok(None),
            };
        }
        return Ok(None);
    };
    if let Some(b64) = raw.strip_prefix("Basic ") {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let bytes = STANDARD
            .decode(b64.trim())
            .map_err(|_| Code::UNAUTHORIZED)?;
        let text = String::from_utf8(bytes).map_err(|_| Code::UNAUTHORIZED)?;
        let (user, key) = text.split_once(':').ok_or(Code::UNAUTHORIZED)?;
        return super::check_key(db, user, key).await.map(Some);
    }
    if let Some(token) = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))
    {
        let (user, key) = token.split_once(':').ok_or(Code::UNAUTHORIZED)?;
        return super::check_key(db, user, key).await.map(Some);
    }
    Err(Code::UNAUTHORIZED)
}

pub(crate) fn router() -> Router<Db> {
    Router::new()
        .route("/api/hub/repos", get(repos_list).post(repos_create))
        .route(
            "/api/hub/repos/{rtype}/{ns}/{name}",
            get(repo_get).patch(repo_patch).delete(repo_delete),
        )
        .merge(community::router())
        .merge(datasets::router())
        .merge(discover::router())
        .merge(imports::router())
        .merge(index::router())
        .merge(xet::router())
        .merge(ollama::router())
        .route(
            "/api/v1/me/ollama-keys",
            get(ollama::keys).post(ollama::key_add),
        )
        .route("/api/v1/me/ollama-keys/{id}", delete(ollama::key_remove))
}

/// Routes that parse their own credentials (Git, LFS, HF root reads, Xet CAS).
pub(crate) fn public_router() -> Router<Db> {
    Router::new()
        .merge(datasets::public_router())
        .route("/api/models", get(index::models_list))
        .route("/api/models/{ns}/{name}", get(index::model_info))
        .route(
            "/api/models/{ns}/{name}/revision/{rev}",
            get(index::model_info_rev),
        )
        .route("/api/models/{ns}/{name}/tree/{rev}", get(index::model_tree))
        .route(
            "/api/models/{ns}/{name}/tree/{rev}/{*path}",
            get(index::model_tree_sub),
        )
        .route("/api/models/{ns}/{name}/refs", get(index::model_refs))
        .route("/api/models/{ns}/{name}/settings", put(repo_settings))
        .route("/api/datasets/{ns}/{name}/settings", put(repo_settings))
        .route("/api/validate-yaml", post(validate_yaml))
        .route(
            "/api/models/{ns}/{name}/preupload/{rev}",
            post(index::model_preupload),
        )
        .route(
            "/api/models/{ns}/{name}/commit/{rev}",
            post(index::model_commit),
        )
        .route(
            "/api/models/{ns}/{name}/resolve/{rev}/{*path}",
            get(index::model_resolve),
        )
        .route(
            "/api/datasets/{ns}/{name}/xet-write-token/{rev}",
            get(xet::write_token),
        )
        .route(
            "/api/models/{ns}/{name}/xet-read-token/{rev}",
            get(xet::read_token),
        )
        .route(
            "/api/datasets/{ns}/{name}/xet-read-token/{rev}",
            get(xet::read_token),
        )
        .route("/v1/telemetry", post(|| async { Code::OK }))
        .route("/xet-cas/v1/telemetry", post(|| async { Code::OK }))
        .route("/xet-cas/v1/chunks/{prefix}/{hash}", get(xet::chunks))
        .route("/xet-cas/v1/xorbs/{prefix}/{hash}", post(xet::xorb))
        .route("/xet-cas/v2/shards", post(xet::shards_v2))
        .route("/xet-cas/v1/shards", post(xet::shards))
        .route("/{org}/{repo}/{*rest}", axum::routing::any(git::dispatch))
}

// ---------------------------------------------------------------- repo API

#[derive(Default, serde::Deserialize)]
pub(super) struct RepoQuery {
    #[serde(rename = "type")]
    rtype: Option<String>,
    q: Option<String>,
    ns: Option<String>,
    task: Option<String>,
    library: Option<String>,
    licence: Option<String>,
    mirror: Option<String>,
}

pub(super) async fn repo_records(db: &Db) -> ApiResult<Vec<Value>> {
    Ok(list(db, REPOS).await?.into_iter().map(|(_, v)| v).collect())
}

async fn repos_list(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Query(q): Query<RepoQuery>,
) -> ApiResult<Json<Value>> {
    let mut items = Vec::new();
    for meta in repo_records(&db).await? {
        if q.rtype.as_deref().is_some_and(|t| meta["type"] != t)
            || q.ns.as_deref().is_some_and(|t| meta["namespace"] != t)
            || q.task.as_deref().is_some_and(|t| meta["task"] != t)
            || q.library.as_deref().is_some_and(|t| meta["library"] != t)
            || q.licence.as_deref().is_some_and(|t| meta["license"] != t)
        {
            continue;
        }
        let mirror = meta["mirror"].as_bool().unwrap_or(false);
        if let Some(m) = q.mirror.as_deref() {
            if (m == "true") != mirror {
                continue;
            }
        }
        if let Some(needle) = q.q.as_deref().map(str::to_ascii_lowercase) {
            let hay = format!(
                "{} {} {}",
                meta["path"].as_str().unwrap_or_default(),
                meta["description"].as_str().unwrap_or_default(),
                meta["tags"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default()
            )
            .to_ascii_lowercase();
            if !hay.contains(&needle) {
                continue;
            }
        }
        if !can_read(&db, Some(&user), &meta).await? {
            continue;
        }
        items.push(meta);
    }
    let mut facets = serde_json::Map::new();
    for key in ["type", "namespace", "task", "library", "license"] {
        let mut counts = std::collections::BTreeMap::<String, u64>::new();
        for it in &items {
            if let Some(v) = it[key].as_str() {
                *counts.entry(v.to_string()).or_default() += 1;
            }
        }
        if !counts.is_empty() {
            facets.insert(
                key.into(),
                Value::Object(counts.into_iter().map(|(k, n)| (k, json!(n))).collect()),
            );
        }
    }
    Ok(Json(
        json!({"items":items, "facets":facets, "next_cursor":null}),
    ))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RepoCreate {
    #[serde(rename = "type")]
    rtype: Option<String>,
    id: Option<String>,
    #[serde(alias = "organization")]
    namespace: Option<String>,
    name: Option<String>,
    #[serde(alias = "private")]
    private: Option<bool>,
    visibility: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    task: Option<String>,
    #[serde(default)]
    library: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    gated: Option<Value>,
}

async fn repos_create(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Json(input): Json<RepoCreate>,
) -> ApiResult<Json<Value>> {
    let rtype = input.rtype.as_deref().unwrap_or("model");
    let (ns, name) = match (
        input.namespace.as_deref(),
        input.name.as_deref(),
        input.id.as_deref(),
    ) {
        (Some(ns), Some(name), _) => (ns.to_string(), name.to_string()),
        (_, _, Some(id)) => {
            let (ns, name) = id.split_once('/').ok_or(Code::BAD_REQUEST)?;
            (ns.to_string(), name.to_string())
        }
        _ => (
            user.name.clone(),
            uuid::Uuid::new_v4().to_string()[..8].to_string(),
        ),
    };
    if !valid_repo(rtype, &ns, &name) {
        return Err(Code::BAD_REQUEST);
    }
    if repo_meta(&db, rtype, &ns, &name).await?.is_some() {
        return Err(Code::CONFLICT);
    }
    let visibility = input
        .visibility
        .clone()
        .unwrap_or_else(|| match input.private {
            Some(true) => "private".into(),
            _ => "public".into(),
        });
    if !matches!(visibility.as_str(), "public" | "internal" | "private") {
        return Err(Code::BAD_REQUEST);
    }
    let meta = json!({
        "repository": format!("{rtype}/{ns}/{name}"),
        "path": format!("{ns}/{name}"),
        "sha256": sha(repo_key(rtype, &ns, &name)),
        "id": format!("{ns}/{name}"),
        "type": rtype,
        "namespace": ns,
        "name": name,
        "visibility": visibility,
        "owner": user.name,
        "description": input.description.clone().unwrap_or_default(),
        "license": input.license,
        "task": input.task,
        "library": input.library,
        "tags": input.tags.unwrap_or_default(),
        "gated": input.gated,
        "mirror": false,
        "created": now(),
        "updated": now(),
    });
    save(&db, REPOS, &repo_key(rtype, &ns, &name), &meta).await?;
    Ok(Json(meta))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RepoPatch {
    description: Option<String>,
    visibility: Option<String>,
    license: Option<Option<String>>,
    task: Option<Option<String>>,
    library: Option<Option<String>>,
    tags: Option<Vec<String>>,
    gated: Option<Value>,
}

async fn repo_get(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((rtype, ns, name)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let meta = repo_meta(&db, &rtype, &ns, &name)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if !can_read(&db, Some(&user), &meta).await? {
        return Err(Code::FORBIDDEN);
    }
    Ok(Json(meta))
}

async fn repo_patch(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((rtype, ns, name)): Path<(String, String, String)>,
    Json(p): Json<RepoPatch>,
) -> ApiResult<Json<Value>> {
    let _ = require_write_meta(&db, &user, &rtype, &ns, &name).await?;
    let mut meta = repo_meta(&db, &rtype, &ns, &name)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if let Some(d) = p.description {
        meta["description"] = json!(d);
    }
    if let Some(v) = p.visibility {
        if !matches!(v.as_str(), "public" | "internal" | "private") {
            return Err(Code::BAD_REQUEST);
        }
        meta["visibility"] = json!(v);
    }
    if let Some(v) = p.license {
        meta["license"] = json!(v);
    }
    if let Some(v) = p.task {
        meta["task"] = json!(v);
    }
    if let Some(v) = p.library {
        meta["library"] = json!(v);
    }
    if let Some(v) = p.tags {
        meta["tags"] = json!(v);
    }
    if let Some(v) = p.gated {
        meta["gated"] = v;
    }
    meta["updated"] = json!(now());
    update(&db, REPOS, &repo_key(&rtype, &ns, &name), |_| {
        Ok(meta.clone())
    })
    .await?;
    Ok(Json(meta))
}

async fn repo_delete(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((rtype, ns, name)): Path<(String, String, String)>,
) -> ApiResult<Code> {
    let meta = repo_meta(&db, &rtype, &ns, &name)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    if !(user.admin || meta["owner"] == user.name) {
        return Err(Code::FORBIDDEN);
    }
    store::remove(&db, REPOS, &repo_key(&rtype, &ns, &name)).await?;
    Ok(Code::NO_CONTENT)
}

// Helpers shared by the feature modules.
pub(super) fn hf_error(
    code: Code,
    error_code: &str,
    message: impl Into<String>,
) -> axum::response::Response {
    let message = message.into();
    let mut res = (code, Json(json!({"error": message.clone()}))).into_response();
    if !error_code.is_empty() {
        if let Ok(v) = axum::http::HeaderValue::from_str(error_code) {
            res.headers_mut().insert("x-error-code", v);
        }
    }
    if let Ok(v) = axum::http::HeaderValue::from_str(&message) {
        res.headers_mut().insert("x-error-message", v);
    }
    res
}

pub(super) async fn persist_bytes(db: &Db, bytes: &[u8]) -> ApiResult<String> {
    let hash = sha(bytes);
    let temp = tempfile::NamedTempFile::new_in(&db.root).map_err(unavailable)?;
    tokio::fs::write(temp.path(), bytes)
        .await
        .map_err(unavailable)?;
    crate::models::storage::persist(db, temp, &hash).await?;
    Ok(hash)
}

async fn repo_settings(
    State(db): State<Db>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    match repo_settings_inner(&db, &uri, &headers, &body).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(c) => hf_error(c, "BadRequest", "Could not update repository settings"),
    }
}

async fn repo_settings_inner(
    db: &Db,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
    body: &[u8],
) -> ApiResult<()> {
    let input: Value = serde_json::from_slice(body).map_err(|_| Code::BAD_REQUEST)?;
    let segments: Vec<&str> = uri.path().trim_start_matches("/api/").split('/').collect();
    let is_dataset = segments.first() == Some(&"datasets");
    let rtype = if is_dataset { "dataset" } else { "model" };
    let Some(ns) = segments.get(1) else {
        return Err(Code::NOT_FOUND);
    };
    let Some(name) = segments.get(2) else {
        return Err(Code::NOT_FOUND);
    };
    let user = optional_auth(db, headers)
        .await?
        .ok_or(Code::UNAUTHORIZED)?;
    let meta = require_write_meta(db, &user, rtype, ns, name).await?;
    let mut updated = meta.clone();
    if let Some(g) = input.get("gated") {
        updated["gated"] = match g {
            Value::Bool(false) | Value::Null => Value::Null,
            Value::Bool(true) => json!({"mode": "manual"}),
            Value::String(s) if s == "auto" || s == "automatic" => json!({"mode": "automatic"}),
            Value::String(s) if s == "manual" => json!({"mode": "manual"}),
            Value::String(s) if s == "false" => Value::Null,
            _ => return Err(Code::BAD_REQUEST),
        };
    }
    if let Some(v) = input.get("visibility").and_then(Value::as_str) {
        if !matches!(v, "public" | "internal" | "private") {
            return Err(Code::BAD_REQUEST);
        }
        updated["visibility"] = json!(v);
    }
    if let Some(private) = input.get("private").and_then(Value::as_bool) {
        updated["visibility"] = json!(if private { "private" } else { "public" });
    }
    updated["updated"] = json!(now());
    update(db, REPOS, &repo_key(rtype, ns, name), |_| {
        Ok(updated.clone())
    })
    .await?;
    Ok(())
}

async fn validate_yaml() -> Json<Value> {
    Json(json!({"warnings": [], "errors": []}))
}

// ------------------------------------------------------ LFS object ownership

pub(super) async fn record_lfs_uploader(db: &Db, oid: &str, user: &Identity) -> ApiResult<()> {
    let key = format!("{oid}/{}", user.name);
    save(
        db,
        "hubLfsUploaders",
        &key,
        &json!({
            "repository": "lfs", "path": oid, "sha256": sha(&key),
            "oid": oid, "user": user.name, "created": now()
        }),
    )
    .await
}

/// Whether a Commit author may point at an LFS object: they uploaded its bytes
/// (Git LFS, Hub API or Xet) or they can read the files of a repository that
/// already holds it.
pub(super) async fn can_reference_lfs(
    db: &Db,
    user: Option<&Identity>,
    meta: &Value,
    oid: &str,
) -> ApiResult<bool> {
    let Some(user) = user else {
        return Ok(false);
    };
    if load(db, "hubLfsUploaders", &format!("{oid}/{}", user.name))
        .await?
        .is_some()
    {
        return Ok(true);
    }
    let ns = meta["namespace"].as_str().unwrap_or_default();
    let name = meta["name"].as_str().unwrap_or_default();
    if meta["type"] == "dataset" {
        for (_, s) in list(db, "hubDatasets").await? {
            if s["ns"] != ns || s["name"] != name {
                continue;
            }
            let holds = s["files"]
                .as_array()
                .is_some_and(|a| a.iter().any(|f| f["sha256"] == oid));
            if holds
                && can_read(db, Some(user), meta).await?
                && gated_ok(db, meta, Some(user)).await?
            {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    // Model: the current snapshot of this repo.
    if can_read(db, Some(user), meta).await? && gated_ok(db, meta, Some(user)).await? {
        if let Some(snap) = index::readable_snapshot(db, Some(user), ns, name, None).await? {
            if snap["manifest"]["files"]
                .as_array()
                .is_some_and(|a| a.iter().any(|f| f["sha256"] == oid))
            {
                return Ok(true);
            }
        }
    }
    // Another model repository the caller can read that holds the object.
    for (_, s) in list(db, "modelSnapshots").await? {
        let holds = s["manifest"]["files"]
            .as_array()
            .is_some_and(|a| a.iter().any(|f| f["sha256"] == oid));
        if !holds {
            continue;
        }
        let Some((rns, rname)) = s["path"].as_str().and_then(|p| p.split_once('/')) else {
            continue;
        };
        if let Some(m) = repo_meta(db, "model", rns, rname).await? {
            if can_read(db, Some(user), &m).await? && gated_ok(db, &m, Some(user)).await? {
                return Ok(true);
            }
        } else if user.allows(s["repository"].as_str().unwrap_or_default(), "read") {
            return Ok(true);
        }
    }
    Ok(false)
}
