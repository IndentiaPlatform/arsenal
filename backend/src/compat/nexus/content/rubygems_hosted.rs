//! RubyGems hosted and group repositories under `/repository/<r>/` as Nexus
//! serves them (N6.7, REQ-NEXUS-FMT-A-090..095).
//!
//! - Publish: `POST api/v1/gems` with the raw `.gem`. The gem's own
//!   `metadata.gz` names it; the write policy is judged at `gems/<file>`
//!   (ALLOW drops the stored gem first), the native push stores it, and the
//!   answer is `201` with no body.
//! - `gems/<file>`: the stored gem, `ETag` its sha1, `Last-Modified`,
//!   `If-None-Match` → `304`; unknown → `404` with the path as text.
//!   `DELETE` soft-deletes it (`204`, also when it is missing).
//! - `specs.4.8.gz` (every release), `latest_specs.4.8.gz` (newest release
//!   per name and platform), `prerelease_specs.4.8.gz`, the quick gemspecs
//!   `quick/Marshal.4.8/<gem>.gemspec.rz`, `api/v1/dependencies` (Marshal)
//!   and the compact index (`info/<name>`, `versions`) are rendered from the
//!   gem rows and each gem's metadata, kept in migration
//!   **630_nexus_rubygems_specs.sql** (filled at publish, or lazily from
//!   storage for gems that came another way).
//! - A group whose members are all hosted rubygems repositories merges them
//!   (the first member per version wins); other groups stay native.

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
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::rubygems_meta::{self as meta, Gem, Index};

/// The largest gem read whole at publish.
const MAX_GEM: usize = 512 << 20;
const OCTET: &str = "application/octet-stream";
const GZIP: &str = "application/gzip";
const TEXT: &str = "text/plain";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
}

/// A RubyGems path below the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GemPath {
    Push,
    Gem(String),
    Index(Index),
    QuickSpec(String),
    Dependencies,
    Info(String),
    Versions,
}

/// Parses `path` (decoded, leading `/`).
pub fn parse(path: &str) -> Option<GemPath> {
    let p = path.trim_start_matches('/');
    if p == "api/v1/gems" {
        return Some(GemPath::Push);
    }
    if p == "api/v1/dependencies" || p == "api/v1/dependencies.bin" {
        return Some(GemPath::Dependencies);
    }
    if p == "versions" {
        return Some(GemPath::Versions);
    }
    if let Some(i) = Index::of_file(p) {
        return Some(GemPath::Index(i));
    }
    let single = |s: &str| (!s.is_empty() && !s.contains('/')).then(|| s.to_string());
    if let Some(f) = p.strip_prefix("gems/") {
        return f
            .ends_with(".gem")
            .then(|| single(f))
            .flatten()
            .map(GemPath::Gem);
    }
    if let Some(f) = p.strip_prefix("quick/Marshal.4.8/") {
        return f
            .strip_suffix(".gemspec.rz")
            .and_then(single)
            .map(GemPath::QuickSpec);
    }
    if let Some(n) = p.strip_prefix("info/") {
        return single(n).map(GemPath::Info);
    }
    None
}

/// Answers what the Nexus layer answers itself; gives the request back for
/// the native route otherwise.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(gp) = parse(path) else {
        return Err(Box::new(request));
    };
    match (ctx.repo.kind, method.clone(), &gp) {
        (NexusType::Hosted, Method::POST, GemPath::Push) => Ok(push(ctx, request).await),
        (NexusType::Hosted, Method::DELETE, GemPath::Gem(file)) => Ok(delete(ctx, file).await),
        (NexusType::Hosted | NexusType::Group, Method::GET | Method::HEAD, _) => {
            let Some(sources) = sources(ctx).await else {
                return Err(Box::new(request));
            };
            let sources = match sources {
                Ok(s) => s,
                Err(resp) => return Ok(resp),
            };
            let head = *method == Method::HEAD;
            Ok(read(ctx, &sources, &gp, head, request).await)
        }
        _ => Err(Box::new(request)),
    }
}

// ---------------------------------------------------------------- answers ----

pub(super) fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

pub(super) fn plain_not_found(text: &str, head: bool) -> Response {
    let resp = NexusError::plain(StatusCode::NOT_FOUND, text).into_response();
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

pub(super) fn empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp
}

/// Whether the client's `If-None-Match` names `etag` (quoted).
pub(super) fn holds(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|list| {
            list.split(',')
                .map(str::trim)
                .any(|t| t == "*" || t.strip_prefix("W/").unwrap_or(t).trim_matches('"') == etag)
        })
}

/// A generated document: `200` with `ETag` (or `304` when the client holds it).
pub(super) fn document(
    headers: &HeaderMap,
    content_type: &str,
    body: Vec<u8>,
    etag: String,
    head: bool,
) -> Response {
    let quoted = format!("\"{etag}\"");
    if holds(headers, &etag) {
        let mut resp = empty(StatusCode::NOT_MODIFIED);
        if let Ok(v) = HeaderValue::from_str(&quoted) {
            resp.headers_mut().insert(header::ETAG, v);
        }
        return resp;
    }
    let len = body.len();
    let mut resp = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    if let Ok(v) = HeaderValue::from_str(&quoted) {
        h.insert(header::ETAG, v);
    }
    resp
}

// ----------------------------------------------------------------- sources ----

/// A hosted repository gems come from.
#[derive(Clone)]
struct Source {
    id: Uuid,
    location: crate::storage::StorageLocation,
}

impl Source {
    fn of(r: &Resolved) -> Self {
        Self {
            id: r.repo.id,
            location: r.repo.storage_location(),
        }
    }
}

/// The hosted repositories `ctx.repo` shows: itself, or every member of a
/// group made of hosted rubygems repositories only (`None` for any other
/// group: the native group answers).
async fn sources(ctx: &Ctx<'_>) -> Option<Result<Vec<Source>, Response>> {
    if ctx.repo.kind != NexusType::Group {
        return Some(Ok(vec![Source::of(ctx.repo)]));
    }
    let mut out = Vec::new();
    for name in ctx.repo.members() {
        match handlers::find(ctx.state, name).await {
            Ok(Some(m)) if m.format == "rubygems" && m.kind == NexusType::Hosted => {
                out.push(Source::of(&m))
            }
            Ok(_) => return None,
            Err(e) => return Some(Err(e.into_response())),
        }
    }
    Some(Ok(out))
}

/// A `.gem` artifact row.
#[derive(Debug, Clone, arsenal_store::FromRow)]
struct Row {
    id: Uuid,
    size_bytes: i64,
    checksum_sha256: String,
    storage_key: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// One gem with where it lives.
#[derive(Clone)]
struct Entry {
    gem: Gem,
    sha1: String,
    row: Row,
    source: Source,
}

async fn rows_of(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
) -> arsenal_store::Result<Vec<Row>> {
    arsenal_store::query_as(
        "SELECT id, size_bytes, checksum_sha256, storage_key, created_at, updated_at \
         FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND lower(path) LIKE '%.gem' ORDER BY created_at",
    )
    .bind(repository_id)
    .fetch_all(db)
    .await
}

/// Every gem of `sources`, the first source per file name winning.
async fn entries(state: &SharedState, sources: &[Source]) -> Result<Vec<Entry>, Response> {
    let mut out: Vec<Entry> = Vec::new();
    for source in sources {
        let rows = rows_of(&state.db, source.id).await.map_err(db_error)?;
        for e in describe(state, source, rows).await {
            let file = e.gem.file_name();
            if !out.iter().any(|o| o.gem.file_name() == file) {
                out.push(e);
            }
        }
    }
    Ok(out)
}

/// The rows of one source with their gem metadata, read from the gem the
/// first time and kept.
async fn describe(state: &SharedState, source: &Source, rows: Vec<Row>) -> Vec<Entry> {
    if rows.is_empty() {
        return Vec::new();
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let kept: HashMap<Uuid, (String, serde_json::Value, String)> =
        arsenal_store::query_as::<_, (Uuid, String, serde_json::Value, String)>(
            "SELECT artifact_id, sha256, spec, sha1 FROM nexus_rubygems_specs \
             WHERE artifact_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(id, sha256, spec, sha1)| (id, (sha256, spec, sha1)))
        .collect();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let cached = kept.get(&row.id).and_then(|(sha256, spec, sha1)| {
            if !sha256.eq_ignore_ascii_case(&row.checksum_sha256) {
                return None;
            }
            serde_json::from_value::<Gem>(spec.clone())
                .ok()
                .map(|g| (g, sha1.clone()))
        });
        let found = match cached {
            Some(c) => Some(c),
            None => read_stored(state, source, &row).await,
        };
        if let Some((gem, sha1)) = found {
            out.push(Entry {
                gem,
                sha1,
                row,
                source: source.clone(),
            });
        }
    }
    out
}

/// Reads a stored gem for its metadata and keeps it.
async fn read_stored(state: &SharedState, source: &Source, row: &Row) -> Option<(Gem, String)> {
    let storage = state.storage_for_repo(&source.location).ok()?;
    let bytes = match storage.get(&row.storage_key).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(artifact = %row.id, error = %e, "nexus rubygems: gem unreadable");
            return None;
        }
    };
    let (gem, sha1) =
        tokio::task::spawn_blocking(move || Some((meta::gem_of(&bytes)?, meta::sha1_hex(&bytes))))
            .await
            .ok()
            .flatten()?;
    keep(&state.db, row.id, &row.checksum_sha256, &gem, &sha1).await;
    Some((gem, sha1))
}

async fn keep(
    db: &arsenal_store::StorePool,
    artifact_id: Uuid,
    sha256: &str,
    gem: &Gem,
    sha1: &str,
) {
    let spec = serde_json::to_value(gem).unwrap_or_default();
    let r = arsenal_store::query(
        "INSERT INTO nexus_rubygems_specs (artifact_id, sha256, spec, sha1) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (artifact_id) DO UPDATE \
         SET sha256 = EXCLUDED.sha256, spec = EXCLUDED.spec, sha1 = EXCLUDED.sha1",
    )
    .bind(artifact_id)
    .bind(sha256)
    .bind(spec)
    .bind(sha1)
    .execute(db)
    .await;
    if let Err(e) = r {
        tracing::warn!(artifact = %artifact_id, error = %e, "nexus rubygems: spec not kept");
    }
}

// ------------------------------------------------------------------ reads ----

async fn read(
    ctx: &Ctx<'_>,
    sources: &[Source],
    gp: &GemPath,
    head: bool,
    request: Request,
) -> Response {
    let all = match entries(ctx.state, sources).await {
        Ok(e) => e,
        Err(resp) => return resp,
    };
    let headers = request.headers();
    match gp {
        GemPath::Gem(file) => match all.iter().find(|e| e.gem.file_name() == *file) {
            Some(e) => serve_gem(ctx.state, e, headers, head).await,
            None => plain_not_found(&format!("gems/{file}"), head),
        },
        GemPath::Index(index) => {
            let gems: Vec<Gem> = all.iter().map(|e| e.gem.clone()).collect();
            let body = meta::gzip(&meta::specs_index(&meta::select(&gems, *index)));
            let etag = meta::sha1_hex(&body);
            document(headers, GZIP, body, etag, head)
        }
        GemPath::QuickSpec(full) => match all.iter().find(|e| e.gem.full_name() == *full) {
            Some(e) => {
                let body = meta::deflate(&meta::quick_spec(&e.gem));
                let etag = meta::sha1_hex(&body);
                document(headers, OCTET, body, etag, head)
            }
            None => plain_not_found(&format!("quick/Marshal.4.8/{full}.gemspec.rz"), head),
        },
        GemPath::Dependencies => {
            let wanted = meta::requested_gems(request.uri().query());
            let mut gems: Vec<&Gem> = all
                .iter()
                .map(|e| &e.gem)
                .filter(|g| wanted.contains(&g.name))
                .collect();
            gems.sort_by(|a, b| {
                a.name
                    .cmp(&b.name)
                    .then_with(|| meta::compare_versions(&a.version, &b.version))
            });
            let body = meta::dependencies(&gems);
            let etag = meta::sha1_hex(&body);
            document(headers, OCTET, body, etag, head)
        }
        GemPath::Info(name) => {
            let versions: Vec<(&Gem, &str)> = all
                .iter()
                .filter(|e| e.gem.name == *name)
                .map(|e| (&e.gem, e.row.checksum_sha256.as_str()))
                .collect();
            if versions.is_empty() {
                return plain_not_found(&format!("info/{name}"), head);
            }
            let body = meta::info_body(&versions);
            let etag = meta::md5_hex(body.as_bytes());
            document(headers, TEXT, body.into_bytes(), etag, head)
        }
        GemPath::Versions => {
            let body = versions_body(&all);
            let etag = meta::md5_hex(body.as_bytes());
            document(headers, TEXT, body.into_bytes(), etag, head)
        }
        GemPath::Push => plain_not_found("api/v1/gems", head),
    }
}

/// The compact-index `versions` file of `all`.
fn versions_body(all: &[Entry]) -> String {
    let created = all
        .iter()
        .map(|e| e.row.created_at)
        .min()
        .unwrap_or_else(Utc::now);
    let mut by_name: HashMap<&str, Vec<(&Gem, &str)>> = HashMap::new();
    for e in all {
        by_name
            .entry(e.gem.name.as_str())
            .or_default()
            .push((&e.gem, e.row.checksum_sha256.as_str()));
    }
    let infos: Vec<(String, Vec<String>, String)> = by_name
        .into_iter()
        .map(|(name, mut versions)| {
            versions.sort_by(|a, b| meta::compare_versions(&a.0.version, &b.0.version));
            let info = meta::info_body(&versions);
            let mut listed: Vec<String> = Vec::new();
            for (g, _) in &versions {
                let v = if g.platform == "ruby" {
                    g.version.clone()
                } else {
                    format!("{}-{}", g.version, g.platform)
                };
                if !listed.contains(&v) {
                    listed.push(v);
                }
            }
            (name.to_string(), listed, info)
        })
        .collect();
    meta::versions_body(
        &created.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        &infos,
    )
}

/// The stored gem, with the Nexus read headers.
async fn serve_gem(state: &SharedState, e: &Entry, headers: &HeaderMap, head: bool) -> Response {
    let stored =
        super::headers::Stored::new(Some(&e.sha1), &e.row.checksum_sha256, e.row.updated_at);
    if holds(headers, &e.sha1) {
        return super::headers::not_modified(&stored);
    }
    let body = if head {
        Body::empty()
    } else {
        let storage = match state.storage_for_repo(&e.source.location) {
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
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(OCTET));
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(e.row.size_bytes.max(0)),
    );
    super::headers::apply(resp, &stored, None)
}

// ------------------------------------------------------------------ writes ----

/// The live native rows of the gem file `file` in `repository_id`.
async fn rows_named(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    file: &str,
) -> arsenal_store::Result<Vec<Uuid>> {
    arsenal_store::query_scalar(
        "SELECT id FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND (ltrim(path, '/') = $2 OR right(path, length($2) + 1) = '/' || $2)",
    )
    .bind(repository_id)
    .bind(file)
    .fetch_all(db)
    .await
}

async fn delete(ctx: &Ctx<'_>, file: &str) -> Response {
    let Some(user) = ctx.principal.user().cloned().map(NexusUser) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let ids = match rows_named(&ctx.state.db, ctx.repo.repo.id, file).await {
        Ok(ids) => ids,
        Err(e) => return db_error(e),
    };
    if !ids.is_empty() {
        if let Err(resp) = super::assets::delete_rows(ctx.state, ctx.repo, &user, &ids).await {
            return resp;
        }
    }
    empty(StatusCode::NO_CONTENT)
}

/// `POST api/v1/gems`.
async fn push(ctx: &Ctx<'_>, request: Request) -> Response {
    let Some(user) = ctx.principal.user().cloned().map(NexusUser) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let (parts, body) = request.into_parts();
    // The gem is read whole to take its metadata.
    #[allow(clippy::disallowed_methods)]
    let body = match axum::body::to_bytes(body, MAX_GEM).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let bytes = body.clone();
    let parsed =
        tokio::task::spawn_blocking(move || Some((meta::gem_of(&bytes)?, meta::sha1_hex(&bytes))))
            .await
            .ok()
            .flatten();
    let Some((gem, sha1)) = parsed else {
        return NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response();
    };
    let file = gem.file_name();
    let existing = match rows_named(&ctx.state.db, ctx.repo.repo.id, &file).await {
        Ok(ids) => ids,
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "rubygems",
        &ctx.repo.repo.key,
        &format!("gems/{file}"),
        !existing.is_empty(),
    ) {
        return refusal;
    }
    if !existing.is_empty() {
        // ALLOW: the stored gem makes way.
        if let Err(resp) = super::assets::delete_rows(ctx.state, ctx.repo, &user, &existing).await {
            return resp;
        }
    }
    let uri = format!(
        "/gems/{}/api/v1/gems",
        urlencoding::encode(&ctx.repo.repo.key)
    );
    let req = match super::npm::request_like(&parts, Method::POST, &uri, body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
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
            _ => NexusError::plain(StatusCode::BAD_REQUEST, "Invalid gem").into_response(),
        };
    }
    if let Ok(ids) = rows_named(&ctx.state.db, ctx.repo.repo.id, &file).await {
        let sha256: Option<String> = arsenal_store::query_scalar(
            "SELECT checksum_sha256 FROM artifacts WHERE id = ANY($1) ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&ids)
        .fetch_optional(&ctx.state.db)
        .await
        .ok()
        .flatten();
        if let (Some(id), Some(sha256)) = (ids.first(), sha256) {
            keep(&ctx.state.db, *id, &sha256, &gem, &sha1).await;
        }
    }
    empty(StatusCode::CREATED)
}

// ------------------------------------------------------------ asset model ----

/// The Nexus path of a native gem row: `<name>/<version>/<file>.gem` →
/// `gems/<file>.gem`.
pub fn nexus_path(native: &str) -> Option<String> {
    let p = native.trim_start_matches('/');
    let file = p.rsplit('/').next()?;
    (p.contains('/') && file.ends_with(".gem")).then(|| format!("gems/{file}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_parsed() {
        assert_eq!(parse("/api/v1/gems"), Some(GemPath::Push));
        assert_eq!(
            parse("/gems/a-1.0.gem"),
            Some(GemPath::Gem("a-1.0.gem".into()))
        );
        assert_eq!(parse("/gems/a/b.gem"), None);
        assert_eq!(parse("/specs.4.8.gz"), Some(GemPath::Index(Index::Specs)));
        assert_eq!(
            parse("/prerelease_specs.4.8.gz"),
            Some(GemPath::Index(Index::Prerelease))
        );
        assert_eq!(
            parse("/quick/Marshal.4.8/a-1.0.gemspec.rz"),
            Some(GemPath::QuickSpec("a-1.0".into()))
        );
        assert_eq!(parse("/api/v1/dependencies"), Some(GemPath::Dependencies));
        assert_eq!(parse("/info/a"), Some(GemPath::Info("a".into())));
        assert_eq!(parse("/versions"), Some(GemPath::Versions));
        assert_eq!(parse("/names"), None);
    }

    #[test]
    fn native_rows_map_to_gems_paths() {
        assert_eq!(
            nexus_path("/a/1.0/a-1.0.gem").as_deref(),
            Some("gems/a-1.0.gem")
        );
        assert_eq!(nexus_path("a-1.0.gem"), None);
        assert_eq!(nexus_path("a/1.0/a.txt"), None);
    }

    #[test]
    fn if_none_match_is_compared_unquoted() {
        let mut h = HeaderMap::new();
        h.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"abc\""));
        assert!(holds(&h, "abc"));
        assert!(!holds(&h, "abd"));
        assert!(!holds(&HeaderMap::new(), "abc"));
        let resp = document(&h, TEXT, b"x".to_vec(), "abc".into(), false);
        assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
        let resp = document(&HeaderMap::new(), TEXT, b"x".to_vec(), "abc".into(), true);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_LENGTH], "1");
        assert_eq!(resp.headers()[header::ETAG], "\"abc\"");
    }
}
