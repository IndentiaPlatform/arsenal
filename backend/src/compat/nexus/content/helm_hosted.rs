//! Helm under `/repository/<r>/` as Nexus serves it (N6.5,
//! REQ-NEXUS-FMT-A-066..070): the parts the native ChartMuseum routes do not
//! answer the Nexus way.
//!
//! - Upload: `PUT /<anything>` with the chart as the body, and the multipart
//!   `POST /api/charts` (field `chart`, optional `prov`). The stored file
//!   name comes from `Chart.yaml` (`<name>-<version>.tgz`), the write policy
//!   is judged there, then the native upload stores it. `PUT` answers `200`,
//!   `POST` `201`, both without a body; a `POST` that is not a form is
//!   `400 Unable to parse form content`.
//! - `PUT /<chart>.tgz.prov` stores a provenance file on its own, next to
//!   its chart (the native route only takes it with the chart).
//! - `DELETE /<file>` soft-deletes that one asset: `200` empty, `404` unknown.
//! - `index.yaml` of a hosted repository is rendered from the artifact rows
//!   (Chart.yaml as recorded at upload, digest, upload time, bare file url);
//!   a group merges its members' entries (hosted from their rows, the others
//!   from their native index) and serves a member's chart from that member.
//! - The asset model: assets at the repository root, `helm` attributes from
//!   Chart.yaml, `application/x-tgz` charts and `text/plain` provenance.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use sha1::Digest;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};
use crate::formats::helm::{ChartYaml, HelmHandler, HelmIndex, IndexEntry};

use super::assets::AssetRow;

/// The largest chart (or provenance) held in memory to read its Chart.yaml.
const MAX_UPLOAD: usize = 256 << 20;
/// Nexus's text for a `POST` that is not a multipart form.
pub const NOT_A_FORM: &str = "Unable to parse form content";
/// The `index.yaml` type Nexus sends.
pub const INDEX_TYPE: &str = "text/x-yaml;charset=utf-8";
/// A chart archive as Nexus serves it.
pub const CHART_TYPE: &str = "application/x-tgz";
/// A provenance file as Nexus serves it.
pub const PROV_TYPE: &str = "text/plain";
/// The native type of a stored provenance file.
const NATIVE_PROV_TYPE: &str = "application/pgp-signature";
const PROV: &str = ".prov";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
}

/// Answers what the Nexus layer answers itself; gives the request back for
/// the native route otherwise.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let head = *method == Method::HEAD;
    match (ctx.repo.kind, method.clone()) {
        (NexusType::Hosted, Method::PUT) => Ok(put(ctx, path, request).await),
        (NexusType::Hosted, Method::POST) => Ok(post(ctx, request).await),
        (NexusType::Hosted, Method::DELETE) => Ok(delete(ctx, path).await),
        (NexusType::Hosted | NexusType::Group, Method::GET | Method::HEAD)
            if super::helm::is_index(path) =>
        {
            let entries = match ctx.repo.kind {
                NexusType::Group => group_entries(ctx, request).await,
                _ => hosted_entries(&ctx.state.db, ctx.repo.repo.id).await,
            };
            Ok(match entries {
                Ok(e) => index_response(&e, Utc::now(), head),
                Err(resp) => resp,
            })
        }
        (NexusType::Group, Method::GET | Method::HEAD) if is_asset_file(path) => {
            group_file(ctx, path, request).await
        }
        _ => Err(Box::new(request)),
    }
}

/// Whether `path` names a chart or provenance file at the repository root.
pub fn is_asset_file(path: &str) -> bool {
    super::helm::is_chart(path) || path.strip_suffix(PROV).is_some_and(super::helm::is_chart)
}

fn empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(0));
    resp
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

fn not_found() -> Response {
    NexusError::html(StatusCode::NOT_FOUND).into_response()
}

async fn read_body(body: Body) -> Result<Bytes, Response> {
    // A chart is read whole to see its Chart.yaml before the native upload.
    #[allow(clippy::disallowed_methods)]
    let read = axum::body::to_bytes(body, MAX_UPLOAD).await;
    read.map_err(|_| {
        NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large").into_response()
    })
}

/// The Chart.yaml of a chart archive, `None` when the bytes are no chart.
pub fn chart_of(bytes: &[u8]) -> Option<ChartYaml> {
    HelmHandler::extract_chart_yaml(bytes)
        .ok()
        .filter(|c| !c.name.is_empty() && !c.version.is_empty())
}

/// The file name a chart is stored under.
pub fn chart_file(chart: &ChartYaml) -> String {
    format!("{}-{}.tgz", chart.name, chart.version)
}

/// Where a chart file sits natively: `<name>/<version>/<file>`.
fn native_path(name: &str, version: &str, file: &str) -> String {
    format!("{name}/{version}/{file}")
}

/// Why an upload of `file` may not go on (write policy), as `(status, text)`.
async fn policy_refusal(
    ctx: &Ctx<'_>,
    native: &str,
    file: &str,
) -> Result<Option<Response>, Response> {
    let current = super::policy::current(&ctx.state.db, ctx.repo.repo.id, native)
        .await
        .map_err(db_error)?;
    let refusal = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "helm",
        &ctx.repo.repo.key,
        file,
        current.is_some(),
    );
    if refusal.is_none() && current.is_some() {
        // ALLOW: the stored copy makes way for the new one.
        drop_existing(ctx, native).await?;
    }
    Ok(refusal)
}

/// Soft-deletes the live rows at the native `path`.
async fn drop_existing(ctx: &Ctx<'_>, path: &str) -> Result<(), Response> {
    let ids: Vec<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND path IN ($2, '/' || $2)",
    )
    .bind(ctx.repo.repo.id)
    .bind(path)
    .fetch_all(&ctx.state.db)
    .await
    .map_err(db_error)?;
    delete_ids(ctx, &ids).await
}

async fn delete_ids(ctx: &Ctx<'_>, ids: &[Uuid]) -> Result<(), Response> {
    if ids.is_empty() {
        return Ok(());
    }
    let Some(user) = ctx.principal.user() else {
        return Err(NexusError::html(StatusCode::UNAUTHORIZED).into_response());
    };
    super::assets::delete_rows(ctx.state, ctx.repo, &NexusUser(user.clone()), ids).await
}

/// The multipart body the native upload takes: `chart` and maybe `prov`.
fn form(boundary: &str, chart: &(String, Bytes), prov: Option<&(String, Bytes)>) -> Bytes {
    let mut out = Vec::new();
    for (field, (file, bytes)) in std::iter::once(("chart", chart)).chain(prov.map(|p| ("prov", p)))
    {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{}\"\r\n\
                 Content-Type: application/octet-stream\r\n\r\n",
                file.replace(['"', '\r', '\n'], "_")
            )
            .as_bytes(),
        );
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Bytes::from(out)
}

/// Sends `chart` (and `prov`) to the native upload; `Ok` when stored.
async fn native_upload(
    ctx: &Ctx<'_>,
    parts: &axum::http::request::Parts,
    chart: &(String, Bytes),
    prov: Option<&(String, Bytes)>,
) -> Result<(), Response> {
    let boundary = format!("nexus-helm-{}", Uuid::new_v4().simple());
    let body = form(&boundary, chart, prov);
    let uri = format!(
        "/helm/{}/api/charts",
        urlencoding::encode(&ctx.repo.repo.key)
    );
    let mut req = super::npm::request_like(parts, Method::POST, &uri, body)?;
    let ct = format!("multipart/form-data; boundary={boundary}");
    if let Ok(v) = HeaderValue::from_str(&ct) {
        req.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    let resp = match ctx.native.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(translate_native(resp))
    }
}

/// A native refusal in Nexus terms: client errors become a `400` text.
fn translate_native(resp: Response) -> Response {
    match resp.status() {
        s if s.is_server_error() => {
            NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response()
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => resp,
        StatusCode::CONFLICT => {
            NexusError::plain(StatusCode::BAD_REQUEST, "Chart already exists").into_response()
        }
        _ => NexusError::plain(StatusCode::BAD_REQUEST, "Invalid chart package").into_response(),
    }
}

fn invalid_chart() -> Response {
    NexusError::plain(StatusCode::BAD_REQUEST, "Invalid chart package").into_response()
}

/// `PUT /<anything>`: the body is the chart (or, for `.prov`, a provenance).
async fn put(ctx: &Ctx<'_>, path: &str, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = match read_body(body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let file = path.trim_start_matches('/');
    if let Some(chart_name) = file.strip_suffix(PROV) {
        return put_prov(ctx, chart_name, body).await;
    }
    let Some(chart) = chart_of(&body) else {
        return invalid_chart();
    };
    let file = chart_file(&chart);
    let native = native_path(&chart.name, &chart.version, &file);
    match policy_refusal(ctx, &native, &file).await {
        Ok(Some(refusal)) => return refusal,
        Ok(None) => {}
        Err(resp) => return resp,
    }
    match native_upload(ctx, &parts, &(file, body), None).await {
        Ok(()) => empty(StatusCode::OK),
        Err(resp) => resp,
    }
}

/// A provenance file stored on its own next to its chart.
async fn put_prov(ctx: &Ctx<'_>, chart_name: &str, body: Bytes) -> Response {
    let Some((name, version)) = super::helm::chart_coordinate(&format!("/{chart_name}")) else {
        return invalid_chart();
    };
    let Some(user) = ctx.principal.user() else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let file = format!("{chart_name}{PROV}");
    let native = native_path(&name, &version, &file);
    if crate::services::upload_service::validate_artifact_path(&native).is_err() {
        return invalid_chart();
    }
    match policy_refusal(ctx, &native, &file).await {
        Ok(Some(refusal)) => return refusal,
        Ok(None) => {}
        Err(resp) => return resp,
    }
    let repo = &ctx.repo.repo;
    let key = crate::storage::StorageKeyScheme::from_env().write_key(
        &repo.storage_backend,
        "helm",
        repo.id,
        &native,
    );
    let stored = match ctx.state.storage_for_repo(&repo.storage_location()) {
        Ok(s) => s.put(&key, body.clone()).await,
        Err(e) => Err(e),
    };
    if let Err(e) = stored {
        return NexusError::from(e).into_response();
    }
    let sha256 = hex::encode(sha2::Sha256::digest(&body));
    let inserted = crate::api::handlers::proxy_helpers::insert_artifact(
        &ctx.state.db,
        crate::api::handlers::proxy_helpers::NewArtifact {
            repository_id: repo.id,
            path: &native,
            name: &name,
            version: &version,
            size_bytes: body.len() as i64,
            checksum_sha256: &sha256,
            content_type: NATIVE_PROV_TYPE,
            storage_key: &key,
            uploaded_by: user.user_id,
        },
    )
    .await;
    let id = match inserted {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    crate::api::handlers::proxy_helpers::record_artifact_metadata(
        &ctx.state.db,
        id,
        repo.id,
        "helm",
        &json!({
            "name": name,
            "version": version,
            "provenance": true,
            "chart_filename": chart_name,
        }),
    )
    .await;
    empty(StatusCode::OK)
}

/// The `chart` and `prov` parts of a multipart form.
async fn read_form(content_type: &str, body: Bytes) -> Option<HashMap<String, (String, Bytes)>> {
    let boundary = multer::parse_boundary(content_type).ok()?;
    let stream = futures::stream::once(async move { Ok::<_, std::io::Error>(body) });
    let mut mp = multer::Multipart::new(stream, boundary);
    let mut out = HashMap::new();
    loop {
        match mp.next_field().await {
            Ok(Some(field)) => {
                let name = field.name().unwrap_or("").to_string();
                let file = field.file_name().unwrap_or("").to_string();
                let bytes = field.bytes().await.ok()?;
                out.entry(name).or_insert((file, bytes));
            }
            Ok(None) => return Some(out),
            Err(_) => return None,
        }
    }
}

/// `POST /api/charts` (or any path): a multipart chart upload.
async fn post(ctx: &Ctx<'_>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bad_form = || NexusError::plain(StatusCode::BAD_REQUEST, NOT_A_FORM).into_response();
    if !content_type
        .to_ascii_lowercase()
        .starts_with("multipart/form-data")
    {
        return bad_form();
    }
    let body = match read_body(body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some(mut fields) = read_form(&content_type, body).await else {
        return bad_form();
    };
    let Some((_, bytes)) = fields.remove("chart") else {
        return bad_form();
    };
    let Some(chart) = chart_of(&bytes) else {
        return invalid_chart();
    };
    let file = chart_file(&chart);
    let native = native_path(&chart.name, &chart.version, &file);
    match policy_refusal(ctx, &native, &file).await {
        Ok(Some(refusal)) => return as_json_error(refusal).await,
        Ok(None) => {}
        Err(resp) => return resp,
    }
    let prov = fields
        .remove("prov")
        .map(|(_, b)| (format!("{file}{PROV}"), b));
    match native_upload(ctx, &parts, &(file, bytes), prov.as_ref()).await {
        Ok(()) => empty(StatusCode::CREATED),
        Err(resp) => resp,
    }
}

/// The ChartMuseum form of a refusal: `{"error": <text>}`.
async fn as_json_error(refusal: Response) -> Response {
    let status = refusal.status();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a refusal text, capped at 64 KiB (#1608)
    let text = axum::body::to_bytes(refusal.into_body(), 64 << 10)
        .await
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let mut resp = axum::Json(json!({ "error": text })).into_response();
    *resp.status_mut() = status;
    resp
}

/// The live rows of `repository_id` whose file name is `file`.
async fn rows_named(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    file: &str,
) -> Result<Vec<(Uuid, String)>, arsenal_store::Error> {
    arsenal_store::query_as(
        "SELECT id, path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND (ltrim(path, '/') = $2 OR right(path, length($2) + 1) = '/' || $2)",
    )
    .bind(repository_id)
    .bind(file)
    .fetch_all(db)
    .await
}

/// `DELETE /<file>`: that one asset.
async fn delete(ctx: &Ctx<'_>, path: &str) -> Response {
    let file = path.trim_start_matches('/');
    if file.is_empty() || file.contains('/') {
        return not_found();
    }
    let ids: Vec<Uuid> = match rows_named(&ctx.state.db, ctx.repo.repo.id, file).await {
        Ok(rows) => rows.into_iter().map(|(id, _)| id).collect(),
        Err(e) => return db_error(e),
    };
    if ids.is_empty() {
        return not_found();
    }
    match delete_ids(ctx, &ids).await {
        Ok(()) => empty(StatusCode::OK),
        Err(resp) => resp,
    }
}

/// One live chart row of a hosted repository.
#[derive(Debug, arsenal_store::FromRow)]
struct ChartRow {
    path: String,
    checksum_sha256: String,
    created_at: DateTime<Utc>,
    metadata: Option<Value>,
}

/// The index entries of the hosted repository `repository_id`.
async fn hosted_entries(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
) -> Result<Vec<IndexEntry>, Response> {
    let rows: Vec<ChartRow> = arsenal_store::query_as(
        "SELECT a.path, a.checksum_sha256, a.created_at, m.metadata \
           FROM artifacts a LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
          WHERE a.repository_id = $1 AND a.is_deleted = false AND a.path LIKE '%.tgz' \
          ORDER BY a.created_at, a.path",
    )
    .bind(repository_id)
    .fetch_all(db)
    .await
    .map_err(db_error)?;
    Ok(rows.into_iter().filter_map(entry_of_row).collect())
}

fn entry_of_row(row: ChartRow) -> Option<IndexEntry> {
    let file = row.path.rsplit('/').next()?.to_string();
    let chart = row
        .metadata
        .as_ref()
        .and_then(|m| m.get("chart"))
        .and_then(|c| serde_json::from_value::<ChartYaml>(c.clone()).ok())
        .or_else(|| {
            let (name, version) = super::helm::chart_coordinate(&format!("/{file}"))?;
            serde_json::from_value(json!({"name": name, "version": version})).ok()
        })?;
    Some(IndexEntry {
        chart,
        urls: vec![file],
        created: index_time(&row.created_at),
        digest: row.checksum_sha256.trim().to_lowercase(),
    })
}

/// Helm's timestamp form, `2026-11-26T10:00:00.123Z`.
pub fn index_time(at: &DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// The members of the group `repo` that resolve, in member order.
async fn members(state: &SharedState, repo: &Resolved) -> Vec<Resolved> {
    let mut out = Vec::new();
    for name in repo.members() {
        if let Ok(Some(m)) = handlers::find(state, name).await {
            out.push(m);
        }
    }
    out
}

/// The native (Nexus-rewritten) index of the non-hosted member `m`.
async fn member_index(
    native: &axum::Router,
    parts: &axum::http::request::Parts,
    m: &str,
) -> Option<Vec<IndexEntry>> {
    let uri = format!("/helm/{}/index.yaml", urlencoding::encode(m));
    let mut req = super::npm::request_like(parts, Method::GET, &uri, Bytes::new()).ok()?;
    req.headers_mut().remove(header::ACCEPT_ENCODING);
    let resp = match native.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    if resp.status() != StatusCode::OK || resp.headers().contains_key(header::CONTENT_ENCODING) {
        return None;
    }
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a member's index.yaml the native handler rendered, capped at 64 MiB (#1608)
    let bytes = axum::body::to_bytes(resp.into_body(), 64 << 20)
        .await
        .ok()?;
    let doc = super::helm::rewrite_index(&String::from_utf8_lossy(&bytes));
    let index: HelmIndex = serde_yaml::from_str(&doc).ok()?;
    let mut names: Vec<_> = index.entries.into_iter().collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    Some(names.into_iter().flat_map(|(_, v)| v).collect())
}

/// The members' entries, the first member's entry winning per version.
async fn group_entries(ctx: &Ctx<'_>, request: Request) -> Result<Vec<IndexEntry>, Response> {
    let (parts, _) = request.into_parts();
    let mut lists = Vec::new();
    for m in members(ctx.state, ctx.repo).await {
        if m.format != "helm" {
            continue;
        }
        if m.kind == NexusType::Hosted {
            lists.push(hosted_entries(&ctx.state.db, m.repo.id).await?);
        } else if let Some(e) = member_index(ctx.native, &parts, &m.repo.key).await {
            lists.push(e);
        }
    }
    Ok(merge(lists))
}

/// Entries of several indexes, the first one per `(name, version)` kept.
pub fn merge(lists: Vec<Vec<IndexEntry>>) -> Vec<IndexEntry> {
    let mut seen = HashSet::new();
    lists
        .into_iter()
        .flatten()
        .filter(|e| seen.insert((e.chart.name.clone(), e.chart.version.clone())))
        .collect()
}

/// A group read of a chart or provenance: served by the first hosted member
/// holding it, the native group route otherwise.
async fn group_file(ctx: &Ctx<'_>, path: &str, request: Request) -> Result<Response, Box<Request>> {
    let file = path.trim_start_matches('/');
    for m in members(ctx.state, ctx.repo).await {
        if m.kind != NexusType::Hosted || m.format != "helm" {
            continue;
        }
        match rows_named(&ctx.state.db, m.repo.id, file).await {
            Ok(rows) if !rows.is_empty() => {}
            Ok(_) => continue,
            Err(e) => return Ok(db_error(e)),
        }
        let (parts, _) = request.into_parts();
        let uri = format!(
            "/helm/{}/charts/{}",
            urlencoding::encode(&m.repo.key),
            urlencoding::encode(file)
        );
        let req = match super::npm::request_like(&parts, parts.method.clone(), &uri, Bytes::new()) {
            Ok(r) => r,
            Err(resp) => return Ok(resp),
        };
        let resp = match ctx.native.clone().oneshot(req).await {
            Ok(r) => r,
            Err(never) => match never {},
        };
        return Ok(file_type(path, resp));
    }
    Err(Box::new(request))
}

/// A chart or provenance answer with the type Nexus gives it.
pub fn file_type(path: &str, mut resp: Response) -> Response {
    if resp.status() != StatusCode::OK {
        return resp;
    }
    let ct = if path.ends_with(PROV) {
        PROV_TYPE
    } else if path.ends_with(".tgz") {
        CHART_TYPE
    } else {
        return resp;
    };
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    resp
}

/// The rendered `index.yaml` answer.
fn index_response(entries: &[IndexEntry], now: DateTime<Utc>, head: bool) -> Response {
    let body = render_index(entries, &index_time(&now));
    let etag = format!("\"{}\"", hex::encode(sha1::Sha1::digest(body.as_bytes())));
    let len = body.len();
    let mut resp = if head {
        Response::new(Body::empty())
    } else {
        Response::new(Body::from(body))
    };
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(INDEX_TYPE));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    resp
}

/// The document of `entries`: `apiVersion`, `entries` by chart name (each
/// version an item starting with its `name`), `generated`.
pub fn render_index(entries: &[IndexEntry], generated: &str) -> String {
    let mut by_name: BTreeMap<&str, Vec<&IndexEntry>> = BTreeMap::new();
    for e in entries {
        by_name.entry(e.chart.name.as_str()).or_default().push(e);
    }
    let mut out = String::from("apiVersion: v1\n");
    if by_name.is_empty() {
        out.push_str("entries: {}\n");
    } else {
        out.push_str("entries:\n");
        for (name, list) in by_name {
            out.push_str(&format!("  {}:\n", scalar(name)));
            for e in list {
                render_entry(&mut out, e);
            }
        }
    }
    out.push_str(&format!("generated: {generated}\n"));
    out
}

/// The fields of one entry, `name` first, the others sorted.
fn entry_fields(e: &IndexEntry) -> Map<String, Value> {
    let mut m = match serde_json::to_value(&e.chart) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    m.insert("urls".into(), json!(e.urls));
    if !e.created.is_empty() {
        m.insert("created".into(), json!(e.created));
    }
    if !e.digest.is_empty() {
        m.insert("digest".into(), json!(e.digest));
    }
    m.retain(|_, v| !v.is_null());
    m
}

fn render_entry(out: &mut String, e: &IndexEntry) {
    let mut fields = entry_fields(e);
    let name = fields.remove("name").unwrap_or(Value::Null);
    out.push_str(&format!("  - name: {}\n", value_scalar("name", &name)));
    let mut keys: Vec<_> = fields.keys().cloned().collect();
    keys.sort();
    for k in keys {
        render_field(out, 4, &k, &fields[&k]);
    }
}

fn render_field(out: &mut String, indent: usize, key: &str, v: &Value) {
    let pad = " ".repeat(indent);
    match v {
        Value::Object(m) if m.is_empty() => out.push_str(&format!("{pad}{key}: {{}}\n")),
        Value::Array(a) if a.is_empty() => out.push_str(&format!("{pad}{key}: []\n")),
        Value::Object(m) => {
            out.push_str(&format!("{pad}{key}:\n"));
            for (k, v) in m {
                render_field(out, indent + 2, k, v);
            }
        }
        Value::Array(a) => {
            out.push_str(&format!("{pad}{key}:\n"));
            for item in a {
                render_item(out, indent, item);
            }
        }
        _ => out.push_str(&format!("{pad}{key}: {}\n", value_scalar(key, v))),
    }
}

fn render_item(out: &mut String, indent: usize, item: &Value) {
    let pad = " ".repeat(indent);
    match item {
        Value::Object(m) if !m.is_empty() => {
            let mut first = true;
            for (k, v) in m {
                let mut sub = String::new();
                render_field(&mut sub, indent + 2, k, v);
                if first {
                    // `- ` takes the place of the first field's indent.
                    out.push_str(&format!("{pad}- {}", &sub[indent + 2..]));
                    first = false;
                } else {
                    out.push_str(&sub);
                }
            }
        }
        Value::Object(_) | Value::Array(_) => out.push_str(&format!("{pad}- {item}\n")),
        _ => out.push_str(&format!("{pad}- {}\n", value_scalar("", item))),
    }
}

/// A scalar field value: `appVersion` and `digest` always quoted, like Helm.
fn value_scalar(key: &str, v: &Value) -> String {
    match v {
        Value::String(s) if matches!(key, "appVersion" | "digest") => quoted(s),
        Value::String(s) => scalar(s),
        other => other.to_string(),
    }
}

fn quoted(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

/// `s` as a plain YAML scalar when it reads back as the same string, quoted
/// otherwise.
pub fn scalar(s: &str) -> String {
    let plain_chars = s
        .chars()
        .all(|c| c.is_alphanumeric() || " ._-+/():".contains(c));
    let first_ok = s
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '/' || c == '.');
    let reserved = matches!(
        s.to_ascii_lowercase().as_str(),
        "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "y" | "n"
    );
    let numeric = s.parse::<f64>().is_ok() || s.starts_with("0x") || s.starts_with("0o");
    let plain = plain_chars
        && first_ok
        && !reserved
        && !numeric
        && !s.ends_with(' ')
        && !s.ends_with(':')
        && !s.contains(": ");
    if plain {
        s.to_string()
    } else {
        quoted(s)
    }
}

/// The helm assets of a repository in Nexus form: at the repository root,
/// `helm` attributes from Chart.yaml, Nexus content types.
pub(crate) async fn asset_rows(
    db: &arsenal_store::StorePool,
    mut rows: Vec<AssetRow>,
) -> Vec<AssetRow> {
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let metadata: HashMap<Uuid, Value> = if ids.is_empty() {
        HashMap::new()
    } else {
        arsenal_store::query_as::<_, (Uuid, Value)>(
            "SELECT artifact_id, metadata FROM artifact_metadata WHERE artifact_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(db)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect()
    };
    for row in rows.iter_mut() {
        nexus_asset(row, metadata.get(&row.id));
    }
    rows
}

/// One helm asset row in Nexus form.
pub fn nexus_asset(row: &mut AssetRow, metadata: Option<&Value>) {
    let file = row.path.rsplit('/').next().unwrap_or("").to_string();
    if !is_asset_file(&format!("/{file}")) {
        return;
    }
    row.path = file.clone();
    let prov = file.ends_with(PROV);
    row.content_type = if prov { PROV_TYPE } else { CHART_TYPE }.to_string();
    row.attributes = Some(helm_attributes(row, metadata, prov));
}

/// `helm:{name, version, ...}`: a chart's Chart.yaml fields, a provenance
/// file's coordinate.
pub fn helm_attributes(row: &AssetRow, metadata: Option<&Value>, prov: bool) -> Value {
    let mut out = Map::new();
    out.insert("name".into(), json!(row.name));
    out.insert(
        "version".into(),
        json!(row.version.clone().unwrap_or_default()),
    );
    if !prov {
        if let Some(chart) = metadata.and_then(|m| m.get("chart")) {
            for k in ["description", "appVersion", "keywords"] {
                if let Some(v) = chart.get(k).filter(|v| !v.is_null()) {
                    out.insert(k.into(), v.clone());
                }
            }
        }
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, version: &str) -> IndexEntry {
        IndexEntry {
            chart: serde_json::from_value(json!({
                "apiVersion": "v2", "name": name, "version": version, "appVersion": "1.0",
                "description": "ep demo chart", "keywords": ["ep"], "type": "application"
            }))
            .unwrap(),
            urls: vec![format!("{name}-{version}.tgz")],
            created: "2026-11-26T10:00:00.123Z".into(),
            digest: "abc".into(),
        }
    }

    #[test]
    fn the_index_is_rendered_in_the_helm_layout() {
        let doc = render_index(
            &[
                entry("epchart", "0.1.0"),
                entry("other", "1.2.3"),
                entry("epchart", "0.2.0"),
            ],
            "2026-11-26T10:00:01.000Z",
        );
        assert!(doc.starts_with("apiVersion: v1\nentries:\n  epchart:\n  - name: epchart\n"));
        assert!(doc.contains(
            "    apiVersion: v2\n    appVersion: \"1.0\"\n    created: 2026-11-26T10:00:00.123Z\n    \
             description: ep demo chart\n    digest: \"abc\"\n    keywords:\n    - ep\n    \
             type: application\n    urls:\n    - epchart-0.1.0.tgz\n    version: 0.1.0\n"
        ));
        assert!(doc.contains("  other:\n  - name: other\n"));
        assert!(doc.ends_with("generated: 2026-11-26T10:00:01.000Z\n"));
        let parsed: HelmIndex = serde_yaml::from_str(&doc).unwrap();
        assert_eq!(parsed.entries["epchart"].len(), 2);
        assert_eq!(
            parsed.entries["other"][0].chart.app_version.as_deref(),
            Some("1.0")
        );
        assert_eq!(
            render_index(&[], "g"),
            "apiVersion: v1\nentries: {}\ngenerated: g\n"
        );
    }

    #[test]
    fn nested_values_round_trip() {
        let mut e = entry("a", "1.0.0");
        e.chart = serde_json::from_value(json!({
            "name": "a", "version": "1.0.0",
            "maintainers": [{"name": "x: y", "email": "e@x"}],
            "annotations": {"k": "true"}
        }))
        .unwrap();
        let doc = render_index(&[e], "g");
        let parsed: HelmIndex = serde_yaml::from_str(&doc).unwrap();
        let back = &parsed.entries["a"][0];
        assert_eq!(back.chart.version, "1.0.0");
        assert_eq!(back.chart.annotations.as_ref().unwrap()["k"], "true");
        assert_eq!(back.urls, vec!["a-1.0.0.tgz".to_string()]);
    }

    #[test]
    fn scalars_are_quoted_only_when_needed() {
        assert_eq!(scalar("0.1.0"), "0.1.0");
        assert_eq!(scalar("ep demo chart"), "ep demo chart");
        assert_eq!(scalar("1.0"), "\"1.0\"");
        assert_eq!(scalar("true"), "\"true\"");
        assert_eq!(scalar("a: b"), "\"a: b\"");
        assert_eq!(scalar("#x"), "\"#x\"");
        assert_eq!(scalar(""), "\"\"");
        assert_eq!(value_scalar("digest", &json!("abc")), "\"abc\"");
        assert_eq!(value_scalar("deprecated", &json!(true)), "true");
    }

    #[test]
    fn merging_keeps_the_first_member_per_version() {
        let mut first = entry("a", "1.0.0");
        first.digest = "first".into();
        let merged = merge(vec![
            vec![first, entry("a", "2.0.0")],
            vec![entry("a", "1.0.0"), entry("b", "1.0.0")],
        ]);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].digest, "first");
    }

    #[test]
    fn chart_and_provenance_files_at_the_root() {
        assert!(is_asset_file("/a-1.0.0.tgz"));
        assert!(is_asset_file("/a-1.0.0.tgz.prov"));
        assert!(!is_asset_file("/index.yaml"));
        assert!(!is_asset_file("/x/a-1.0.0.tgz"));
    }

    #[test]
    fn a_non_chart_has_no_chart_yaml() {
        assert!(chart_of(b"not a chart").is_none());
    }

    #[test]
    fn files_get_the_nexus_types() {
        let ok = || Response::new(Body::empty());
        let t = |r: Response| {
            r.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(t(file_type("/a-1.tgz", ok())), CHART_TYPE);
        assert_eq!(t(file_type("/a-1.tgz.prov", ok())), PROV_TYPE);
        assert!(file_type("/x", ok())
            .headers()
            .get(header::CONTENT_TYPE)
            .is_none());
    }

    #[test]
    fn assets_sit_at_the_root_with_chart_attributes() {
        let mut row = super::super::assets::tests::row("epchart/0.1.0/epchart-0.1.0.tgz");
        row.name = "epchart".into();
        row.version = Some("0.1.0".into());
        let meta = json!({"chart": {"name": "epchart", "version": "0.1.0", "description": "d",
            "appVersion": "1.0", "keywords": ["ep"], "apiVersion": "v2"}});
        nexus_asset(&mut row, Some(&meta));
        assert_eq!(row.path, "epchart-0.1.0.tgz");
        assert_eq!(row.content_type, CHART_TYPE);
        assert_eq!(
            row.attributes.unwrap(),
            json!({"name": "epchart", "version": "0.1.0", "description": "d",
                   "appVersion": "1.0", "keywords": ["ep"]})
        );
        let mut prov = super::super::assets::tests::row("epchart/0.1.0/epchart-0.1.0.tgz.prov");
        prov.name = "epchart".into();
        prov.version = Some("0.1.0".into());
        nexus_asset(&mut prov, Some(&meta));
        assert_eq!(prov.content_type, PROV_TYPE);
        assert_eq!(
            prov.attributes.unwrap(),
            json!({"name": "epchart", "version": "0.1.0"})
        );
    }

    #[test]
    fn the_upload_form_carries_chart_and_prov() {
        let body = form(
            "B",
            &("a-1.tgz".into(), Bytes::from_static(b"C")),
            Some(&("a-1.tgz.prov".into(), Bytes::from_static(b"P"))),
        );
        let s = String::from_utf8_lossy(&body);
        assert!(s.contains("name=\"chart\"; filename=\"a-1.tgz\""));
        assert!(s.contains("name=\"prov\"; filename=\"a-1.tgz.prov\""));
        assert!(s.ends_with("--B--\r\n"));
    }
}
