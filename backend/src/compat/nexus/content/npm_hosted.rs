//! npm package roots as Nexus serves them (N6.3, REQ-NEXUS-FMT-A-045..056).
//!
//! The native npm handler stores the tarballs (artifacts, components, the
//! `/npm/` mount) and stays the write path for them. What Nexus clients
//! read of a hosted package is the package root kept in
//! `nexus_npm_packages` (migration 626): the publish documents merged
//! verbatim, `_rev` counting the writes, a `PUT /-rev/` replacing it without
//! touching tarballs, dist-tags, `/-/all` and `/-/v1/search` over it. A
//! group merges its members' roots (hosted: the stored root, others: the
//! native packument). A hosted package published before the root existed
//! is read from the native packument.

use arsenal_store::types::Json;
use arsenal_store::StorePool;
use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, request::Parts, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use sha2::Digest as _;
use tower::ServiceExt;

use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;
use crate::compat::nexus::CONTENT_PREFIX;

use super::npm_doc::{self as doc, Op};

/// The largest dist-tag or `-rev` document read.
const MAX_DOC: usize = 256 << 20;
/// Search page size bounds (npm's defaults).
const SEARCH_SIZE: usize = 20;
const SEARCH_MAX: usize = 250;

fn json_response(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// `{"success":false,"error":<msg>}` with `status`.
pub fn error(status: StatusCode, msg: &str) -> Response {
    json_response(status, doc::error_body(msg))
}

fn success() -> Response {
    json_response(StatusCode::OK, r#"{"success":true}"#.to_string())
}

fn invalid_json() -> Response {
    error(StatusCode::BAD_REQUEST, "Invalid JSON input")
}

fn package_missing(name: &str) -> Response {
    error(StatusCode::NOT_FOUND, &doc::package_not_found(name))
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// The answers that hold on every npm repository kind and come before its
/// read-only rules: `/-/ping`, the audit refusal, a publish to a group.
pub fn early(kind: NexusType, method: &Method, path: &str) -> Option<Response> {
    match (doc::parse(path), method) {
        (Op::Ping, &Method::GET | &Method::HEAD) => {
            Some(json_response(StatusCode::OK, "{}".to_string()))
        }
        (Op::Audit, &Method::POST) => {
            Some(json_response(StatusCode::BAD_REQUEST, doc::audit_banner()))
        }
        (Op::Package { .. }, &Method::PUT) if kind == NexusType::Group => {
            Some(error(StatusCode::FORBIDDEN, doc::PRO_GROUP_DEPLOY))
        }
        _ => None,
    }
}

/// `/-/ping` and `/-/whoami` of a caller without credentials.
pub fn anonymous(method: &Method, path: &str) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    match path {
        "/-/ping" => Some(json_response(StatusCode::OK, "{}".to_string())),
        "/-/whoami" => Some(json_response(
            StatusCode::OK,
            r#"{"username":"anonymous"}"#.to_string(),
        )),
        _ => None,
    }
}

/// Whether a `GET`/`HEAD` of `path` reads a tarball (served natively, its
/// type set by [`tarball_type`]).
pub fn is_tarball_read(method: &Method, path: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD) && matches!(doc::parse(path), Op::Tarball { .. })
}

/// A tarball is `application/octet-stream` on Nexus.
pub fn tarball_type(mut response: Response) -> Response {
    if response.status() == StatusCode::OK {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
    }
    response
}

/// `<base>/repository/<repo>/`.
fn repo_base(base_url: &str, repo: &str) -> String {
    format!(
        "{}{CONTENT_PREFIX}/{}/",
        base_url.trim_end_matches('/'),
        repo
    )
}

/// The native route form of a package name (`@` stays literal).
fn native_name(name: &str) -> String {
    match name.strip_prefix('@').and_then(|s| s.split_once('/')) {
        Some((scope, n)) => format!("@{}/{}", urlencoding::encode(scope), urlencoding::encode(n)),
        None => urlencoding::encode(name).into_owned(),
    }
}

/// One stored package root.
struct Root {
    doc: Value,
    rev: i64,
    meta: Value,
    modified: DateTime<Utc>,
}

type RootRow = (Json<Value>, i64, Json<Value>, DateTime<Utc>);

fn root(r: RootRow) -> Root {
    Root {
        doc: r.0 .0,
        rev: r.1,
        meta: r.2 .0,
        modified: r.3,
    }
}

async fn load(
    db: &StorePool,
    repository_id: uuid::Uuid,
    name: &str,
) -> arsenal_store::Result<Option<Root>> {
    let row: Option<RootRow> = arsenal_store::query_as(
        "SELECT doc, rev, tarball_meta, modified_at FROM nexus_npm_packages \
         WHERE repository_id = $1 AND name = $2",
    )
    .bind(repository_id)
    .bind(name)
    .fetch_optional(db)
    .await?;
    Ok(row.map(root))
}

async fn load_by_key(
    db: &StorePool,
    repo: &str,
    name: &str,
) -> arsenal_store::Result<Option<Root>> {
    let row: Option<RootRow> = arsenal_store::query_as(
        "SELECT p.doc, p.rev, p.tarball_meta, p.modified_at FROM nexus_npm_packages p \
         JOIN repositories r ON r.id = p.repository_id WHERE r.key = $1 AND p.name = $2",
    )
    .bind(repo)
    .bind(name)
    .fetch_optional(db)
    .await?;
    Ok(row.map(root))
}

async fn load_all(db: &StorePool, repository_id: uuid::Uuid) -> arsenal_store::Result<Vec<Root>> {
    let rows: Vec<RootRow> = arsenal_store::query_as(
        "SELECT doc, rev, tarball_meta, modified_at FROM nexus_npm_packages \
         WHERE repository_id = $1 ORDER BY name",
    )
    .bind(repository_id)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(root).collect())
}

/// The outcome of an [`update`] step: the new document, or the answer
/// that refuses the write.
type Step = Result<Value, Response>;

/// Read-modify-write of one package root under a transaction lock: `step`
/// gets the current document (`None`: no root yet) and gives the new one.
/// `meta` merges into the tarball metadata. The revision counts up.
async fn update(
    db: &StorePool,
    repository_id: uuid::Uuid,
    name: &str,
    meta: Option<Value>,
    step: impl FnOnce(Option<&Value>) -> Step,
) -> Result<(), Response> {
    let mut tx = db.begin().await.map_err(db_error)?;
    arsenal_store::query("SELECT registry_tx_lease(hashtext($1 || '/' || $2))")
        .bind(repository_id.to_string())
        .bind(name)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    let current: Option<(Json<Value>,)> = arsenal_store::query_as(
        "SELECT doc FROM nexus_npm_packages WHERE repository_id = $1 AND name = $2",
    )
    .bind(repository_id)
    .bind(name)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?;
    let next = step(current.as_ref().map(|c| &c.0 .0))?;
    arsenal_store::query(
        "INSERT INTO nexus_npm_packages (repository_id, name, doc, rev, tarball_meta) \
         VALUES ($1, $2, $3, 1, COALESCE($4::jsonb, '{}'::jsonb)) \
         ON CONFLICT (repository_id, name) DO UPDATE SET doc = EXCLUDED.doc, \
           rev = nexus_npm_packages.rev + 1, \
           tarball_meta = nexus_npm_packages.tarball_meta || COALESCE($4::jsonb, '{}'::jsonb), \
           modified_at = NOW()",
    )
    .bind(repository_id)
    .bind(name)
    .bind(Json(&next))
    .bind(meta.map(Json))
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    tx.commit().await.map_err(db_error)
}

/// A JSON document answer with Nexus's read headers.
fn document(value: &Value, modified: Option<DateTime<Utc>>, head: bool) -> Response {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let etag = format!("\"{}\"", hex::encode(sha1::Sha1::digest(&bytes)));
    let len = bytes.len();
    let body = if head {
        Body::empty()
    } else {
        Body::from(bytes)
    };
    let mut resp = (StatusCode::OK, body).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    if let Some(at) = modified {
        let text = at.format("%a, %d %b %Y %H:%M:%S GMT").to_string();
        if let Ok(v) = HeaderValue::from_str(&text) {
            h.insert(header::LAST_MODIFIED, v);
        }
    }
    resp
}

/// Everything an intercepted npm request needs of the dispatcher.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
    pub base_url: &'a str,
    /// The path below the repository as sent (percent-encoded).
    pub raw_path: &'a str,
}

impl Ctx<'_> {
    fn db(&self) -> &StorePool {
        &self.state.db
    }

    fn key(&self) -> &str {
        &self.repo.repo.key
    }

    async fn call(&self, parts: &Parts, method: Method, uri: &str, body: Bytes) -> Response {
        let mut req = match super::npm::request_like(parts, method, uri, body) {
            Ok(r) => r,
            Err(e) => return e,
        };
        for h in [
            header::ACCEPT_ENCODING,
            header::IF_NONE_MATCH,
            header::IF_MODIFIED_SINCE,
            header::RANGE,
        ] {
            req.headers_mut().remove(h);
        }
        match self.native.clone().oneshot(req).await {
            Ok(r) => r,
            Err(never) => match never {},
        }
    }

    fn mount(&self) -> String {
        format!("/npm/{}", urlencoding::encode(self.key()))
    }
}

/// The npm requests answered here; the request back when the native route
/// serves it.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let op = doc::parse(path);
    let head = *method == Method::HEAD;
    let read = matches!(*method, Method::GET | Method::HEAD);
    match ctx.repo.kind {
        NexusType::Hosted => {}
        NexusType::Group => {
            return match op {
                Op::Package { name } if read => {
                    Ok(group_read(ctx, &name, None, head, request).await)
                }
                Op::DistTags { name } if read => {
                    Ok(group_read(ctx, &name, Some(()), head, request).await)
                }
                _ => Err(Box::new(request)),
            };
        }
        _ => return Err(Box::new(request)),
    }
    let answer = match (op, method) {
        (Op::Package { name }, _) if read => package_read(ctx, &name, None, head, request).await,
        (Op::Version { name, version }, _) if read => {
            package_read(ctx, &name, Some(&version), head, request).await
        }
        (Op::Package { name }, &Method::PUT) => publish(ctx, &name, request).await,
        (Op::PackageRev { name }, &Method::PUT) => replace(ctx, &name, request).await,
        (Op::Package { name } | Op::PackageRev { name }, &Method::DELETE) => {
            delete_package(ctx, &name, request).await
        }
        (Op::Tarball { name, file }, &Method::DELETE) => {
            delete_tarball(ctx, &name, &file, request).await
        }
        (Op::DistTags { name }, _) if read => match load(ctx.db(), ctx.repo.repo.id, &name).await {
            Ok(Some(r)) => document(&doc::dist_tags(&r.doc), None, head),
            Ok(None) => package_missing(&name),
            Err(e) => db_error(e),
        },
        (Op::DistTag { name, tag }, &Method::PUT) => put_tag(ctx, &name, &tag, request).await,
        (Op::DistTag { name, tag }, &Method::DELETE) => delete_tag(ctx, &name, &tag).await,
        (Op::Search, &Method::GET) => search(ctx, request.uri().query()).await,
        (Op::All { since }, &Method::GET) => all(ctx, since, request.uri().query()).await,
        _ => return Err(Box::new(request)),
    };
    Ok(answer)
}

/// A hosted package document (or one version of it).
async fn package_read(
    ctx: &Ctx<'_>,
    name: &str,
    version: Option<&str>,
    head: bool,
    request: Request,
) -> Response {
    match load(ctx.db(), ctx.repo.repo.id, name).await {
        Ok(Some(r)) => {
            let rendered = doc::render(&r.doc, r.rev, &repo_base(ctx.base_url, ctx.key()));
            match version {
                None => document(&rendered, Some(r.modified), head),
                Some(v) => match doc::version_doc(&rendered, v) {
                    Some(d) => document(&d, Some(r.modified), head),
                    None => package_missing(name),
                },
            }
        }
        Ok(None) => native_read(ctx, name, head, request).await,
        Err(e) => db_error(e),
    }
}

/// A hosted package without a stored root: the native packument.
async fn native_read(ctx: &Ctx<'_>, name: &str, head: bool, request: Request) -> Response {
    let Some(target) = super::dispatch::native_target("npm", &Method::GET, ctx.key(), ctx.raw_path)
    else {
        return package_missing(name);
    };
    let (parts, _) = request.into_parts();
    let resp = ctx.call(&parts, Method::GET, &target, Bytes::new()).await;
    if resp.status() != StatusCode::OK {
        return package_missing(name);
    }
    let resp = super::npm::rewrite_packument(resp, ctx.base_url, ctx.key()).await;
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

/// Reads a JSON request body whole (capped).
async fn json_body(request: Request) -> Result<(Parts, Bytes, Value), Response> {
    let (parts, body) = super::npm::hold_body(request).await?;
    let value: Value = serde_json::from_slice(&body).map_err(|_| invalid_json())?;
    if !value.is_object() {
        return Err(invalid_json());
    }
    Ok((parts, body, value))
}

/// A publish: the native handler stores the tarballs, the root merges the
/// document.
async fn publish(ctx: &Ctx<'_>, name: &str, request: Request) -> Response {
    let (parts, body, pubdoc) = match json_body(request).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some(target) = super::dispatch::native_target("npm", &Method::PUT, ctx.key(), ctx.raw_path)
    else {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    };
    let allow = ctx.repo.write_policy() == "ALLOW";
    let resp =
        super::dispatch::npm_publish(ctx.native, &parts, body, &target, ctx.key(), allow).await;
    if resp.status() != StatusCode::OK {
        return resp;
    }
    let base = name.rsplit('/').next().unwrap_or(name).to_string();
    let pkg = name.to_string();
    let (pubdoc, meta, digests) = match tokio::task::spawn_blocking(move || {
        let mut meta = Map::new();
        let mut digests = Vec::new();
        for (v, tgz) in doc::attachments(&pubdoc) {
            if let Some(m) = doc::tarball_manifest(&tgz) {
                meta.insert(v.clone(), doc::search_meta(&m));
            }
            digests.push((format!("{pkg}/{v}/{base}-{v}.tgz"), digests_of(&tgz)));
        }
        (pubdoc, Value::Object(meta), digests)
    })
    .await
    {
        Ok(r) => r,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    for (path, d) in &digests {
        if let Err(e) = record_digests(ctx.db(), ctx.repo.repo.id, path, d).await {
            tracing::warn!(repo = %ctx.key(), error = %e, "npm: tarball digests not recorded");
        }
    }
    let now = doc::time_text(&Utc::now());
    match update(ctx.db(), ctx.repo.repo.id, name, Some(meta), |cur| {
        Ok(doc::publish(cur, name, &pubdoc, &now))
    })
    .await
    {
        Ok(()) => resp,
        Err(r) => r,
    }
}

/// `(sha256, md5, sha1, sha512)` hex digests of a tarball.
type TarballDigests = (String, String, String, String);

fn digests_of(bytes: &[u8]) -> TarballDigests {
    let mut d = super::assets::Digests::default();
    d.update(bytes);
    let (md5, sha1, sha512) = d.finish();
    let sha256 = hex::encode(sha2::Sha256::digest(bytes));
    (sha256, md5, sha1, sha512)
}

/// Caches the digests of a just-published tarball for its native artifact,
/// so its `ETag` is the sha1 Nexus serves from the first read on.
async fn record_digests(
    db: &StorePool,
    repository_id: uuid::Uuid,
    native_path: &str,
    d: &TarballDigests,
) -> arsenal_store::Result<()> {
    arsenal_store::query(
        "INSERT INTO nexus_asset_extra \
           (artifact_id, digests_for, checksum_md5, checksum_sha1, checksum_sha512) \
         SELECT a.id, $3, $4, $5, $6 FROM artifacts a \
         WHERE a.repository_id = $1 AND a.path IN ($2, '/' || $2) \
           AND a.is_deleted = false AND a.checksum_sha256 = $3 \
         ON CONFLICT (artifact_id) DO UPDATE SET digests_for = EXCLUDED.digests_for, \
           checksum_md5 = EXCLUDED.checksum_md5, checksum_sha1 = EXCLUDED.checksum_sha1, \
           checksum_sha512 = EXCLUDED.checksum_sha512, updated_at = NOW()",
    )
    .bind(repository_id)
    .bind(native_path)
    .bind(&d.0)
    .bind(&d.1)
    .bind(&d.2)
    .bind(&d.3)
    .execute(db)
    .await?;
    Ok(())
}

/// `PUT /<pkg>/-rev/<rev>`: the body replaces the root; tarballs stay.
async fn replace(ctx: &Ctx<'_>, name: &str, request: Request) -> Response {
    let (_, _, body) = match json_body(request).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let now = doc::time_text(&Utc::now());
    let result = update(ctx.db(), ctx.repo.repo.id, name, None, |cur| match cur {
        Some(cur) => Ok(doc::replace(cur, name, &body, &now)),
        None => Err(package_missing(name)),
    })
    .await;
    result.map_or_else(|r| r, |()| success())
}

/// `DELETE /<pkg>[/-rev/<rev>]`: the package with every tarball.
async fn delete_package(ctx: &Ctx<'_>, name: &str, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    // The native unpublish insists on its current revision.
    let doc_uri = format!("{}/{}?write=true", ctx.mount(), native_name(name));
    let current = ctx.call(&parts, Method::GET, &doc_uri, Bytes::new()).await;
    let rev = if current.status() == StatusCode::OK {
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: a packument read for its `_rev`, capped at MAX_DOC (256 MiB) (#1608)
        let read = axum::body::to_bytes(current.into_body(), MAX_DOC).await;
        read.ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|d| d.get("_rev").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "0".to_string())
    } else {
        "0".to_string()
    };
    let uri = format!(
        "{}/{}/-rev/{}",
        ctx.mount(),
        native_name(name),
        urlencoding::encode(&rev)
    );
    let native = ctx.call(&parts, Method::DELETE, &uri, Bytes::new()).await;
    let removed = arsenal_store::query(
        "DELETE FROM nexus_npm_packages WHERE repository_id = $1 AND name = $2",
    )
    .bind(ctx.repo.repo.id)
    .bind(name)
    .execute(ctx.db())
    .await;
    let had_root = match removed {
        Ok(r) => r.rows_affected() > 0,
        Err(e) => return db_error(e),
    };
    if had_root || native.status().is_success() {
        success()
    } else if matches!(
        native.status(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) {
        native
    } else {
        package_missing(name)
    }
}

/// `DELETE /<pkg>/-/<file>[/-rev/<rev>]`.
async fn delete_tarball(ctx: &Ctx<'_>, name: &str, file: &str, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    let uri = format!(
        "{}/{}/-/{}/-rev/0",
        ctx.mount(),
        native_name(name),
        urlencoding::encode(file)
    );
    let native = ctx.call(&parts, Method::DELETE, &uri, Bytes::new()).await;
    match native.status() {
        s if s.is_success() => success(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => native,
        StatusCode::NOT_FOUND => error(StatusCode::NOT_FOUND, &doc::tarball_not_found(name, file)),
        _ => native,
    }
}

async fn put_tag(ctx: &Ctx<'_>, name: &str, tag: &str, request: Request) -> Response {
    let (_, body) = match super::npm::hold_body(request).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if body.len() > MAX_DOC {
        return invalid_json();
    }
    let Ok(Value::String(version)) = serde_json::from_slice::<Value>(&body) else {
        return invalid_json();
    };
    let repo = ctx.key().to_string();
    let result = update(ctx.db(), ctx.repo.repo.id, name, None, |cur| {
        let mut d = cur.cloned().ok_or_else(|| package_missing(name))?;
        doc::set_tag(&mut d, &repo, tag, &version)
            .map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
        Ok(d)
    })
    .await;
    result.map_or_else(|r| r, |()| success())
}

async fn delete_tag(ctx: &Ctx<'_>, name: &str, tag: &str) -> Response {
    let result = update(ctx.db(), ctx.repo.repo.id, name, None, |cur| {
        let mut d = cur.cloned().ok_or_else(|| package_missing(name))?;
        doc::delete_tag(&mut d, tag).map_err(|m| error(StatusCode::BAD_REQUEST, m))?;
        Ok(d)
    })
    .await;
    result.map_or_else(|r| r, |()| success())
}

fn query_param(query: Option<&str>, key: &str) -> Option<String> {
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

/// `GET /-/v1/search?text=&size=&from=`.
async fn search(ctx: &Ctx<'_>, query: Option<&str>) -> Response {
    let text = query_param(query, "text").unwrap_or_default();
    let size = query_param(query, "size")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(SEARCH_SIZE)
        .min(SEARCH_MAX);
    let from = query_param(query, "from")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let roots = match load_all(ctx.db(), ctx.repo.repo.id).await {
        Ok(r) => r,
        Err(e) => return db_error(e),
    };
    let hits: Vec<doc::Hit> = roots
        .iter()
        .filter_map(|r| doc::hit(&r.doc, &r.meta))
        .filter(|h| doc::matches(h, &text))
        .skip(from)
        .take(size)
        .collect();
    let body = doc::search_body(&hits, &doc::time_text(&Utc::now()));
    json_response(StatusCode::OK, body.to_string())
}

/// `GET /-/all` and `/-/all/since?startkey=<ms>`.
async fn all(ctx: &Ctx<'_>, since: bool, query: Option<&str>) -> Response {
    let start = if since {
        query_param(query, "startkey")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
    } else {
        0
    };
    let roots = match load_all(ctx.db(), ctx.repo.repo.id).await {
        Ok(r) => r,
        Err(e) => return db_error(e),
    };
    let mut out = Map::new();
    out.insert(
        "_updated".into(),
        Value::from(Utc::now().timestamp_millis()),
    );
    for r in roots
        .iter()
        .filter(|r| r.modified.timestamp_millis() >= start)
    {
        if let Some(n) = r.doc.get("name").and_then(Value::as_str) {
            out.insert(n.to_string(), doc::all_entry(&r.doc, r.rev));
        }
    }
    json_response(StatusCode::OK, Value::Object(out).to_string())
}

/// A group's merged package document (`tags`: only its dist-tags).
async fn group_read(
    ctx: &Ctx<'_>,
    name: &str,
    tags: Option<()>,
    head: bool,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let mut docs = Vec::new();
    for m in ctx.repo.members() {
        match load_by_key(ctx.db(), m, name).await {
            Ok(Some(r)) => {
                docs.push(doc::render(&r.doc, r.rev, &repo_base(ctx.base_url, m)));
                continue;
            }
            Ok(None) => {}
            Err(e) => return db_error(e),
        }
        let uri = format!("/npm/{}/{}", urlencoding::encode(m), native_name(name));
        let resp = ctx.call(&parts, Method::GET, &uri, Bytes::new()).await;
        if resp.status() != StatusCode::OK {
            continue;
        }
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: a member packument (JSON), capped at MAX_DOC (256 MiB) (#1608)
        let read = axum::body::to_bytes(resp.into_body(), MAX_DOC).await;
        if let Ok(Ok(d)) = read.map(|b| serde_json::from_slice::<Value>(&b)) {
            if d.is_object() {
                docs.push(d);
            }
        }
    }
    let Some(merged) = doc::merge_group(&docs, &repo_base(ctx.base_url, ctx.key())) else {
        return package_missing(name);
    };
    match tags {
        Some(()) => document(&doc::dist_tags(&merged), None, head),
        None => document(&merged, None, head),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    async fn body_of(r: Response) -> String {
        #[allow(clippy::disallowed_methods)]
        let b = axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(b.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn early_answers_cover_ping_audit_and_group_publish() {
        let ping = early(NexusType::Proxy, &Method::GET, "/-/ping").unwrap();
        assert_eq!(ping.status(), StatusCode::OK);
        assert_eq!(body_of(ping).await, "{}");
        let audit = early(NexusType::Proxy, &Method::POST, "/-/npm/v1/security/audits").unwrap();
        assert_eq!(audit.status(), StatusCode::BAD_REQUEST);
        assert_eq!(audit.headers()[header::CONTENT_TYPE], "application/json");
        assert_eq!(body_of(audit).await, doc::audit_banner());
        let g = early(NexusType::Group, &Method::PUT, "/epgm").unwrap();
        assert_eq!(g.status(), StatusCode::FORBIDDEN);
        assert!(body_of(g)
            .await
            .starts_with(r#"{"success":false,"error":"Deploying"#));
        assert!(early(NexusType::Hosted, &Method::PUT, "/epgm").is_none());
        assert!(early(NexusType::Hosted, &Method::GET, "/epgm").is_none());
    }

    #[tokio::test]
    async fn anonymous_callers_get_ping_and_whoami() {
        let w = anonymous(&Method::GET, "/-/whoami").unwrap();
        assert_eq!(body_of(w).await, r#"{"username":"anonymous"}"#);
        assert!(anonymous(&Method::GET, "/-/ping").is_some());
        assert!(anonymous(&Method::PUT, "/-/ping").is_none());
        assert!(anonymous(&Method::GET, "/x").is_none());
    }

    #[tokio::test]
    async fn documents_carry_the_read_headers() {
        let at = DateTime::parse_from_rfc3339("2026-11-26T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let r = document(&serde_json::json!({"a": 1}), Some(at), false);
        assert_eq!(
            r.headers()[header::LAST_MODIFIED],
            "Thu, 26 Nov 2026 10:00:00 GMT"
        );
        assert!(r.headers()[header::ETAG].to_str().unwrap().starts_with('"'));
        assert_eq!(body_of(r).await, r#"{"a":1}"#);
        let h = document(&serde_json::json!({"a": 1}), None, true);
        assert_eq!(h.headers()[header::CONTENT_LENGTH], "7");
        assert!(h.headers().get(header::LAST_MODIFIED).is_none());
        assert_eq!(body_of(h).await, "");
    }

    #[test]
    fn tarball_digests_are_hex() {
        let (sha256, md5, sha1, sha512) = digests_of(b"abc");
        assert_eq!(sha1, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(md5, "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(sha256.len(), 64);
        assert_eq!(sha512.len(), 128);
    }

    #[test]
    fn names_and_bases_take_their_route_forms() {
        assert_eq!(native_name("@ep/a b"), "@ep/a%20b");
        assert_eq!(native_name("plain"), "plain");
        assert_eq!(repo_base("http://h/", "r"), "http://h/repository/r/");
        assert!(is_tarball_read(&Method::GET, "/p/-/p-1.tgz"));
        assert!(!is_tarball_read(&Method::DELETE, "/p/-/p-1.tgz"));
        assert_eq!(
            query_param(Some("text=keywords%3Ak&from=1"), "text").unwrap(),
            "keywords:k"
        );
        assert!(query_param(None, "x").is_none());
        let t = tarball_type(StatusCode::OK.into_response());
        assert_eq!(
            t.headers()[header::CONTENT_TYPE],
            "application/octet-stream"
        );
        assert_eq!(package_missing("p").status(), StatusCode::NOT_FOUND);
    }
}
