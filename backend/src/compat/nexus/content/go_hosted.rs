//! Go hosted repositories under `/repository/<r>/` as Nexus serves them
//! (N6.5, REQ-NEXUS-FMT-A-071..075): the parts the native GOPROXY routes do
//! not answer the Nexus way.
//!
//! - Upload: `PUT <module>/@v/<version>.zip` and the root form
//!   `PUT <version>.zip` (module path from the zip's `go.mod`). The zip is
//!   read whole: it must be a module zip with `<module>@<version>/go.mod`,
//!   the version must start with `v` and the path module must be the
//!   go.mod one (`400` otherwise, nothing stored). The write policy is
//!   judged at `<module>/@v/<version>.zip`; then the native routes store the
//!   zip and the go.mod derived from it. `201`, empty body.
//! - Reads: `@v/list` (ascending, no trailing newline), `@latest` and
//!   `.info` are built from the artifact rows with Nexus's types; `.mod` and
//!   `.zip` are the native files with Nexus's types. HEAD answers the GET
//!   headers without a body. A module path with an upper-case letter is not
//!   the `!`-escaped form and is `404`.
//! - The asset model: `<module>/@v/<version>.{zip,mod,info}` per version
//!   (one component named by the escaped module path), plus `@v/list` and
//!   `@latest` once they have been served (migration
//!   **628_nexus_go_served.sql**), all with `go:{}`.

use std::cmp::Ordering;
use std::io::Read;

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde_json::json;
use sha2::Digest;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

use super::assets::AssetRow;

/// The largest module zip read whole (the Go limit is 500 MiB).
const MAX_ZIP: usize = 512 << 20;
/// The largest go.mod taken from a zip.
const MAX_MOD: u64 = 16 << 20;
/// `@v/list`, `@latest` and `.mod` as Nexus sends them.
pub const TEXT_TYPE: &str = "text/plain";
/// `.info` as Nexus sends it.
pub const INFO_TYPE: &str = "application/json";
/// A module zip as Nexus sends it.
pub const ZIP_TYPE: &str = "application/zip";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
}

/// A GOPROXY path below the repository, module still `!`-escaped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoPath {
    List(String),
    Latest(String),
    Info(String, String),
    Mod(String, String),
    Zip(String, String),
    /// `PUT <version>.zip` at the repository root.
    RootZip(String),
}

impl GoPath {
    fn module(&self) -> Option<&str> {
        match self {
            Self::List(m) | Self::Latest(m) => Some(m),
            Self::Info(m, _) | Self::Mod(m, _) | Self::Zip(m, _) => Some(m),
            Self::RootZip(_) => None,
        }
    }
}

/// Parses `path` (leading `/`, decoded) as a GOPROXY path.
pub fn parse(path: &str) -> Option<GoPath> {
    let p = path.trim_start_matches('/');
    if let Some(m) = p.strip_suffix("/@latest") {
        return (!m.is_empty()).then(|| GoPath::Latest(m.to_string()));
    }
    let Some((m, op)) = p.split_once("/@v/") else {
        let v = p.strip_suffix(".zip")?;
        return (!v.is_empty() && !v.contains('/')).then(|| GoPath::RootZip(v.to_string()));
    };
    if m.is_empty() || op.contains('/') {
        return None;
    }
    let m = m.to_string();
    if op == "list" {
        return Some(GoPath::List(m));
    }
    let (v, ext) = op.rsplit_once('.')?;
    if v.is_empty() {
        return None;
    }
    let v = v.to_string();
    match ext {
        "info" => Some(GoPath::Info(m, v)),
        "mod" => Some(GoPath::Mod(m, v)),
        "zip" => Some(GoPath::Zip(m, v)),
        _ => None,
    }
}

/// `example.com/!ep!up` → `example.com/EpUp`; `None` when the path is not
/// in the escaped form (an upper-case letter, a dangling `!`).
pub fn unescape(escaped: &str) -> Option<String> {
    let mut out = String::with_capacity(escaped.len());
    let mut chars = escaped.chars();
    while let Some(c) = chars.next() {
        match c {
            '!' => match chars.next() {
                Some(n) if n.is_ascii_lowercase() => out.push(n.to_ascii_uppercase()),
                _ => return None,
            },
            c if c.is_ascii_uppercase() => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// `example.com/EpUp` → `example.com/!ep!up`.
pub fn escape(module: &str) -> String {
    let mut out = String::with_capacity(module.len() + 4);
    for c in module.chars() {
        if c.is_ascii_uppercase() {
            out.push('!');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether `v` is a Go module version (`v` + semantic version).
pub fn valid_version(v: &str) -> bool {
    v.strip_prefix('v')
        .is_some_and(|s| semver::Version::parse(s).is_ok())
}

/// Go's version order: semantic version, unparseable last by text.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let p = |v: &str| semver::Version::parse(v.trim_start_matches('v')).ok();
    match (p(a), p(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.cmp(b),
    }
}

/// The version `@latest` names: the highest release, else the highest
/// pre-release.
pub fn latest(versions: &[String]) -> Option<&String> {
    let release = |v: &&String| {
        semver::Version::parse(v.trim_start_matches('v')).is_ok_and(|s| s.pre.is_empty())
    };
    versions
        .iter()
        .filter(release)
        .max_by(|a, b| compare_versions(a, b))
        .or_else(|| versions.iter().max_by(|a, b| compare_versions(a, b)))
}

/// The `module` of a go.mod.
pub fn go_mod_module(body: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(body).ok()?;
    text.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("module")?;
        if !rest.starts_with([' ', '\t', '"']) {
            return None;
        }
        let value = rest.split("//").next().unwrap_or(rest).trim();
        let value = value.trim_matches('"');
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// The module zip's `(module, go.mod)` for `version`: the entry
/// `<module>@<version>/go.mod` whose `module` line names that module. With
/// `module` given only that module is looked for.
pub fn module_of_zip(bytes: &[u8], version: &str, module: Option<&str>) -> Option<(String, Bytes)> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let suffix = format!("@{version}/go.mod");
    let names: Vec<String> = archive
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.into_owned()))
        .collect();
    for name in names {
        let Some(prefix) = name.strip_suffix(&suffix) else {
            continue;
        };
        if prefix.is_empty() || module.is_some_and(|m| m != prefix) {
            continue;
        }
        let Ok(file) = archive.by_name(&name) else {
            continue;
        };
        let mut body = Vec::new();
        if file.take(MAX_MOD).read_to_end(&mut body).is_err() {
            continue;
        }
        if go_mod_module(&body).as_deref() == Some(prefix) {
            return Some((prefix.to_string(), Bytes::from(body)));
        }
    }
    None
}

/// `{"Version":..,"Time":..}` as Go writes it.
pub fn info_body(version: &str, at: &DateTime<Utc>) -> String {
    json!({"Version": version, "Time": go_time(at)}).to_string()
}

/// RFC 3339 in UTC with milliseconds.
pub fn go_time(at: &DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Where the native routes store a module zip.
fn native_zip(escaped: &str, version: &str) -> String {
    format!("{escaped}/{version}/{version}.zip")
}

/// Where the native routes store a go.mod.
fn native_mod(escaped: &str, version: &str) -> String {
    format!("{escaped}/{version}/go.mod")
}

/// Answers what the Nexus layer answers itself; gives the request back for
/// the native route otherwise.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    if ctx.repo.kind != NexusType::Hosted {
        return Err(Box::new(request));
    }
    let Some(go) = parse(path) else {
        return Err(Box::new(request));
    };
    match *method {
        Method::PUT => match &go {
            GoPath::Zip(m, v) => Ok(put(ctx, Some(m), v, request).await),
            GoPath::RootZip(v) => Ok(put(ctx, None, v, request).await),
            _ => Err(Box::new(request)),
        },
        Method::GET | Method::HEAD => {
            let head = *method == Method::HEAD;
            let Some(module) = go.module().and_then(unescape) else {
                return Ok(not_found(head));
            };
            Ok(read(ctx, &go, &module, head, request).await)
        }
        _ => Err(Box::new(request)),
    }
}

fn empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(0));
    resp
}

fn not_found(head: bool) -> Response {
    let resp = NexusError::html(StatusCode::NOT_FOUND).into_response();
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn bad_request(text: &str) -> Response {
    NexusError::plain(StatusCode::BAD_REQUEST, text).into_response()
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// A `200` body of `content_type` (no body for HEAD, same length).
fn answer(content_type: &str, body: Bytes, head: bool) -> Response {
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
    resp
}

// ----------------------------------------------------------------- upload ----

/// `PUT <module>/@v/<version>.zip` (`module` escaped) or `PUT <version>.zip`.
async fn put(ctx: &Ctx<'_>, module: Option<&str>, version: &str, request: Request) -> Response {
    let Some(user) = ctx.principal.user().cloned().map(NexusUser) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let (parts, body) = request.into_parts();
    // The zip is read whole to take its go.mod.
    #[allow(clippy::disallowed_methods)]
    let body = match axum::body::to_bytes(body, MAX_ZIP).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    if !valid_version(version) {
        return bad_request(&format!("Invalid module version: {version}"));
    }
    let wanted = match module.map(unescape) {
        Some(None) => return bad_request("Invalid module path"),
        Some(Some(m)) => Some(m),
        None => None,
    };
    let zip_bytes = body.clone();
    let v = version.to_string();
    let found =
        tokio::task::spawn_blocking(move || module_of_zip(&zip_bytes, &v, wanted.as_deref()))
            .await
            .ok()
            .flatten();
    let Some((module, go_mod)) = found else {
        return bad_request("Invalid module zip: no go.mod of the module and version");
    };
    let escaped = escape(&module);
    let nexus_path = format!("{escaped}/@v/{version}.zip");
    let zip_at = native_zip(&escaped, version);
    let exists = match super::policy::current(&ctx.state.db, ctx.repo.repo.id, &zip_at).await {
        Ok(c) => c.is_some(),
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "go",
        &ctx.repo.repo.key,
        &nexus_path,
        exists,
    ) {
        return refusal;
    }
    // ALLOW (or a go.mod left without its zip): the stored files make way.
    if let Err(resp) = drop_stored(ctx, &user, &[&zip_at, &native_mod(&escaped, version)]).await {
        return resp;
    }
    let base = format!(
        "/go/{}/{escaped}/@v/{version}",
        urlencoding::encode(&ctx.repo.repo.key)
    );
    for (ext, bytes) in [("zip", body), ("mod", go_mod)] {
        let req =
            match super::npm::request_like(&parts, Method::PUT, &format!("{base}.{ext}"), bytes) {
                Ok(r) => r,
                Err(resp) => return resp,
            };
        let resp = match ctx.native.clone().oneshot(req).await {
            Ok(r) => r,
            Err(never) => match never {},
        };
        if !resp.status().is_success() {
            return translate_native(resp);
        }
    }
    empty(StatusCode::CREATED)
}

/// Soft-deletes the live rows at the native `paths`.
async fn drop_stored(ctx: &Ctx<'_>, user: &NexusUser, paths: &[&str]) -> Result<(), Response> {
    let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
    let ids: Vec<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND ltrim(path, '/') = ANY($2)",
    )
    .bind(ctx.repo.repo.id)
    .bind(&paths)
    .fetch_all(&ctx.state.db)
    .await
    .map_err(db_error)?;
    if ids.is_empty() {
        return Ok(());
    }
    super::assets::delete_rows(ctx.state, ctx.repo, user, &ids).await
}

/// A native refusal in Nexus terms.
fn translate_native(resp: Response) -> Response {
    match resp.status() {
        s if s.is_server_error() => {
            NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response()
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::PAYLOAD_TOO_LARGE => resp,
        _ => bad_request("Invalid module zip"),
    }
}

// ------------------------------------------------------------------ reads ----

/// The live versions of `module` (unescaped) with their zip upload time.
async fn versions(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    module: &str,
) -> arsenal_store::Result<Vec<(String, DateTime<Utc>)>> {
    let escaped = escape(module);
    let rows: Vec<(Option<String>, String, DateTime<Utc>)> = arsenal_store::query_as(
        "SELECT version, ltrim(path, '/'), created_at FROM artifacts \
         WHERE repository_id = $1 AND name = $2 AND is_deleted = false AND path LIKE '%.zip'",
    )
    .bind(repository_id)
    .bind(module)
    .fetch_all(db)
    .await?;
    let mut out: Vec<(String, DateTime<Utc>)> = rows
        .into_iter()
        .filter_map(|(v, p, at)| {
            let v = v?;
            (p == native_zip(&escaped, &v)).then_some((v, at))
        })
        .collect();
    out.sort_by(|a, b| compare_versions(&a.0, &b.0));
    out.dedup_by(|a, b| a.0 == b.0);
    Ok(out)
}

/// The `@v/list` body: one version per line, ascending, no final newline.
pub fn list_body(versions: &[String]) -> String {
    versions.join("\n")
}

async fn read(ctx: &Ctx<'_>, go: &GoPath, module: &str, head: bool, request: Request) -> Response {
    let found = match versions(&ctx.state.db, ctx.repo.repo.id, module).await {
        Ok(v) => v,
        Err(e) => return db_error(e),
    };
    let time_of = |v: &str| found.iter().find(|(x, _)| x == v).map(|(_, at)| *at);
    let names: Vec<String> = found.iter().map(|(v, _)| v.clone()).collect();
    match go {
        GoPath::List(m) => {
            if names.is_empty() {
                return not_found(head);
            }
            if !head {
                served(ctx, m, "@v/list").await;
            }
            answer(TEXT_TYPE, Bytes::from(list_body(&names)), head)
        }
        GoPath::Latest(m) => {
            let Some(v) = latest(&names) else {
                return not_found(head);
            };
            let at = time_of(v).unwrap_or_else(Utc::now);
            if !head {
                served(ctx, m, "@latest").await;
            }
            answer(TEXT_TYPE, Bytes::from(info_body(v, &at)), head)
        }
        GoPath::Info(_, v) => match time_of(v) {
            Some(at) => answer(INFO_TYPE, Bytes::from(info_body(v, &at)), head),
            None => not_found(head),
        },
        GoPath::Mod(m, v) | GoPath::Zip(m, v) => {
            if time_of(v).is_none() {
                return not_found(head);
            }
            let (ext, ct) = match go {
                GoPath::Mod(..) => ("mod", TEXT_TYPE),
                _ => ("zip", ZIP_TYPE),
            };
            native_file(ctx, m, v, ext, ct, head, request).await
        }
        GoPath::RootZip(_) => not_found(head),
    }
}

/// A `.mod` or `.zip` from the native route, typed the Nexus way.
async fn native_file(
    ctx: &Ctx<'_>,
    escaped: &str,
    version: &str,
    ext: &str,
    content_type: &str,
    head: bool,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let uri = format!(
        "/go/{}/{escaped}/@v/{version}.{ext}",
        urlencoding::encode(&ctx.repo.repo.key)
    );
    let req = match super::npm::request_like(&parts, Method::GET, &uri, Bytes::new()) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let resp = match ctx.native.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    if resp.status() == StatusCode::NOT_FOUND {
        return not_found(head);
    }
    if !resp.status().is_success() {
        return resp;
    }
    let (mut parts, body) = resp.into_parts();
    if let Ok(v) = HeaderValue::from_str(content_type) {
        parts.headers.insert(header::CONTENT_TYPE, v);
    }
    if !head {
        return Response::from_parts(parts, body);
    }
    if !parts.headers.contains_key(header::CONTENT_LENGTH) {
        // The length of a streamed file is only known once it is read: count
        // it frame by frame, holding no more than one frame (#1608).
        let len = streamed_len(body, MAX_ZIP).await.unwrap_or(0);
        parts
            .headers
            .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    }
    Response::from_parts(parts, Body::empty())
}

/// The length of `body`, read frame by frame and dropped as it goes; `None`
/// when the body fails or runs past `max` bytes.
async fn streamed_len(body: Body, max: usize) -> Option<usize> {
    use futures::StreamExt;
    let mut stream = body.into_data_stream();
    let mut len = 0usize;
    while let Some(chunk) = stream.next().await {
        len += chunk.ok()?.len();
        if len > max {
            return None;
        }
    }
    Some(len)
}

/// Records that `<escaped>/<file>` has been served: it is an asset now.
async fn served(ctx: &Ctx<'_>, escaped: &str, file: &str) {
    let r = arsenal_store::query(
        "INSERT INTO nexus_go_served (repository_id, module, file) VALUES ($1, $2, $3) \
         ON CONFLICT (repository_id, module, file) DO UPDATE SET served_at = NOW()",
    )
    .bind(ctx.repo.repo.id)
    .bind(escaped)
    .bind(file)
    .execute(&ctx.state.db)
    .await;
    if let Err(e) = r {
        tracing::warn!(repo = %ctx.repo.repo.key, error = %e, "nexus go: served list not recorded");
    }
}

// ------------------------------------------------------------ asset model ----

/// The Nexus path of a native go row: `<m>/<v>/<v>.zip` →
/// `<m>/@v/<v>.zip`, `<m>/<v>/go.mod` → `<m>/@v/<v>.mod`.
pub fn nexus_path(native: &str, version: &str) -> Option<String> {
    let p = native.trim_start_matches('/');
    if let Some(m) = p.strip_suffix(&format!("/{version}/{version}.zip")) {
        return Some(format!("{m}/@v/{version}.zip"));
    }
    if let Some(m) = p.strip_suffix(&format!("/{version}/go.mod")) {
        return Some(format!("{m}/@v/{version}.mod"));
    }
    None
}

/// The component of a go asset at `path` (Nexus form): the escaped module
/// and the version; `None` for `@v/list` and `@latest`.
pub fn coordinate(path: &str) -> Option<(String, String)> {
    let p = path.trim_start_matches('/');
    let (m, op) = p.split_once("/@v/")?;
    let (v, ext) = op.rsplit_once('.')?;
    matches!(ext, "zip" | "mod" | "info").then(|| (m.to_string(), v.to_string()))
}

fn digests_of(row: &mut AssetRow, body: &[u8]) {
    let mut d = super::assets::Digests::default();
    d.update(body);
    let (md5, sha1, sha512) = d.finish();
    row.checksum_sha256 = hex::encode(sha2::Sha256::digest(body));
    row.checksum_md5 = Some(md5);
    row.checksum_sha1 = Some(sha1);
    row.checksum_sha512 = Some(sha512);
    row.size_bytes = body.len() as i64;
}

/// A generated asset (`.info`, `@v/list`, `@latest`) shaped like `like`.
fn generated(like: &AssetRow, id: Uuid, path: String, body: &[u8], ct: &str) -> AssetRow {
    let mut row = AssetRow {
        id,
        path,
        content_type: ct.to_string(),
        storage_key: String::new(),
        last_downloaded: None,
        attributes: Some(json!({})),
        search_attributes: None,
        content_addressed: false,
        ..like.clone()
    };
    digests_of(&mut row, body);
    row
}

/// The go assets of hosted repository `repository_id` in Nexus form.
pub(crate) async fn asset_rows(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    rows: Vec<AssetRow>,
) -> Vec<AssetRow> {
    let mut out = Vec::with_capacity(rows.len() * 3 / 2);
    // escaped module → (versions, newest zip row)
    let mut modules: std::collections::BTreeMap<String, Vec<AssetRow>> = Default::default();
    for mut row in rows {
        let version = row.version.clone().unwrap_or_default();
        let Some(path) = nexus_path(&row.path, &version) else {
            row.attributes = Some(json!({}));
            out.push(row);
            continue;
        };
        row.path = path;
        row.attributes = Some(json!({}));
        if row.path.ends_with(".zip") {
            row.content_type = ZIP_TYPE.to_string();
            let info = format!("{}.info", row.path.trim_end_matches(".zip"));
            let body = info_body(&version, &row.created_at);
            out.push(generated(
                &row,
                Uuid::new_v5(&row.id, b"nexus-go-info"),
                info,
                body.as_bytes(),
                INFO_TYPE,
            ));
            if let Some((m, _)) = coordinate(&row.path) {
                modules.entry(m).or_default().push(row.clone());
            }
        } else {
            row.content_type = TEXT_TYPE.to_string();
        }
        out.push(row);
    }
    let served: Vec<(String, String, DateTime<Utc>)> = arsenal_store::query_as(
        "SELECT module, file, served_at FROM nexus_go_served WHERE repository_id = $1",
    )
    .bind(repository_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for (module, file, at) in served {
        let Some(zips) = modules.get(&module) else {
            continue;
        };
        let mut names: Vec<String> = zips.iter().filter_map(|z| z.version.clone()).collect();
        names.sort_by(|a, b| compare_versions(a, b));
        let body = match file.as_str() {
            "@v/list" => list_body(&names),
            "@latest" => {
                let Some(v) = latest(&names) else { continue };
                let made = zips
                    .iter()
                    .find(|z| z.version.as_deref() == Some(v.as_str()))
                    .map_or(at, |z| z.created_at);
                info_body(v, &made)
            }
            _ => continue,
        };
        let path = format!("{module}/{file}");
        let mut row = generated(
            &zips[0],
            Uuid::new_v5(&repository_id, path.as_bytes()),
            path,
            body.as_bytes(),
            TEXT_TYPE,
        );
        row.name = module.clone();
        row.version = None;
        row.created_at = at;
        row.updated_at = at;
        out.push(row);
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn gozip(module: &str, version: &str, go_mod_module: &str) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file(format!("{module}@{version}/go.mod"), opts)
            .unwrap();
        w.write_all(format!("module {go_mod_module}\n\ngo 1.20\n").as_bytes())
            .unwrap();
        w.start_file(format!("{module}@{version}/lib.go"), opts)
            .unwrap();
        w.write_all(b"package lib\n").unwrap();
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn paths_parse_into_the_five_endpoints_and_the_root_upload() {
        assert_eq!(
            parse("/a.com/m/@v/list"),
            Some(GoPath::List("a.com/m".into()))
        );
        assert_eq!(
            parse("/a.com/m/@latest"),
            Some(GoPath::Latest("a.com/m".into()))
        );
        assert_eq!(
            parse("/a.com/m/@v/v1.0.0.info"),
            Some(GoPath::Info("a.com/m".into(), "v1.0.0".into()))
        );
        assert_eq!(
            parse("/a.com/m/@v/v1.0.0.mod"),
            Some(GoPath::Mod("a.com/m".into(), "v1.0.0".into()))
        );
        assert_eq!(
            parse("/a.com/m/@v/v1.0.0.zip"),
            Some(GoPath::Zip("a.com/m".into(), "v1.0.0".into()))
        );
        assert_eq!(parse("/v1.1.0.zip"), Some(GoPath::RootZip("v1.1.0".into())));
        assert_eq!(parse("/a.com/v1.1.0.zip"), None);
        assert_eq!(parse("/a.com/m/@v/v1.0.0.txt"), None);
        assert_eq!(parse("/a.com/m/@v/x/v1.zip"), None);
    }

    #[test]
    fn escaping_round_trips_and_refuses_upper_case() {
        assert_eq!(escape("example.com/EpUp"), "example.com/!ep!up");
        assert_eq!(
            unescape("example.com/!ep!up").as_deref(),
            Some("example.com/EpUp")
        );
        assert_eq!(unescape("example.com/EpUp"), None);
        assert_eq!(unescape("example.com/x!"), None);
        assert_eq!(
            unescape("example.com/epup").as_deref(),
            Some("example.com/epup")
        );
    }

    #[test]
    fn versions_sort_semantically_and_latest_prefers_releases() {
        let mut v: Vec<String> = ["v1.10.0", "v1.0.0", "v1.2.0"].map(String::from).to_vec();
        v.sort_by(|a, b| compare_versions(a, b));
        assert_eq!(list_body(&v), "v1.0.0\nv1.2.0\nv1.10.0");
        assert_eq!(latest(&v).unwrap(), "v1.10.0");
        let pre: Vec<String> = ["v1.0.0", "v2.0.0-rc.1"].map(String::from).to_vec();
        assert_eq!(latest(&pre).unwrap(), "v1.0.0");
        let only_pre: Vec<String> = ["v2.0.0-rc.1"].map(String::from).to_vec();
        assert_eq!(latest(&only_pre).unwrap(), "v2.0.0-rc.1");
        assert!(latest(&[]).is_none());
        assert!(valid_version("v1.2.0"));
        assert!(!valid_version("1.2.0"));
        assert!(!valid_version("vx"));
    }

    #[test]
    fn the_go_mod_comes_from_the_module_zip() {
        let z = gozip("example.com/EpUp", "v1.0.0", "example.com/EpUp");
        let (m, body) = module_of_zip(&z, "v1.0.0", None).unwrap();
        assert_eq!(m, "example.com/EpUp");
        assert_eq!(&body[..], b"module example.com/EpUp\n\ngo 1.20\n");
        assert!(module_of_zip(&z, "v1.0.0", Some("example.com/EpUp")).is_some());
        assert!(module_of_zip(&z, "v1.0.0", Some("example.com/other")).is_none());
        assert!(module_of_zip(&z, "v3.0.0", None).is_none());
        // a go.mod naming another module is no module zip
        let z = gozip("example.com/a", "v1.0.0", "example.com/b");
        assert!(module_of_zip(&z, "v1.0.0", None).is_none());
        assert!(module_of_zip(b"not a zip", "v1.0.0", None).is_none());
    }

    #[test]
    fn go_mod_module_reads_the_module_line() {
        assert_eq!(
            go_mod_module(b"module a.com/x\n").as_deref(),
            Some("a.com/x")
        );
        assert_eq!(
            go_mod_module(b"module \"a.com/x\" // c\n").as_deref(),
            Some("a.com/x")
        );
        assert_eq!(go_mod_module(b"modulex a\n"), None);
    }

    #[test]
    fn info_has_exactly_version_and_time() {
        let at = DateTime::parse_from_rfc3339("2026-11-26T10:00:00.5Z")
            .unwrap()
            .with_timezone(&Utc);
        let v: serde_json::Value = serde_json::from_str(&info_body("v1.0.0", &at)).unwrap();
        assert_eq!(
            v,
            json!({"Version": "v1.0.0", "Time": "2026-11-26T10:00:00.500Z"})
        );
    }

    #[test]
    fn native_paths_map_onto_the_goproxy_layout() {
        assert_eq!(
            nexus_path("example.com/!ep!up/v1.0.0/v1.0.0.zip", "v1.0.0").as_deref(),
            Some("example.com/!ep!up/@v/v1.0.0.zip")
        );
        assert_eq!(
            nexus_path("/a.com/m/v1.0.0/go.mod", "v1.0.0").as_deref(),
            Some("a.com/m/@v/v1.0.0.mod")
        );
        assert_eq!(nexus_path("a.com/m/v1.0.0/other", "v1.0.0"), None);
        assert_eq!(
            coordinate("/a.com/m/@v/v1.0.0.info"),
            Some(("a.com/m".into(), "v1.0.0".into()))
        );
        assert_eq!(coordinate("/a.com/m/@v/list"), None);
        assert_eq!(coordinate("/a.com/m/@latest"), None);
    }

    fn row(path: &str, version: &str) -> AssetRow {
        let at = Utc::now();
        AssetRow {
            id: Uuid::new_v4(),
            path: path.into(),
            name: "a.com/m".into(),
            version: Some(version.into()),
            size_bytes: 3,
            checksum_sha256: "x".into(),
            checksum_md5: None,
            checksum_sha1: None,
            checksum_sha512: None,
            content_type: "application/octet-stream".into(),
            storage_key: "k".into(),
            created_at: at,
            updated_at: at,
            uploader: Some("admin".into()),
            uploader_ip: None,
            last_downloaded: None,
            attributes: None,
            search_attributes: None,
            content_addressed: false,
        }
    }

    #[test]
    fn a_generated_asset_carries_the_digests_of_its_body() {
        let z = row("a.com/m/v1.0.0/v1.0.0.zip", "v1.0.0");
        let g = generated(&z, Uuid::new_v5(&z.id, b"i"), "p".into(), b"abc", INFO_TYPE);
        assert_eq!(g.size_bytes, 3);
        assert_eq!(
            g.checksum_sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            g.checksum_sha1.as_deref(),
            Some("a9993e364706816aba3e25717850c26c9cd0d89d")
        );
        assert_eq!(g.attributes, Some(json!({})));
        assert!(crate::compat::nexus::content::pypi::is_sidecar(g.id));
    }

    #[tokio::test]
    async fn a_streamed_length_counts_every_frame_up_to_the_cap() {
        let frames = futures::stream::iter(
            ["ab", "cde", "f"].map(|s| Ok::<_, std::io::Error>(Bytes::from(s))),
        );
        assert_eq!(streamed_len(Body::from_stream(frames), 6).await, Some(6));
        assert_eq!(streamed_len(Body::from("abcdef"), 5).await, None);
        assert_eq!(streamed_len(Body::empty(), 0).await, Some(0));
        let failing =
            futures::stream::iter([Ok(Bytes::from("ab")), Err(std::io::Error::other("cut"))]);
        assert_eq!(streamed_len(Body::from_stream(failing), 16).await, None);
    }
}
