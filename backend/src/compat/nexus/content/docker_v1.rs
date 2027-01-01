//! The legacy docker registry v1 API under `/repository/<name>/v1/...`,
//! answered only while the repository has `docker.v1Enabled`
//! (REQ-NEXUS-FMT-A-033). With it off, the `/v1` tree falls through to the
//! generic HTML 404 of the dispatcher.
//!
//! The native registry speaks v2 only, so everything v1 lives in the tables
//! of migration `622_nexus_docker_v1.sql`. The layer bytes go to the
//! repository's native storage. `search` also reads the v2 tags (`oci_tags`),
//! so images pushed with a v2 client are found.

use arsenal_store::StorePool;
use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use futures::StreamExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::handlers::Resolved;

/// The fixed page size of `/v1/search`.
const PAGE_SIZE: usize = 25;

pub const REPOSITORY_NOT_FOUND: &str = "Repository not found";
pub const TAG_NOT_FOUND: &str = "Tag not found";
pub const IMAGES_NOT_FOUND: &str = "images not found";
pub const IMAGE_NOT_FOUND: &str = "Image not found";
pub const INVALID_IMAGE_ID: &str = "Invalid image ID";
pub const CHECKSUM_MISMATCH: &str = "Checksum mismatch";
pub const INVALID_DATA: &str = "Invalid data";

/// A v1 repository name: `<namespace>/<name>`, `library` when sent bare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub namespace: String,
    pub name: String,
}

impl Name {
    fn of(segments: &[&str]) -> Option<Self> {
        match segments {
            [n] if !n.is_empty() => Some(Self {
                namespace: "library".into(),
                name: (*n).into(),
            }),
            [ns, n] if !ns.is_empty() && !n.is_empty() => Some(Self {
                namespace: (*ns).into(),
                name: (*n).into(),
            }),
            _ => None,
        }
    }
}

/// The image steps below `/v1/images/<id>/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Json,
    Layer,
    Ancestry,
    Checksum,
}

/// A `/v1/...` request path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Ping,
    Search,
    Users,
    Repository(Name),
    Images(Name),
    Tags(Name),
    Tag(Name, String),
    Image(String, Step),
    Other,
}

/// Whether `path` (below the repository) is in the v1 tree.
pub fn is_v1(path: &str) -> bool {
    path == "/v1" || path.starts_with("/v1/")
}

/// The [`Op`] of `path` (below the repository, starting with `/v1`).
pub fn parse(path: &str) -> Op {
    let rest = path.strip_prefix("/v1/").unwrap_or("");
    let rest = rest.trim_end_matches('/');
    match rest {
        "_ping" => return Op::Ping,
        "search" => return Op::Search,
        "users" => return Op::Users,
        _ => {}
    }
    if rest.starts_with("users/") {
        return Op::Users;
    }
    if let Some(img) = rest.strip_prefix("images/") {
        let parts: Vec<&str> = img.split('/').collect();
        if let [id, step] = parts.as_slice() {
            let step = match *step {
                "json" => Step::Json,
                "layer" => Step::Layer,
                "ancestry" => Step::Ancestry,
                "checksum" => Step::Checksum,
                _ => return Op::Other,
            };
            return Op::Image((*id).to_string(), step);
        }
        return Op::Other;
    }
    let Some(r) = rest.strip_prefix("repositories/") else {
        return Op::Other;
    };
    let segs: Vec<&str> = r.split('/').collect();
    let n = segs.len();
    let named = |s: &[&str]| Name::of(s);
    let op = match segs.last().copied() {
        Some("images") if n >= 2 => named(&segs[..n - 1]).map(Op::Images),
        Some("tags") if n >= 2 => named(&segs[..n - 1]).map(Op::Tags),
        _ if n >= 3 && segs[n - 2] == "tags" => {
            named(&segs[..n - 2]).map(|nm| Op::Tag(nm, segs[n - 1].to_string()))
        }
        _ => named(&segs).map(Op::Repository),
    };
    op.unwrap_or(Op::Other)
}

/// Whether `id` is a well-formed v1 image id (64 lowercase hex).
pub fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `host[:port]` of the absolute `base` URL.
pub fn host_of(base: &str) -> String {
    let h = base.split_once("://").map(|(_, h)| h).unwrap_or(base);
    h.split('/').next().unwrap_or(h).to_string()
}

/// A sha256 fed with `json + "\n"`, to be fed the layer next.
fn payload_hasher(json: &str) -> Sha256 {
    let mut h = Sha256::new();
    h.update(json.as_bytes());
    h.update(b"\n");
    h
}

/// `sha256:<hex>` of `json + "\n" + layer`, the v1 checksum payload.
#[cfg(test)]
fn payload_checksum(json: &str, layer: &[u8]) -> String {
    let mut h = payload_hasher(json);
    h.update(layer);
    format!("sha256:{}", hex::encode(h.finalize()))
}

/// The `/v1/search` document of `names` (`<image>:<tag>`) for `query`.
pub fn search_document(query: &str, host: &str, names: &[String]) -> Value {
    let results: Vec<Value> = names
        .iter()
        .take(PAGE_SIZE)
        .map(|n| json!({"name": format!("{host}/{n}"), "description": ""}))
        .collect();
    json!({
        "query": query,
        "num_results": names.len(),
        "num_pages": 1,
        "page": 1,
        "page_size": PAGE_SIZE,
        "results": results,
    })
}

fn text(status: StatusCode, body: &str) -> Response {
    NexusError::plain(status, body).into_response()
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

fn ok_empty() -> Response {
    json_response(StatusCode::OK, &json!(""))
}

fn db_failure(e: arsenal_store::Error) -> Response {
    tracing::warn!(error = %e, "nexus docker v1: database error");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

fn query_param(query: Option<&str>, key: &str) -> String {
    query
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('=').or(Some((kv, ""))))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| {
            urlencoding::decode(&v.replace('+', " "))
                .map(|c| c.into_owned())
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

/// The repository and, for a group, its members.
async fn scope(db: &StorePool, repository: Uuid) -> Result<Vec<Uuid>, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, Uuid>(
        "SELECT $1::uuid UNION \
         SELECT member_repo_id FROM virtual_repo_members WHERE virtual_repo_id = $1",
    )
    .bind(repository)
    .fetch_all(db)
    .await
}

/// A small (JSON) request body; unreadable or too large → empty.
async fn small_body(body: Body) -> Bytes {
    use axum::extract::FromRequest;
    Bytes::from_request(Request::new(body), &())
        .await
        .unwrap_or_default()
}

/// The JSON array of a small body, if it is one.
async fn json_list(body: Body) -> Option<Value> {
    serde_json::from_slice::<Value>(&small_body(body).await)
        .ok()
        .filter(Value::is_array)
}

/// Answers a `/v1/...` request on a repository with `v1Enabled`.
pub(crate) async fn handle(
    state: &SharedState,
    repo: &Resolved,
    base: &str,
    path: &str,
    request: Request,
) -> Response {
    let db = &state.db;
    let (parts, body) = request.into_parts();
    let method = parts.method;
    let query = parts.uri.query().map(str::to_string);
    let read = matches!(method, Method::GET | Method::HEAD);
    let put = method == Method::PUT;
    let id = repo.repo.id;
    let ids = match scope(db, id).await {
        Ok(v) => v,
        Err(e) => return db_failure(e),
    };
    let host = host_of(base);
    match (parse(path), read) {
        (Op::Ping, true) => json_response(StatusCode::OK, &json!(true)),
        (Op::Search, true) => {
            let q = query_param(query.as_deref(), "q");
            match search(db, &ids, &q).await {
                Ok(names) => json_response(StatusCode::OK, &search_document(&q, &host, &names)),
                Err(e) => db_failure(e),
            }
        }
        (Op::Users, true) => json_response(StatusCode::OK, &json!("OK")),
        // v1 account management is not offered, whatever the credentials.
        (Op::Users, false) => text(StatusCode::UNAUTHORIZED, "Unauthorized"),
        (Op::Repository(n), false) if put => {
            put_index(db, id, &n, json_list(body).await, &host, false).await
        }
        (Op::Images(n), false) if put => {
            put_index(db, id, &n, json_list(body).await, &host, true).await
        }
        (Op::Images(n), true) => get_index(db, &ids, &n, &host).await,
        (Op::Tags(n), true) => get_tags(db, &ids, &n).await,
        (Op::Tag(n, t), true) => get_tag(db, &ids, &n, &t).await,
        (Op::Tag(n, t), false) if put => put_tag(db, id, &n, &t, &small_body(body).await).await,
        (Op::Tag(n, t), false) if method == Method::DELETE => delete_tag(db, id, &n, &t).await,
        (Op::Image(i, step), true) => get_image(state, repo, &ids, &i, step).await,
        (Op::Image(i, step), false) if put => {
            let checksum = parts
                .headers
                .get("X-Docker-Checksum-Payload")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            put_image(state, repo, &i, step, checksum, body).await
        }
        _ => NexusError::html(StatusCode::NOT_FOUND).into_response(),
    }
}

/// `<image>:<tag>` of every v2 and v1 tag in `ids` whose image contains `q`.
async fn search(
    db: &StorePool,
    ids: &[Uuid],
    q: &str,
) -> Result<Vec<String>, arsenal_store::Error> {
    let like = format!("%{}%", crate::api::handlers::escape_like_literal(q));
    arsenal_store::query_scalar::<_, String>(
        "SELECT DISTINCT n FROM ( \
           SELECT name || ':' || tag AS n, name FROM oci_tags \
            WHERE repository_id = ANY($1) AND name <> '' AND tag <> '' \
              AND tag NOT LIKE 'sha256:%' \
           UNION \
           SELECT CASE WHEN namespace = 'library' THEN name ELSE namespace || '/' || name END \
                  || ':' || tag, \
                  CASE WHEN namespace = 'library' THEN name ELSE namespace || '/' || name END \
             FROM nexus_docker_v1_tags WHERE repository_id = ANY($1) \
         ) s WHERE s.name ILIKE $2 ESCAPE '\\' ORDER BY n",
    )
    .bind(ids)
    .bind(like)
    .fetch_all(db)
    .await
}

async fn put_index(
    db: &StorePool,
    repository: Uuid,
    n: &Name,
    list: Option<Value>,
    host: &str,
    images: bool,
) -> Response {
    let Some(list) = list else {
        return text(StatusCode::BAD_REQUEST, INVALID_DATA);
    };
    let res = arsenal_store::query(
        "INSERT INTO nexus_docker_v1_repos (repository_id, namespace, name, images) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (repository_id, namespace, name) DO UPDATE \
           SET images = CASE WHEN $5 OR jsonb_array_length($4) > 0 \
                             THEN $4 ELSE nexus_docker_v1_repos.images END, \
               updated_at = NOW()",
    )
    .bind(repository)
    .bind(&n.namespace)
    .bind(&n.name)
    .bind(&list)
    .bind(images)
    .execute(db)
    .await;
    if let Err(e) = res {
        return db_failure(e);
    }
    let status = if images {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::OK
    };
    let mut resp = if images {
        status.into_response()
    } else {
        json_response(status, &json!(""))
    };
    endpoints(&mut resp, host);
    resp
}

fn endpoints(resp: &mut Response, host: &str) {
    if let Ok(v) = HeaderValue::from_str(host) {
        resp.headers_mut().insert("X-Docker-Endpoints", v);
    }
}

async fn get_index(db: &StorePool, ids: &[Uuid], n: &Name, host: &str) -> Response {
    let found = arsenal_store::query_scalar::<_, Value>(
        "SELECT images FROM nexus_docker_v1_repos \
         WHERE repository_id = ANY($1) AND namespace = $2 AND name = $3 \
         ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(ids)
    .bind(&n.namespace)
    .bind(&n.name)
    .fetch_optional(db)
    .await;
    match found {
        Ok(Some(list)) => {
            let mut resp = json_response(StatusCode::OK, &list);
            endpoints(&mut resp, host);
            resp
        }
        Ok(None) => text(StatusCode::NOT_FOUND, IMAGES_NOT_FOUND),
        Err(e) => db_failure(e),
    }
}

async fn get_tags(db: &StorePool, ids: &[Uuid], n: &Name) -> Response {
    let rows = arsenal_store::query_as::<_, (String, String)>(
        "SELECT DISTINCT ON (tag) tag, image_id FROM nexus_docker_v1_tags \
         WHERE repository_id = ANY($1) AND namespace = $2 AND name = $3 ORDER BY tag",
    )
    .bind(ids)
    .bind(&n.namespace)
    .bind(&n.name)
    .fetch_all(db)
    .await;
    match rows {
        Ok(rows) if rows.is_empty() => text(StatusCode::NOT_FOUND, REPOSITORY_NOT_FOUND),
        Ok(rows) => {
            let map: serde_json::Map<String, Value> = rows
                .into_iter()
                .map(|(t, i)| (t, Value::String(i)))
                .collect();
            json_response(StatusCode::OK, &Value::Object(map))
        }
        Err(e) => db_failure(e),
    }
}

async fn tag_image(
    db: &StorePool,
    ids: &[Uuid],
    n: &Name,
    tag: &str,
) -> Result<Option<String>, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, String>(
        "SELECT image_id FROM nexus_docker_v1_tags \
         WHERE repository_id = ANY($1) AND namespace = $2 AND name = $3 AND tag = $4 LIMIT 1",
    )
    .bind(ids)
    .bind(&n.namespace)
    .bind(&n.name)
    .bind(tag)
    .fetch_optional(db)
    .await
}

async fn get_tag(db: &StorePool, ids: &[Uuid], n: &Name, tag: &str) -> Response {
    match tag_image(db, ids, n, tag).await {
        Ok(Some(i)) => json_response(StatusCode::OK, &Value::String(i)),
        Ok(None) => text(StatusCode::NOT_FOUND, TAG_NOT_FOUND),
        Err(e) => db_failure(e),
    }
}

/// The checks of a tag PUT body, before the image lookup.
pub fn tag_body(body: &[u8]) -> Result<String, Response> {
    let Some(Value::String(id)) = serde_json::from_slice::<Value>(body).ok() else {
        return Err(text(StatusCode::BAD_REQUEST, INVALID_DATA));
    };
    if !valid_id(&id) {
        return Err(text(StatusCode::NOT_FOUND, INVALID_IMAGE_ID));
    }
    Ok(id)
}

async fn put_tag(db: &StorePool, repository: Uuid, n: &Name, tag: &str, body: &[u8]) -> Response {
    let image = match tag_body(body) {
        Ok(i) => i,
        Err(r) => return r,
    };
    let complete = arsenal_store::query_scalar::<_, i64>(
        "SELECT 1::bigint FROM nexus_docker_v1_images \
         WHERE repository_id = $1 AND image_id = $2 AND checksum IS NOT NULL",
    )
    .bind(repository)
    .bind(&image)
    .fetch_optional(db)
    .await;
    match complete {
        Ok(Some(_)) => {}
        Ok(None) => return text(StatusCode::NOT_FOUND, IMAGE_NOT_FOUND),
        Err(e) => return db_failure(e),
    }
    let res = arsenal_store::query(
        "INSERT INTO nexus_docker_v1_tags (repository_id, namespace, name, tag, image_id) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (repository_id, namespace, name, tag) \
         DO UPDATE SET image_id = $5, updated_at = NOW()",
    )
    .bind(repository)
    .bind(&n.namespace)
    .bind(&n.name)
    .bind(tag)
    .bind(&image)
    .execute(db)
    .await;
    match res {
        Ok(_) => ok_empty(),
        Err(e) => db_failure(e),
    }
}

async fn delete_tag(db: &StorePool, repository: Uuid, n: &Name, tag: &str) -> Response {
    let res = arsenal_store::query(
        "DELETE FROM nexus_docker_v1_tags \
         WHERE repository_id = $1 AND namespace = $2 AND name = $3 AND tag = $4",
    )
    .bind(repository)
    .bind(&n.namespace)
    .bind(&n.name)
    .bind(tag)
    .execute(db)
    .await;
    match res {
        Ok(r) if r.rows_affected() == 0 => text(StatusCode::NOT_FOUND, TAG_NOT_FOUND),
        Ok(_) => ok_empty(),
        Err(e) => db_failure(e),
    }
}

#[derive(arsenal_store::FromRow)]
struct ImageRow {
    repository_id: Uuid,
    json: String,
    parent: Option<String>,
    layer_key: Option<String>,
    layer_size: Option<i64>,
    payload_checksum: Option<String>,
    checksum: Option<String>,
}

async fn image(
    db: &StorePool,
    ids: &[Uuid],
    i: &str,
) -> Result<Option<ImageRow>, arsenal_store::Error> {
    arsenal_store::query_as::<_, ImageRow>(
        "SELECT repository_id, json, parent, layer_key, layer_size, payload_checksum, checksum \
         FROM nexus_docker_v1_images WHERE repository_id = ANY($1) AND image_id = $2 \
         ORDER BY created_at LIMIT 1",
    )
    .bind(ids)
    .bind(i)
    .fetch_optional(db)
    .await
}

async fn get_image(
    state: &SharedState,
    repo: &Resolved,
    ids: &[Uuid],
    i: &str,
    step: Step,
) -> Response {
    if matches!(step, Step::Ancestry | Step::Layer) && !valid_id(i) {
        return text(StatusCode::NOT_FOUND, INVALID_IMAGE_ID);
    }
    if !valid_id(i) {
        return text(StatusCode::NOT_FOUND, IMAGE_NOT_FOUND);
    }
    let row = match image(&state.db, ids, i).await {
        Ok(Some(r)) => r,
        Ok(None) => return text(StatusCode::NOT_FOUND, IMAGE_NOT_FOUND),
        Err(e) => return db_failure(e),
    };
    match step {
        Step::Json => {
            let mut resp = (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                row.json.clone(),
            )
                .into_response();
            let h = resp.headers_mut();
            if let Some(size) = row.layer_size {
                h.insert("X-Docker-Size", HeaderValue::from(size));
            }
            if let Some(c) = row
                .checksum
                .as_deref()
                .and_then(|c| HeaderValue::from_str(c).ok())
            {
                h.insert("X-Docker-Checksum-Payload", c);
            }
            resp
        }
        Step::Ancestry => match ancestry(&state.db, ids, i, row.parent).await {
            Ok(list) => json_response(StatusCode::OK, &json!(list)),
            Err(e) => db_failure(e),
        },
        Step::Layer => {
            let Some(key) = row.layer_key else {
                return text(StatusCode::NOT_FOUND, IMAGE_NOT_FOUND);
            };
            let location = if row.repository_id == repo.repo.id {
                repo.repo.storage_location()
            } else {
                match state
                    .create_repository_service()
                    .get_by_id(row.repository_id)
                    .await
                {
                    Ok(r) => r.storage_location(),
                    Err(_) => return text(StatusCode::NOT_FOUND, IMAGE_NOT_FOUND),
                }
            };
            let bytes = match state.storage_for_repo(&location) {
                Ok(s) => s.get_stream(&key).await,
                Err(e) => Err(e),
            };
            match bytes {
                Ok(b) => (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "application/octet-stream")],
                    Body::from_stream(b),
                )
                    .into_response(),
                Err(e) => {
                    tracing::warn!(error = %e, "nexus docker v1: layer unreadable");
                    text(StatusCode::NOT_FOUND, IMAGE_NOT_FOUND)
                }
            }
        }
        Step::Checksum => json_response(StatusCode::OK, &json!(row.checksum)),
    }
}

/// `[id, parent, grandparent, ...]` (stops at an unknown or repeated id).
async fn ancestry(
    db: &StorePool,
    ids: &[Uuid],
    i: &str,
    mut parent: Option<String>,
) -> Result<Vec<String>, arsenal_store::Error> {
    let mut list = vec![i.to_string()];
    while let Some(p) = parent.take() {
        if list.contains(&p) || list.len() > 256 {
            break;
        }
        list.push(p.clone());
        parent = image(db, ids, &p).await?.and_then(|r| r.parent);
    }
    Ok(list)
}

/// The `parent` of a v1 image json, if any.
pub fn parent_of(json: &Value) -> Option<String> {
    json.get("parent")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
}

async fn put_image(
    state: &SharedState,
    repo: &Resolved,
    i: &str,
    step: Step,
    checksum: Option<String>,
    body: Body,
) -> Response {
    if !valid_id(i) {
        return text(StatusCode::NOT_FOUND, INVALID_IMAGE_ID);
    }
    let db = &state.db;
    let rid = repo.repo.id;
    if step == Step::Json {
        let body = small_body(body).await;
        let Ok(doc) = serde_json::from_slice::<Value>(&body) else {
            return text(StatusCode::BAD_REQUEST, INVALID_DATA);
        };
        if !doc.is_object() {
            return text(StatusCode::BAD_REQUEST, INVALID_DATA);
        }
        let res = arsenal_store::query(
            "INSERT INTO nexus_docker_v1_images (repository_id, image_id, json, parent) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (repository_id, image_id) DO UPDATE \
             SET json = $3, parent = $4, payload_checksum = NULL, checksum = NULL",
        )
        .bind(rid)
        .bind(i)
        .bind(String::from_utf8_lossy(&body).into_owned())
        .bind(parent_of(&doc))
        .execute(db)
        .await;
        return match res {
            Ok(_) => ok_empty(),
            Err(e) => db_failure(e),
        };
    }
    let row = match image(db, &[rid], i).await {
        Ok(Some(r)) => r,
        Ok(None) => return text(StatusCode::NOT_FOUND, IMAGE_NOT_FOUND),
        Err(e) => return db_failure(e),
    };
    match step {
        Step::Layer => {
            let key = format!("nexus-docker-v1/{i}/layer");
            let hasher = std::sync::Arc::new(std::sync::Mutex::new(payload_hasher(&row.json)));
            let fed = hasher.clone();
            let stream = body.into_data_stream().map(move |chunk| {
                let chunk = chunk.map_err(|e| crate::error::AppError::Storage(e.to_string()))?;
                if let Ok(mut h) = fed.lock() {
                    h.update(&chunk);
                }
                Ok(chunk)
            });
            let stored = match state.storage_for_repo(&repo.repo.storage_location()) {
                Ok(s) => s.put_stream(&key, Box::pin(stream)).await,
                Err(e) => Err(e),
            };
            let size = match stored {
                Ok(r) => r.bytes_written as i64,
                Err(e) => {
                    tracing::warn!(error = %e, "nexus docker v1: layer not stored");
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
            };
            let payload = match hasher.lock() {
                Ok(h) => format!("sha256:{}", hex::encode(h.clone().finalize())),
                Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            };
            let res = arsenal_store::query(
                "UPDATE nexus_docker_v1_images SET layer_key = $3, layer_size = $4, \
                 payload_checksum = $5, checksum = NULL \
                 WHERE repository_id = $1 AND image_id = $2",
            )
            .bind(rid)
            .bind(i)
            .bind(&key)
            .bind(size)
            .bind(&payload)
            .execute(db)
            .await;
            match res {
                Ok(_) => ok_empty(),
                Err(e) => db_failure(e),
            }
        }
        Step::Checksum => {
            let Some(expected) = row.payload_checksum else {
                return text(StatusCode::NOT_FOUND, IMAGE_NOT_FOUND);
            };
            if checksum.as_deref() != Some(expected.as_str()) {
                return text(StatusCode::BAD_REQUEST, CHECKSUM_MISMATCH);
            }
            let res = arsenal_store::query(
                "UPDATE nexus_docker_v1_images SET checksum = payload_checksum \
                 WHERE repository_id = $1 AND image_id = $2",
            )
            .bind(rid)
            .bind(i)
            .execute(db)
            .await;
            match res {
                Ok(_) => ok_empty(),
                Err(e) => db_failure(e),
            }
        }
        _ => NexusError::html(StatusCode::NOT_FOUND).into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn nm(ns: &str, n: &str) -> Name {
        Name {
            namespace: ns.into(),
            name: n.into(),
        }
    }

    #[test]
    fn parses_v1_paths() {
        assert_eq!(parse("/v1/_ping"), Op::Ping);
        assert_eq!(parse("/v1/search"), Op::Search);
        assert_eq!(parse("/v1/users"), Op::Users);
        assert_eq!(parse("/v1/users/"), Op::Users);
        assert_eq!(parse("/v1/users/bob/"), Op::Users);
        assert_eq!(
            parse("/v1/repositories/img/tags"),
            Op::Tags(nm("library", "img"))
        );
        assert_eq!(
            parse("/v1/repositories/library/img/tags/1.0"),
            Op::Tag(nm("library", "img"), "1.0".into())
        );
        assert_eq!(
            parse("/v1/repositories/ns/v1img/"),
            Op::Repository(nm("ns", "v1img"))
        );
        assert_eq!(
            parse("/v1/repositories/v1plain/"),
            Op::Repository(nm("library", "v1plain"))
        );
        assert_eq!(
            parse("/v1/repositories/v1img/images"),
            Op::Images(nm("library", "v1img"))
        );
        assert_eq!(
            parse("/v1/images/abc/json"),
            Op::Image("abc".into(), Step::Json)
        );
        assert_eq!(
            parse("/v1/images/abc/ancestry"),
            Op::Image("abc".into(), Step::Ancestry)
        );
        assert_eq!(parse("/v1/images/abc/other"), Op::Other);
        assert_eq!(parse("/v1/images/abc"), Op::Other);
        assert_eq!(parse("/v1/repositories/a/b/c/"), Op::Other);
        assert_eq!(parse("/v1/nope"), Op::Other);
    }

    #[test]
    fn v1_tree() {
        assert!(is_v1("/v1/_ping"));
        assert!(is_v1("/v1"));
        assert!(!is_v1("/v2/"));
        assert!(!is_v1("/v10/x"));
    }

    #[test]
    fn image_ids() {
        assert!(valid_id(&"a".repeat(64)));
        assert!(!valid_id("abc"));
        assert!(!valid_id(&"A".repeat(64)));
        assert!(!valid_id(&"g".repeat(64)));
    }

    #[test]
    fn host_and_names() {
        assert_eq!(host_of("http://localhost:8180"), "localhost:8180");
        assert_eq!(host_of("https://h.example/x"), "h.example");
        assert_eq!(host_of("h:1"), "h:1");
    }

    #[test]
    fn search_doc_shape() {
        let d = search_document("img", "h:1", &["img:1.0".to_string()]);
        assert_eq!(d["num_results"], 1);
        assert_eq!(d["num_pages"], 1);
        assert_eq!(d["page"], 1);
        assert_eq!(d["page_size"], 25);
        assert_eq!(d["query"], "img");
        assert_eq!(d["results"][0]["name"], "h:1/img:1.0");
    }

    #[test]
    fn checksum_payload() {
        let c = payload_checksum("{}", b"x");
        let mut h = Sha256::new();
        h.update(b"{}\nx");
        assert_eq!(c, format!("sha256:{}", hex::encode(h.finalize())));
    }

    #[test]
    fn tag_bodies() {
        let st = |b: &[u8]| tag_body(b).err().map(|r| r.status());
        assert_eq!(st(b"[]"), Some(StatusCode::BAD_REQUEST));
        assert_eq!(st(b"not json"), Some(StatusCode::BAD_REQUEST));
        assert_eq!(st(b"\"nonsense\""), Some(StatusCode::NOT_FOUND));
        let id = "b".repeat(64);
        assert_eq!(tag_body(format!("\"{id}\"").as_bytes()).ok(), Some(id));
    }

    #[test]
    fn parents_and_queries() {
        assert_eq!(parent_of(&json!({"parent": "p"})), Some("p".into()));
        assert_eq!(parent_of(&json!({"parent": ""})), None);
        assert_eq!(parent_of(&json!({})), None);
        assert_eq!(query_param(Some("q=img&n=2"), "q"), "img");
        assert_eq!(query_param(Some("q=a+b"), "q"), "a b");
        assert_eq!(query_param(None, "q"), "");
    }
}
