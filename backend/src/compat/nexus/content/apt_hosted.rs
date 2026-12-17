//! apt hosted repositories under `/repository/<r>/` as Nexus serves them
//! (N6.8, REQ-NEXUS-FMT-A-100..102).
//!
//! - Upload: `POST /` with the raw `.deb`. Its control file names it; the
//!   write policy is judged at `pool/<l>/<name>/<file>` (ALLOW drops the
//!   stored package first), the native raw upload stores it (natively under
//!   `pool/main/...`) and the answer is `201` with no body. `PUT /` is not an
//!   upload route: `405 PUT`, `Allow: GET,HEAD,POST`.
//! - `pool/<l>/<name>/<file>.deb`: the stored package.
//! - `dists/<d>/Release`, `InRelease`, `Release.gpg` and
//!   `main/binary-<arch>/Packages(.gz|.bz2)` are rendered from the package
//!   rows and each package's control file (kept in migration
//!   **631_nexus_apt.sql**), signed with `aptSigning.keypair`. No `.xz`/`.lz4`.
//! - Snapshots: `MKCOL snapshots/<id>` freezes the generated `dists/` files
//!   (same migration), `GET snapshots/<id>/dists/...` serves them,
//!   `snapshots/<id>/pool/...` is the live pool, `DELETE snapshots/<id>`
//!   drops them.

use std::collections::HashMap;

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

use super::apt_meta::{self as meta, Deb};
use super::rubygems_hosted::{db_error, document, empty, holds, plain_not_found};

/// The largest package read whole at upload.
const MAX_DEB: usize = 1 << 30;
const TEXT: &str = "text/plain";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
}

/// An apt path below a hosted repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AptPath {
    Root,
    /// `dists/<d>/<rest>`.
    Dists(String, String),
    /// `pool/...` (without the leading `/`).
    Pool(String),
    /// `snapshots/<id>`.
    Snapshot(String),
    /// `snapshots/<id>/dists/<d>/<rest>`.
    SnapshotDists(String, String, String),
    /// Any other path outside `snapshots/` (`gpg-key.asc`, `x.deb`, ...).
    Other,
}

/// Parses `path` (decoded, leading `/`).
pub fn parse(path: &str) -> Option<AptPath> {
    let p = path.trim_start_matches('/');
    if p.is_empty() {
        return Some(AptPath::Root);
    }
    let dists = |rest: &str| {
        let (d, r) = rest.strip_prefix("dists/")?.split_once('/')?;
        (!d.is_empty() && !r.is_empty()).then(|| (d.to_string(), r.to_string()))
    };
    if let Some((d, r)) = dists(p) {
        return Some(AptPath::Dists(d, r));
    }
    if p.starts_with("pool/") {
        return Some(AptPath::Pool(p.to_string()));
    }
    let Some(rest) = p.strip_prefix("snapshots/") else {
        return Some(AptPath::Other);
    };
    let (id, below) = match rest.split_once('/') {
        Some((id, below)) => (id, below),
        None => (rest, ""),
    };
    if id.is_empty() {
        return None;
    }
    if below.trim_end_matches('/').is_empty() {
        return Some(AptPath::Snapshot(id.to_string()));
    }
    if below.starts_with("pool/") {
        return Some(AptPath::Pool(below.to_string()));
    }
    let (d, r) = dists(below)?;
    Some(AptPath::SnapshotDists(id.to_string(), d, r))
}

/// The Content-Type of a generated `dists/` file.
pub fn content_type(rest: &str) -> &'static str {
    if rest.ends_with(".gz") {
        "application/x-gzip"
    } else if rest.ends_with(".bz2") {
        "application/x-bzip2"
    } else if rest.ends_with(".xz") {
        "application/x-xz"
    } else if rest.ends_with(".lz4") {
        "application/x-lz4"
    } else if rest.ends_with(".gpg") {
        "application/pgp-signature"
    } else {
        TEXT
    }
}

/// Answers what the Nexus layer answers itself for a hosted apt repository;
/// gives the request back for the native route otherwise.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    if ctx.repo.kind != NexusType::Hosted {
        return Err(Box::new(request));
    }
    let Some(ap) = parse(path) else {
        return Err(Box::new(request));
    };
    let head = *method == Method::HEAD;
    let read = matches!(*method, Method::GET | Method::HEAD);
    Ok(match (method.as_str(), &ap) {
        ("POST", AptPath::Root) => upload(ctx, request).await,
        (_, AptPath::Root) if !read => root_not_allowed(method),
        // Nothing below a hosted apt repository is a PUT target.
        ("PUT", AptPath::Dists(..) | AptPath::Pool(_) | AptPath::Other) => root_not_allowed(method),
        (_, AptPath::Dists(d, rest)) if read => {
            live_dists(ctx, d, rest, head, request.headers()).await
        }
        (_, AptPath::Pool(p)) if read => pool(ctx, p, request.headers(), head).await,
        ("MKCOL", AptPath::Snapshot(id)) => snapshot(ctx, id).await,
        ("DELETE", AptPath::Snapshot(id)) => drop_snapshot(ctx, id).await,
        (_, AptPath::SnapshotDists(id, d, rest)) if read => {
            frozen(ctx, id, d, rest, head, request.headers()).await
        }
        _ => return Err(Box::new(request)),
    })
}

/// `405` naming the method as the reason phrase and the body.
fn root_not_allowed(method: &Method) -> Response {
    let mut resp = super::dispatch::method_not_allowed(method, "GET,HEAD,POST").into_response();
    if let Ok(reason) = hyper::ext::ReasonPhrase::try_from(method.as_str().as_bytes().to_vec()) {
        resp.extensions_mut().insert(reason);
    }
    resp
}

// ------------------------------------------------------------------ rows ----

/// A `.deb` artifact row.
#[derive(Debug, Clone, arsenal_store::FromRow)]
struct Row {
    id: Uuid,
    size_bytes: i64,
    checksum_sha256: String,
    storage_key: String,
    updated_at: DateTime<Utc>,
}

/// One package with its row.
struct Entry {
    deb: Deb,
    row: Row,
}

async fn rows_of(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
) -> arsenal_store::Result<Vec<Row>> {
    arsenal_store::query_as(
        "SELECT id, size_bytes, checksum_sha256, storage_key, updated_at \
         FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND lower(path) LIKE '%.deb' ORDER BY created_at",
    )
    .bind(repository_id)
    .fetch_all(db)
    .await
}

/// Every package of the repository with its control file, read from the
/// package the first time and kept.
async fn entries(ctx: &Ctx<'_>) -> Result<Vec<Entry>, Response> {
    let rows = rows_of(&ctx.state.db, ctx.repo.repo.id)
        .await
        .map_err(db_error)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let kept: HashMap<Uuid, (String, serde_json::Value)> =
        arsenal_store::query_as::<_, (Uuid, String, serde_json::Value)>(
            "SELECT artifact_id, sha256, deb FROM nexus_apt_debs WHERE artifact_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&ctx.state.db)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(id, sha256, deb)| (id, (sha256, deb)))
        .collect();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let cached = kept.get(&row.id).and_then(|(sha256, deb)| {
            sha256
                .eq_ignore_ascii_case(&row.checksum_sha256)
                .then(|| serde_json::from_value::<Deb>(deb.clone()).ok())
                .flatten()
        });
        let deb = match cached {
            Some(d) => Some(d),
            None => read_stored(ctx, &row).await,
        };
        if let Some(deb) = deb {
            out.push(Entry { deb, row });
        }
    }
    Ok(out)
}

/// Reads a stored package for its control file and keeps it.
async fn read_stored(ctx: &Ctx<'_>, row: &Row) -> Option<Deb> {
    let storage = ctx
        .state
        .storage_for_repo(&ctx.repo.repo.storage_location())
        .ok()?;
    let bytes = match storage.get(&row.storage_key).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(artifact = %row.id, error = %e, "nexus apt: package unreadable");
            return None;
        }
    };
    let deb = tokio::task::spawn_blocking(move || Deb::read(&bytes))
        .await
        .ok()
        .flatten()?;
    keep(&ctx.state.db, row.id, &row.checksum_sha256, &deb).await;
    Some(deb)
}

async fn keep(db: &arsenal_store::StorePool, artifact_id: Uuid, sha256: &str, deb: &Deb) {
    let r = arsenal_store::query(
        "INSERT INTO nexus_apt_debs (artifact_id, sha256, deb) VALUES ($1, $2, $3) \
         ON CONFLICT (artifact_id) DO UPDATE SET sha256 = EXCLUDED.sha256, deb = EXCLUDED.deb",
    )
    .bind(artifact_id)
    .bind(sha256)
    .bind(serde_json::to_value(deb).unwrap_or_default())
    .execute(db)
    .await;
    if let Err(e) = r {
        tracing::warn!(artifact = %artifact_id, error = %e, "nexus apt: control not kept");
    }
}

// ----------------------------------------------------------------- dists ----

/// The generated files of the distribution, path below `dists/<d>/`.
async fn render(ctx: &Ctx<'_>) -> Result<HashMap<String, Vec<u8>>, Response> {
    let all = entries(ctx).await?;
    let debs: Vec<Deb> = all.iter().map(|e| e.deb.clone()).collect();
    let date = all
        .iter()
        .map(|e| e.row.updated_at)
        .max()
        .unwrap_or(ctx.repo.repo.created_at);
    let dist = distribution(ctx.repo);
    let files = meta::indexes(&debs);
    let release = meta::release(&dist, date, &meta::architectures(&debs), &files);
    let mut out: HashMap<String, Vec<u8>> = files.into_iter().collect();
    if let Some(keypair) = ctx.repo.block_str("aptSigning", "keypair") {
        let pass = ctx.repo.block_str("aptSigning", "passphrase");
        let text = release.clone();
        let signed = tokio::task::spawn_blocking(move || {
            let s = meta::Signer::new(&keypair, pass.as_deref())?.at(date);
            Ok::<_, String>((s.clear(&text)?, s.detached(text.as_bytes())?))
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        match signed {
            Ok((inrelease, gpg)) => {
                out.insert("InRelease".into(), inrelease.into_bytes());
                out.insert("Release.gpg".into(), gpg.into_bytes());
            }
            Err(e) => {
                tracing::warn!(repo = %ctx.repo.repo.key, error = %e, "nexus apt: Release not signed")
            }
        }
    }
    out.insert("Release".into(), release.into_bytes());
    Ok(out)
}

/// `apt.distribution` of the repository.
fn distribution(repo: &Resolved) -> String {
    repo.block_str("apt", "distribution").unwrap_or_default()
}

fn serve_file(
    files: &HashMap<String, Vec<u8>>,
    rest: &str,
    path: &str,
    head: bool,
    headers: &HeaderMap,
) -> Response {
    match files.get(rest) {
        Some(body) => {
            let etag = super::rubygems_meta::sha1_hex(body);
            document(headers, content_type(rest), body.clone(), etag, head)
        }
        None => plain_not_found(path, head),
    }
}

async fn live_dists(
    ctx: &Ctx<'_>,
    dist: &str,
    rest: &str,
    head: bool,
    headers: &HeaderMap,
) -> Response {
    let path = format!("dists/{dist}/{rest}");
    if dist != distribution(ctx.repo) {
        return plain_not_found(&path, head);
    }
    match render(ctx).await {
        Ok(files) => serve_file(&files, rest, &path, head, headers),
        Err(resp) => resp,
    }
}

// ------------------------------------------------------------------ pool ----

async fn pool(ctx: &Ctx<'_>, path: &str, headers: &HeaderMap, head: bool) -> Response {
    let all = match entries(ctx).await {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let Some(e) = all
        .iter()
        .find(|e| e.deb.pool_path().as_deref() == Some(path))
    else {
        return plain_not_found(path, head);
    };
    let stored =
        super::headers::Stored::new(Some(&e.deb.sha1), &e.row.checksum_sha256, e.row.updated_at);
    if holds(headers, &e.deb.sha1) {
        return super::headers::not_modified(&stored);
    }
    let body = if head {
        Body::empty()
    } else {
        let storage = match ctx
            .state
            .storage_for_repo(&ctx.repo.repo.storage_location())
        {
            Ok(s) => s,
            Err(err) => return NexusError::from(err).into_response(),
        };
        match storage.get_stream(&e.row.storage_key).await {
            Ok(s) => Body::from_stream(s),
            Err(err) => return NexusError::from(err).into_response(),
        }
    };
    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(super::apt::DEB_CONTENT_TYPE),
    );
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(e.row.size_bytes.max(0)),
    );
    super::headers::apply(resp, &stored, None)
}

// ------------------------------------------------------------- snapshots ----

async fn snapshot(ctx: &Ctx<'_>, id: &str) -> Response {
    let files = match render(ctx).await {
        Ok(f) => f,
        Err(resp) => return resp,
    };
    let dist = distribution(ctx.repo);
    let mut tx = match ctx.state.db.begin().await {
        Ok(t) => t,
        Err(e) => return db_error(e),
    };
    let cleared = arsenal_store::query(
        "DELETE FROM nexus_apt_snapshots WHERE repository_id = $1 AND snapshot_id = $2",
    )
    .bind(ctx.repo.repo.id)
    .bind(id)
    .execute(&mut *tx)
    .await;
    if let Err(e) = cleared {
        return db_error(e);
    }
    for (rest, content) in &files {
        let r = arsenal_store::query(
            "INSERT INTO nexus_apt_snapshots (repository_id, snapshot_id, path, content) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(ctx.repo.repo.id)
        .bind(id)
        .bind(format!("{dist}/{rest}"))
        .bind(content)
        .execute(&mut *tx)
        .await;
        if let Err(e) = r {
            return db_error(e);
        }
    }
    if let Err(e) = tx.commit().await {
        return db_error(e);
    }
    empty(StatusCode::CREATED)
}

async fn drop_snapshot(ctx: &Ctx<'_>, id: &str) -> Response {
    let r = arsenal_store::query(
        "DELETE FROM nexus_apt_snapshots WHERE repository_id = $1 AND snapshot_id = $2",
    )
    .bind(ctx.repo.repo.id)
    .bind(id)
    .execute(&ctx.state.db)
    .await;
    match r {
        Ok(done) if done.rows_affected() > 0 => empty(StatusCode::NO_CONTENT),
        Ok(_) => plain_not_found(&format!("snapshots/{id}"), false),
        Err(e) => db_error(e),
    }
}

async fn frozen(
    ctx: &Ctx<'_>,
    id: &str,
    dist: &str,
    rest: &str,
    head: bool,
    headers: &HeaderMap,
) -> Response {
    let path = format!("snapshots/{id}/dists/{dist}/{rest}");
    let found: arsenal_store::Result<Option<Vec<u8>>> = arsenal_store::query_scalar(
        "SELECT content FROM nexus_apt_snapshots \
         WHERE repository_id = $1 AND snapshot_id = $2 AND path = $3",
    )
    .bind(ctx.repo.repo.id)
    .bind(id)
    .bind(format!("{dist}/{rest}"))
    .fetch_optional(&ctx.state.db)
    .await;
    match found {
        Ok(Some(body)) => {
            let files = HashMap::from([(rest.to_string(), body)]);
            serve_file(&files, rest, &path, head, headers)
        }
        Ok(None) => plain_not_found(&path, head),
        Err(e) => db_error(e),
    }
}

// ---------------------------------------------------------------- upload ----

/// The live rows of the package file `file` in `repository_id`.
async fn rows_named(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    file: &str,
) -> arsenal_store::Result<Vec<Uuid>> {
    arsenal_store::query_scalar(
        "SELECT id FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND right(path, length($2) + 1) = '/' || $2 ORDER BY created_at DESC",
    )
    .bind(repository_id)
    .bind(file)
    .fetch_all(db)
    .await
}

/// `POST /` with the `.deb` as the body.
async fn upload(ctx: &Ctx<'_>, request: Request) -> Response {
    let Some(user) = ctx.principal.user().cloned().map(NexusUser) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let (parts, body) = request.into_parts();
    // The package is read whole to take its control file.
    #[allow(clippy::disallowed_methods)]
    let body = match axum::body::to_bytes(body, MAX_DEB).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let bytes = body.clone();
    let parsed = tokio::task::spawn_blocking(move || Deb::read(&bytes))
        .await
        .ok()
        .flatten();
    let Some(deb) = parsed else {
        return NexusError::plain(StatusCode::BAD_REQUEST, "Invalid Debian package")
            .into_response();
    };
    let (Some(file), Some(pool_path)) = (deb.file_name(), deb.pool_path()) else {
        return NexusError::plain(StatusCode::BAD_REQUEST, "Invalid Debian package")
            .into_response();
    };
    let existing = match rows_named(&ctx.state.db, ctx.repo.repo.id, &file).await {
        Ok(ids) => ids,
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "apt",
        &ctx.repo.repo.key,
        &pool_path,
        !existing.is_empty(),
    ) {
        return refusal;
    }
    if !existing.is_empty() {
        // ALLOW: the stored package makes way.
        if let Err(resp) = super::assets::delete_rows(ctx.state, ctx.repo, &user, &existing).await {
            return resp;
        }
    }
    let uri = format!("/debian/{}/upload", urlencoding::encode(&ctx.repo.repo.key));
    let mut req = match super::npm::request_like(&parts, Method::POST, &uri, body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match HeaderValue::from_str(&file) {
        Ok(v) => {
            req.headers_mut().insert("X-Filename", v);
        }
        Err(_) => {
            return NexusError::plain(StatusCode::BAD_REQUEST, "Invalid Debian package")
                .into_response()
        }
    }
    let resp = match ctx.native.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    if !resp.status().is_success() {
        return match resp.status() {
            s if s.is_server_error() => {
                NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response()
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::PAYLOAD_TOO_LARGE => {
                resp
            }
            _ => {
                NexusError::plain(StatusCode::BAD_REQUEST, "Invalid Debian package").into_response()
            }
        };
    }
    if let Ok(ids) = rows_named(&ctx.state.db, ctx.repo.repo.id, &file).await {
        if let Some(id) = ids.first() {
            keep(&ctx.state.db, *id, &deb.sha256, &deb).await;
        }
    }
    empty(StatusCode::CREATED)
}

// ------------------------------------------------------------ asset model ----

/// The Nexus path of a hosted package row: native
/// `pool/main/<prefix>/<name>/<file>.deb` → `pool/<l>/<name>/<file>.deb`.
pub fn nexus_path(native: &str) -> Option<String> {
    let rest = native.trim_start_matches('/').strip_prefix("pool/main/")?;
    let mut parts = rest.split('/');
    let (_prefix, name, file) = (parts.next()?, parts.next()?, parts.next()?);
    (parts.next().is_none() && file.ends_with(".deb") && !name.is_empty())
        .then(|| format!("/{}", meta::pool_path(name, file)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_parsed() {
        assert_eq!(parse("/"), Some(AptPath::Root));
        assert_eq!(
            parse("/dists/bookworm/Release"),
            Some(AptPath::Dists("bookworm".into(), "Release".into()))
        );
        assert_eq!(
            parse("/dists/bookworm/main/binary-amd64/Packages.gz"),
            Some(AptPath::Dists(
                "bookworm".into(),
                "main/binary-amd64/Packages.gz".into()
            ))
        );
        assert_eq!(
            parse("/pool/a/a/a_1_all.deb"),
            Some(AptPath::Pool("pool/a/a/a_1_all.deb".into()))
        );
        assert_eq!(parse("/snapshots/s1"), Some(AptPath::Snapshot("s1".into())));
        assert_eq!(
            parse("/snapshots/s1/"),
            Some(AptPath::Snapshot("s1".into()))
        );
        assert_eq!(
            parse("/snapshots/s1/dists/bookworm/InRelease"),
            Some(AptPath::SnapshotDists(
                "s1".into(),
                "bookworm".into(),
                "InRelease".into()
            ))
        );
        assert_eq!(
            parse("/snapshots/s1/pool/a/a/a_1_all.deb"),
            Some(AptPath::Pool("pool/a/a/a_1_all.deb".into()))
        );
        assert_eq!(parse("/snapshots/"), None);
        assert_eq!(parse("/gpg-key.asc"), Some(AptPath::Other));
        assert_eq!(parse("/dists/bookworm"), Some(AptPath::Other));
    }

    #[test]
    fn generated_files_have_the_nexus_content_types() {
        assert_eq!(content_type("Release"), "text/plain");
        assert_eq!(content_type("InRelease"), "text/plain");
        assert_eq!(content_type("Release.gpg"), "application/pgp-signature");
        assert_eq!(
            content_type("main/binary-amd64/Packages.gz"),
            "application/x-gzip"
        );
        assert_eq!(
            content_type("main/binary-amd64/Packages.bz2"),
            "application/x-bzip2"
        );
        assert_eq!(
            content_type("main/binary-amd64/Packages.xz"),
            "application/x-xz"
        );
        assert_eq!(
            content_type("main/binary-amd64/Packages.lz4"),
            "application/x-lz4"
        );
    }

    #[test]
    fn native_rows_map_to_the_nexus_pool() {
        assert_eq!(
            nexus_path("pool/main/e/epa/epa_1.2_amd64.deb").as_deref(),
            Some("/pool/e/epa/epa_1.2_amd64.deb")
        );
        assert_eq!(
            nexus_path("/pool/main/libx/libxy/libxy_1_all.deb").as_deref(),
            Some("/pool/l/libxy/libxy_1_all.deb")
        );
        assert_eq!(nexus_path("pool/e/epa/epa_1.2_amd64.deb"), None);
        assert_eq!(nexus_path("pool/main/e/epa/Packages"), None);
    }

    #[test]
    fn put_on_the_root_names_the_method() {
        let r = root_not_allowed(&Method::PUT);
        assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(r.headers()[header::ALLOW], "GET,HEAD,POST");
        assert_eq!(
            r.extensions()
                .get::<hyper::ext::ReasonPhrase>()
                .map(|p| p.as_bytes().to_vec()),
            Some(b"PUT".to_vec())
        );
    }
}
