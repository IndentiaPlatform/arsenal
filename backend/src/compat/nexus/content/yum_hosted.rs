//! yum repositories under `/repository/<r>/` as Nexus serves them (N6.8,
//! REQ-NEXUS-FMT-A-104..108).
//!
//! - Hosted upload: `PUT <path>` with the file as the body, read whole.
//!   `.rpm` paths above `yum.repodataDepth` are refused (`400`, the Nexus
//!   text, under every deploy policy); `deployPolicy: STRICT` refuses any
//!   other path (`400 Invalid path for a Yum repository`). Then the write
//!   policy; the file is stored at its path and the RPM header fields kept
//!   (migration **632_nexus_yum.sql**). `200`, empty body.
//! - Hosted reads: the stored file (`application/x-rpm` for RPMs), `DELETE`
//!   `200`/`404`. `<dir>/repodata/` exists only where `<dir>` is exactly
//!   `repodataDepth` levels deep: `repomd.xml` and the hash-named
//!   `primary`/`filelists`/`other` `.xml.gz` of every RPM below `<dir>`,
//!   rendered from the rows. Hosted repositories are not signed.
//! - A group of hosted yum repositories merges their RPMs into its own
//!   `repodata/` (signed with `yumSigning.keypair` as `repomd.xml.asc`) and
//!   serves the members' files; other groups stay native.
//! - A proxy's `repodata/repomd.xml` is parsed and written out again with
//!   the Nexus XML declaration; every proxied or grouped file gets the
//!   Content-Type Nexus gives its extension.

use std::collections::{HashMap, HashSet};

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::assets::AssetRow;
use super::nuget_hosted::{store_bytes, StoredFile};
use super::rubygems_hosted::{db_error, document, empty, plain_not_found};
use super::yum_meta::{self as meta, Listed, Rpm};

/// The largest file read whole at upload.
const MAX_UPLOAD: usize = 1 << 30;
/// The largest proxied `repomd.xml` re-serialised.
const MAX_REPOMD: usize = 64 << 20;
/// An RPM as Nexus sends it.
pub const RPM_TYPE: &str = "application/x-rpm";
const XML_TYPE: &str = "application/xml";
const GZIP_TYPE: &str = "application/x-gzip";
const SIG_TYPE: &str = "application/pgp-signature";
/// The text of a non-RPM path under `deployPolicy: STRICT`.
pub const INVALID_PATH: &str = "Invalid path for a Yum repository";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
}

/// Whether `path` names an RPM.
pub fn is_rpm(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".rpm")
}

/// `(<dir>, <file>)` of a path below a `repodata/` directory.
pub fn repodata_of(path: &str) -> Option<(String, String)> {
    let p = path.trim_start_matches('/');
    let (dir, file) = match p.strip_prefix("repodata/") {
        Some(file) => ("", file),
        None => p.split_once("/repodata/")?,
    };
    (!file.is_empty() && !file.contains('/')).then(|| (dir.to_string(), file.to_string()))
}

/// The number of directory levels of `dir` (`""` is the root).
fn levels(dir: &str) -> usize {
    if dir.is_empty() {
        0
    } else {
        dir.split('/').count()
    }
}

/// The refusal text of an upload to `path` (no leading `/`), if any.
pub fn upload_refusal(path: &str, depth: u32, strict: bool) -> Option<String> {
    if !is_rpm(path) {
        return strict.then(|| INVALID_PATH.to_string());
    }
    let rpm_depth = path.matches('/').count();
    (rpm_depth < depth as usize).then(|| {
        format!(
            "Uploading RPMs above the configured depth is not allowed. Repodata depth set to \
             {depth}, RPM depth is lower ({rpm_depth})"
        )
    })
}

/// The Content-Type Nexus gives a yum file by its extension.
pub fn content_type(path: &str) -> Option<&'static str> {
    let p = path.to_ascii_lowercase();
    let by_ext = [
        (".rpm", RPM_TYPE),
        (".xml", XML_TYPE),
        (".gz", GZIP_TYPE),
        (".bz2", "application/x-bzip2"),
        (".xz", "application/x-xz"),
        (".yaml", "text/x-yaml"),
        (".asc", SIG_TYPE),
    ];
    by_ext
        .iter()
        .find(|(ext, _)| p.ends_with(ext))
        .map(|(_, t)| *t)
}

fn repodata_depth(repo: &Resolved) -> u32 {
    repo.block_value("yum", "repodataDepth")
        .and_then(|v| v.as_u64())
        .and_then(|d| u32::try_from(d).ok())
        .unwrap_or(0)
}

fn strict(repo: &Resolved) -> bool {
    repo.block_str("yum", "deployPolicy")
        .is_some_and(|p| p.eq_ignore_ascii_case("STRICT"))
}

/// Answers what the Nexus layer answers itself for a yum repository; gives
/// the request back for the native route otherwise.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let read = matches!(*method, Method::GET | Method::HEAD);
    let head = *method == Method::HEAD;
    match ctx.repo.kind {
        NexusType::Hosted => Ok(match method.as_str() {
            "PUT" => upload(ctx, path, request).await,
            "DELETE" => delete(ctx, path).await,
            _ if read => hosted_read(ctx, path, head, request).await,
            _ => return Err(Box::new(request)),
        }),
        NexusType::Group if read => {
            let members = match members(ctx).await {
                Some(Ok(m)) => m,
                Some(Err(resp)) => return Ok(resp),
                None => return Err(Box::new(request)),
            };
            Ok(group_read(ctx, &members, path, head, request).await)
        }
        NexusType::Proxy if read && repodata_of(path).is_some_and(|(_, f)| f == "repomd.xml") => {
            Ok(proxy_repomd(ctx, path, head, request).await)
        }
        _ => Err(Box::new(request)),
    }
}

/// A proxied or grouped file read natively gets the Nexus Content-Type of
/// its extension.
pub(crate) fn finish_read(
    repo: &Resolved,
    method: &Method,
    path: &str,
    mut response: Response,
) -> Response {
    if repo.kind == NexusType::Hosted
        || !matches!(*method, Method::GET | Method::HEAD)
        || response.status() != StatusCode::OK
    {
        return response;
    }
    if let Some(t) = content_type(path) {
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(t));
    }
    response
}

// ------------------------------------------------------------------ rows ----

/// A live artifact row of a yum repository.
#[derive(Debug, Clone, arsenal_store::FromRow)]
struct Row {
    id: Uuid,
    path: String,
    size_bytes: i64,
    checksum_sha256: String,
    storage_key: String,
    content_type: String,
    updated_at: DateTime<Utc>,
}

macro_rules! row_select {
    ($rest:literal) => {
        concat!(
            "SELECT id, path, size_bytes, checksum_sha256, storage_key, content_type, updated_at \
             FROM artifacts WHERE repository_id = $1 AND is_deleted = false ",
            $rest
        )
    };
}

async fn row_at(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<Row>> {
    let bare = path.trim_start_matches('/');
    arsenal_store::query_as(row_select!(
        "AND path IN ($2, '/' || $2) ORDER BY updated_at DESC LIMIT 1"
    ))
    .bind(repository_id)
    .bind(bare)
    .fetch_optional(db)
    .await
}

async fn rpm_rows(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
) -> arsenal_store::Result<Vec<Row>> {
    arsenal_store::query_as(row_select!(
        "AND lower(path) LIKE '%.rpm' ORDER BY ltrim(path, '/'), id"
    ))
    .bind(repository_id)
    .fetch_all(db)
    .await
}

/// One RPM with its row.
struct Entry {
    rpm: Rpm,
    row: Row,
}

impl Entry {
    fn path(&self) -> &str {
        self.row.path.trim_start_matches('/')
    }
}

/// The kept header fields of `ids`, by artifact, as of the sha256 kept.
async fn kept(db: &arsenal_store::StorePool, ids: &[Uuid]) -> HashMap<Uuid, (String, Rpm)> {
    arsenal_store::query_as::<_, (Uuid, String, serde_json::Value)>(
        "SELECT artifact_id, sha256, rpm FROM nexus_yum_rpms WHERE artifact_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await
    .unwrap_or_default()
    .into_iter()
    .filter_map(|(id, sha256, rpm)| Some((id, (sha256, serde_json::from_value(rpm).ok()?))))
    .collect()
}

/// Every RPM of `repo` with its header fields, read from the package the
/// first time and kept.
async fn entries(state: &SharedState, repo: &Resolved) -> Result<Vec<Entry>, Response> {
    let rows = rpm_rows(&state.db, repo.repo.id).await.map_err(db_error)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let kept = kept(&state.db, &ids).await;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let cached = kept
            .get(&row.id)
            .filter(|(sha256, _)| sha256.eq_ignore_ascii_case(&row.checksum_sha256))
            .map(|(_, rpm)| rpm.clone());
        let rpm = match cached {
            Some(r) => Some(r),
            None => read_stored(state, repo, &row).await,
        };
        if let Some(rpm) = rpm {
            out.push(Entry { rpm, row });
        }
    }
    Ok(out)
}

/// Reads a stored package for its header and keeps it.
async fn read_stored(state: &SharedState, repo: &Resolved, row: &Row) -> Option<Rpm> {
    let storage = state.storage_for_repo(&repo.repo.storage_location()).ok()?;
    let bytes = match storage.get(&row.storage_key).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(artifact = %row.id, error = %e, "nexus yum: package unreadable");
            return None;
        }
    };
    let rpm = tokio::task::spawn_blocking(move || Rpm::read(&bytes))
        .await
        .ok()
        .flatten()?;
    keep(&state.db, row.id, &row.checksum_sha256, &rpm).await;
    Some(rpm)
}

async fn keep(db: &arsenal_store::StorePool, artifact_id: Uuid, sha256: &str, rpm: &Rpm) {
    let r = arsenal_store::query(
        "INSERT INTO nexus_yum_rpms (artifact_id, sha256, rpm) VALUES ($1, $2, $3) \
         ON CONFLICT (artifact_id) DO UPDATE SET sha256 = EXCLUDED.sha256, rpm = EXCLUDED.rpm",
    )
    .bind(artifact_id)
    .bind(sha256)
    .bind(serde_json::to_value(rpm).unwrap_or_default())
    .execute(db)
    .await;
    if let Err(e) = r {
        tracing::warn!(artifact = %artifact_id, error = %e, "nexus yum: header not kept");
    }
}

// ----------------------------------------------------------------- reads ----

/// The stored file at `path` of `repo`, `None` when there is none.
async fn serve_stored(
    state: &SharedState,
    repo: &Resolved,
    path: &str,
    head: bool,
    request: &mut Request,
) -> Option<Response> {
    let row = match row_at(&state.db, repo.repo.id, path).await {
        Ok(Some(r)) => r,
        Ok(None) => return None,
        Err(e) => return Some(db_error(e)),
    };
    let stored = match super::headers::stored(&state.db, repo.repo.id, path).await {
        Ok(Some(s)) => s,
        Ok(None) => return None,
        Err(e) => return Some(db_error(e)),
    };
    if super::headers::Conditions::take(request).fresh(&stored) {
        return Some(super::headers::not_modified(&stored));
    }
    let body = if head {
        Body::empty()
    } else {
        let storage = match state.storage_for_repo(&repo.repo.storage_location()) {
            Ok(s) => s,
            Err(err) => return Some(NexusError::from(err).into_response()),
        };
        match storage.get_stream(&row.storage_key).await {
            Ok(s) => Body::from_stream(s),
            Err(err) => return Some(NexusError::from(err).into_response()),
        }
    };
    let mut resp = Response::new(body);
    let ct = if is_rpm(path) {
        RPM_TYPE.to_string()
    } else {
        row.content_type.clone()
    };
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&ct) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    Some(super::headers::apply(
        resp,
        &stored,
        repo.content_disposition().as_deref(),
    ))
}

async fn hosted_read(ctx: &Ctx<'_>, path: &str, head: bool, mut request: Request) -> Response {
    let bare = path.trim_start_matches('/');
    if let Some((dir, file)) = repodata_of(path) {
        if levels(&dir) != repodata_depth(ctx.repo) as usize || file == "repomd.xml.asc" {
            return plain_not_found(bare, head);
        }
        let all = match entries(ctx.state, ctx.repo).await {
            Ok(a) => a,
            Err(resp) => return resp,
        };
        let listed = listed_below(&all, &dir);
        return serve_repodata(&listed, &file, None, bare, head, request.headers()).await;
    }
    match serve_stored(ctx.state, ctx.repo, path, head, &mut request).await {
        Some(resp) => resp,
        None => plain_not_found(bare, head),
    }
}

/// The RPMs below `dir`, listed relative to it.
fn listed_below(all: &[Entry], dir: &str) -> Vec<Listed> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    all.iter()
        .filter_map(|e| {
            let location = e.path().strip_prefix(prefix.as_str())?;
            Some(listed(e, location))
        })
        .collect()
}

fn listed(e: &Entry, location: &str) -> Listed {
    Listed {
        rpm: e.rpm.clone(),
        location: location.to_string(),
        sha256: e.row.checksum_sha256.to_ascii_lowercase(),
        size: e.row.size_bytes.max(0) as u64,
        time: e.row.updated_at.timestamp(),
    }
}

/// `file` of the repodata of `listed`, signed with `signing` (keypair,
/// passphrase) when it is `repomd.xml.asc`.
async fn serve_repodata(
    listed: &[Listed],
    file: &str,
    signing: Option<(String, Option<String>)>,
    path: &str,
    head: bool,
    headers: &HeaderMap,
) -> Response {
    if listed.is_empty() {
        return plain_not_found(path, head);
    }
    let at = listed.iter().map(|l| l.time).max().unwrap_or(0);
    let md = meta::render(listed, at);
    let (body, ct) = if file == "repomd.xml.asc" {
        let Some((keypair, pass)) = signing else {
            return plain_not_found(path, head);
        };
        let text = md.repomd.clone();
        let date = DateTime::from_timestamp(at, 0).unwrap_or_else(Utc::now);
        let signed = tokio::task::spawn_blocking(move || {
            super::apt_meta::Signer::new(&keypair, pass.as_deref())?
                .at(date)
                .detached(text.as_bytes())
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        match signed {
            Ok(sig) => (sig.into_bytes(), SIG_TYPE),
            Err(e) => {
                tracing::warn!(error = %e, "nexus yum: repomd.xml not signed");
                return plain_not_found(path, head);
            }
        }
    } else {
        match md.file(file) {
            Some(b) => (b, content_type(file).unwrap_or(XML_TYPE)),
            None => return plain_not_found(path, head),
        }
    };
    let etag = super::rubygems_meta::sha1_hex(&body);
    document(headers, ct, body, etag, head)
}

// ----------------------------------------------------------------- group ----

/// The members of a group made of hosted yum repositories only (`None` for
/// any other group: the native group answers).
async fn members(ctx: &Ctx<'_>) -> Option<Result<Vec<Resolved>, Response>> {
    let mut out = Vec::new();
    for name in ctx.repo.members() {
        match handlers::find(ctx.state, name).await {
            Ok(Some(m)) if m.format == "yum" && m.kind == NexusType::Hosted => out.push(m),
            Ok(_) => return None,
            Err(e) => return Some(Err(e.into_response())),
        }
    }
    Some(Ok(out))
}

async fn group_read(
    ctx: &Ctx<'_>,
    members: &[Resolved],
    path: &str,
    head: bool,
    mut request: Request,
) -> Response {
    let bare = path.trim_start_matches('/');
    if let Some((dir, file)) = repodata_of(path) {
        if !dir.is_empty() {
            return plain_not_found(bare, head);
        }
        let mut listed = Vec::new();
        let mut seen = HashSet::new();
        for m in members {
            let all = match entries(ctx.state, m).await {
                Ok(a) => a,
                Err(resp) => return resp,
            };
            for e in &all {
                // The first member holding a path wins.
                if seen.insert(e.path().to_string()) {
                    listed.push(self::listed(e, e.path()));
                }
            }
        }
        let signing = ctx.repo.block_str("yumSigning", "keypair").map(|k| {
            let pass = ctx.repo.block_str("yumSigning", "passphrase");
            (k, pass)
        });
        return serve_repodata(&listed, &file, signing, bare, head, request.headers()).await;
    }
    for m in members {
        if let Some(resp) = serve_stored(ctx.state, m, path, head, &mut request).await {
            return resp;
        }
    }
    plain_not_found(bare, head)
}

// ----------------------------------------------------------------- proxy ----

/// A proxy's `repomd.xml`: fetched natively, parsed and written out again.
async fn proxy_repomd(ctx: &Ctx<'_>, path: &str, head: bool, request: Request) -> Response {
    let Some(target) =
        super::dispatch::native_target("yum", &Method::GET, &ctx.repo.repo.key, path)
    else {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    };
    let (parts, _) = request.into_parts();
    let req = match super::npm::request_like(&parts, Method::GET, &target, Bytes::new()) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let resp = match ctx.native.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    if super::proxy::is_upstream_failure(resp.status()) {
        return super::dispatch::upstream_failure("yum", &Method::GET);
    }
    if resp.status() != StatusCode::OK {
        return resp;
    }
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: the upstream repomd.xml, capped at MAX_REPOMD (64 MiB) (#1608)
    let upstream = match axum::body::to_bytes(resp.into_body(), MAX_REPOMD).await {
        Ok(b) => b,
        Err(_) => return NexusError::html(StatusCode::BAD_GATEWAY).into_response(),
    };
    let Some(body) = meta::reserialize(&upstream) else {
        return NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response();
    };
    let etag = super::rubygems_meta::sha1_hex(&body);
    document(&parts.headers, XML_TYPE, body, etag, head)
}

// ---------------------------------------------------------------- writes ----

/// `PUT <path>` on a hosted repository.
async fn upload(ctx: &Ctx<'_>, path: &str, request: Request) -> Response {
    let Some(user_id) = ctx.principal.user().map(|u| u.user_id) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let bare = path.trim_start_matches('/');
    if bare.is_empty() || bare.ends_with('/') {
        return NexusError::plain(StatusCode::BAD_REQUEST, INVALID_PATH).into_response();
    }
    if let Some(text) = upload_refusal(bare, repodata_depth(ctx.repo), strict(ctx.repo)) {
        return NexusError::plain(StatusCode::BAD_REQUEST, text).into_response();
    }
    let existing = match row_at(&ctx.state.db, ctx.repo.repo.id, bare).await {
        Ok(r) => r,
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "yum",
        &ctx.repo.repo.key,
        bare,
        existing.is_some(),
    ) {
        return refusal;
    }
    #[allow(clippy::disallowed_methods)]
    let body = match axum::body::to_bytes(request.into_body(), MAX_UPLOAD).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let rpm = if is_rpm(bare) {
        let bytes = body.clone();
        tokio::task::spawn_blocking(move || Rpm::read(&bytes))
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    let file_name = bare.rsplit('/').next().unwrap_or(bare);
    let version = rpm.as_ref().map(Rpm::component_version);
    let guessed = mime_guess::from_path(file_name)
        .first_raw()
        .unwrap_or("application/octet-stream");
    let file = StoredFile {
        path: bare,
        name: rpm.as_ref().map_or(file_name, |r| r.name.as_str()),
        version: version.as_deref(),
        content_type: if is_rpm(bare) { RPM_TYPE } else { guessed },
    };
    let sha256 = meta::sha256_hex(&body);
    let id = match store_bytes(ctx.state, ctx.repo, "yum", user_id, &file, body).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if let Some(rpm) = &rpm {
        keep(&ctx.state.db, id, &sha256, rpm).await;
    }
    empty(StatusCode::OK)
}

/// `DELETE <path>` on a hosted repository.
async fn delete(ctx: &Ctx<'_>, path: &str) -> Response {
    let bare = path.trim_start_matches('/');
    let Some(user) = ctx
        .principal
        .user()
        .cloned()
        .map(crate::compat::nexus::auth::NexusUser)
    else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let row = match row_at(&ctx.state.db, ctx.repo.repo.id, bare).await {
        Ok(Some(r)) => r,
        Ok(None) => return plain_not_found(bare, false),
        Err(e) => return db_error(e),
    };
    if let Err(resp) = super::assets::delete_rows(ctx.state, ctx.repo, &user, &[row.id]).await {
        return resp;
    }
    empty(StatusCode::OK)
}

// ------------------------------------------------------------ asset model ----

/// Hosted yum rows with their RPM's name, `<version>-<release>` and
/// architecture (in `search_attributes`), for the component model.
pub(crate) async fn asset_rows(
    db: &arsenal_store::StorePool,
    mut rows: Vec<AssetRow>,
) -> Vec<AssetRow> {
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    if ids.is_empty() {
        return rows;
    }
    let kept = kept(db, &ids).await;
    for row in &mut rows {
        if let Some((_, rpm)) = kept.get(&row.id) {
            row.name = rpm.name.clone();
            row.version = Some(rpm.component_version());
            row.search_attributes = Some(json!({ "architecture": rpm.arch }));
        }
    }
    rows
}

/// The architecture of a yum asset row, when its RPM is known.
pub fn architecture(row: &AssetRow) -> Option<String> {
    row.search_attributes
        .as_ref()?
        .get("architecture")?
        .as_str()
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repodata_paths_are_split() {
        assert_eq!(
            repodata_of("/repodata/repomd.xml"),
            Some((String::new(), "repomd.xml".into()))
        );
        assert_eq!(
            repodata_of("/el/repodata/abc-primary.xml.gz"),
            Some(("el".into(), "abc-primary.xml.gz".into()))
        );
        assert_eq!(
            repodata_of("/el/sub/repodata/repomd.xml"),
            Some(("el/sub".into(), "repomd.xml".into()))
        );
        assert_eq!(repodata_of("/el/x.rpm"), None);
        assert_eq!(repodata_of("/repodata/"), None);
        assert_eq!(levels(""), 0);
        assert_eq!(levels("el/sub"), 2);
    }

    #[test]
    fn uploads_follow_depth_and_deploy_policy() {
        assert_eq!(
            upload_refusal("a-1.rpm", 1, true).as_deref(),
            Some(
                "Uploading RPMs above the configured depth is not allowed. Repodata depth set \
                 to 1, RPM depth is lower (0)"
            )
        );
        assert_eq!(
            upload_refusal("a-1.rpm", 1, false),
            upload_refusal("a-1.rpm", 1, true)
        );
        assert_eq!(
            upload_refusal("el/notes.txt", 1, true).as_deref(),
            Some(INVALID_PATH)
        );
        assert_eq!(upload_refusal("el/notes.txt", 1, false), None);
        assert_eq!(upload_refusal("el/renamed.RPM", 1, true), None);
        assert_eq!(upload_refusal("el/a/b/x.rpm", 1, true), None);
        assert_eq!(upload_refusal("x.rpm", 0, false), None);
        assert_eq!(upload_refusal("notes.txt", 0, false), None);
    }

    #[test]
    fn files_have_the_nexus_content_types() {
        for (p, t) in [
            ("Packages/a-1.noarch.rpm", RPM_TYPE),
            ("repodata/repomd.xml", XML_TYPE),
            ("repodata/abc-primary.xml", XML_TYPE),
            ("repodata/abc-primary.xml.gz", GZIP_TYPE),
            ("repodata/abc-modules.yaml.gz", GZIP_TYPE),
            ("repodata/abc-primary.xml.bz2", "application/x-bzip2"),
            ("repodata/abc-primary.xml.xz", "application/x-xz"),
            ("repodata/abc-modules.yaml", "text/x-yaml"),
            ("repodata/repomd.xml.asc", SIG_TYPE),
        ] {
            assert_eq!(content_type(p), Some(t), "{p}");
        }
        assert_eq!(content_type("README"), None);
    }

    fn entry(path: &str) -> Entry {
        Entry {
            rpm: Rpm {
                name: "a".into(),
                ..Rpm::default()
            },
            row: Row {
                id: Uuid::nil(),
                path: path.into(),
                size_bytes: 3,
                checksum_sha256: "AB".into(),
                storage_key: String::new(),
                content_type: RPM_TYPE.into(),
                updated_at: DateTime::from_timestamp(9, 0).unwrap(),
            },
        }
    }

    #[test]
    fn listing_is_relative_to_the_repodata_directory() {
        let all = [
            entry("el/a.rpm"),
            entry("el/sub/a.rpm"),
            entry("other/a.rpm"),
        ];
        let l = listed_below(&all, "el");
        assert_eq!(
            l.iter().map(|l| l.location.as_str()).collect::<Vec<_>>(),
            ["a.rpm", "sub/a.rpm"]
        );
        assert_eq!(l[0].sha256, "ab");
        assert_eq!(l[0].time, 9);
        assert_eq!(listed_below(&all, "").len(), 3);
    }

    #[test]
    fn architecture_comes_from_the_kept_header() {
        let mut row = AssetRow {
            id: Uuid::nil(),
            path: "a.rpm".into(),
            name: "a".into(),
            version: None,
            size_bytes: 0,
            checksum_sha256: String::new(),
            checksum_md5: None,
            checksum_sha1: None,
            checksum_sha512: None,
            content_type: String::new(),
            storage_key: String::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            uploader: None,
            uploader_ip: None,
            last_downloaded: None,
            attributes: None,
            search_attributes: None,
            content_addressed: false,
        };
        assert_eq!(architecture(&row), None);
        row.search_attributes = Some(json!({"architecture": "noarch"}));
        assert_eq!(architecture(&row).as_deref(), Some("noarch"));
    }
}
