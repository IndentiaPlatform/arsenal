//! Conan repositories under `/repository/<r>/` as Nexus serves them (N7.1,
//! REQ-NEXUS-FMT-B-005, 007..010, 048).
//!
//! The native handler (`/conan/<r>/...`) serves the v2 revision API. On top
//! of it this layer answers what Nexus answers differently:
//!
//! - HEAD on the v2 revision API (also the unprefixed `/conans/...` form) and
//!   on the v1 `search` routes: `404` ([`crate::compat::nexus::head::rule`]);
//! - `v2/ping`: `404` page, on a group `400`;
//! - the recipe-level `v2/conans/<n>/<v>/<u>/<c>/search` (packages of the
//!   latest recipe revision), which the native handler lacks;
//! - a group reads its members in order through the native routes, the
//!   first member answering `200` wins (proxies included);
//! - the v1 file layout of a hosted repository (`v1/conans/<n>/<v>/<u>/<c>
//!   [/packages/<pid>]/<file>`): `PUT` stores the raw bytes at that path
//!   (`200`, empty), `GET` serves them, `digest` names the manifest under the
//!   Nexus `conans/<u>/<n>/<v>/<c>` layout, `download_urls` is `404`, v1
//!   searches find nothing (`{"results":[]}`, `{}`). v1 files never appear
//!   in the v2 API.
//! - A successful v2 file `PUT` answers `200` with an empty body; a `.py`
//!   file is served as `text/x-python`.

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::head::{self, HeadRule};
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::nuget::repo_base;
use super::nuget_hosted::{store_bytes, StoredFile};

const JSON: &str = "application/json";
const PYTHON: &str = "text/x-python";
/// The largest v1 file read whole on upload.
const MAX_V1_FILE: usize = 512 << 20;
/// The largest native JSON document read to find a recipe's latest revision.
const MAX_DOC: usize = 1 << 20;

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
    pub base_url: &'a str,
}

/// A recipe reference `<n>/<v>/<u>/<c>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    pub name: String,
    pub version: String,
    pub user: String,
    pub channel: String,
}

impl Recipe {
    fn of(segs: &[&str]) -> Option<Self> {
        match segs {
            [n, v, u, c] if [n, v, u, c].iter().all(|s| !s.is_empty()) => Some(Self {
                name: n.to_string(),
                version: v.to_string(),
                user: u.to_string(),
                channel: c.to_string(),
            }),
            _ => None,
        }
    }

    /// The Nexus v1 layout `conans/<u>/<n>/<v>/<c>` (user first).
    fn nexus_dir(&self) -> String {
        format!(
            "conans/{}/{}/{}/{}",
            self.user, self.name, self.version, self.channel
        )
    }
}

/// A conan path the Nexus layer answers itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConanPath {
    V2Ping,
    /// `v2/conans/<recipe>/search`: the packages of the latest revision.
    RecipeSearch(Recipe),
    /// `v1/conans/search`.
    V1Search,
    /// `v1/conans/<recipe>/search`.
    V1RecipeSearch,
    /// `v1/conans/<recipe>[/packages/<pid>]/digest`.
    V1Digest(Recipe, Option<String>),
    /// `v1/conans/<recipe>[/packages/<pid>]/download_urls`.
    V1DownloadUrls,
    /// A v1 recipe or package file (`file` is the path below the repository,
    /// no leading `/`).
    V1File(String),
}

/// `path` with the unprefixed `/conans/...` form moved under `/v2`.
pub fn v2_alias(path: &str) -> String {
    match path.strip_prefix("/conans/") {
        Some(rest) => format!("/v2/conans/{rest}"),
        None => path.to_string(),
    }
}

/// Parses `path` (decoded, leading `/`, the `/conans/` alias resolved).
pub fn parse(path: &str) -> Option<ConanPath> {
    let p = path.trim_start_matches('/');
    if p == "v2/ping" {
        return Some(ConanPath::V2Ping);
    }
    let segs: Vec<&str> = p.split('/').collect();
    match segs.as_slice() {
        ["v2", "conans", r @ .., "search"] if r.len() == 4 => {
            Recipe::of(r).map(ConanPath::RecipeSearch)
        }
        ["v1", "conans", "search"] => Some(ConanPath::V1Search),
        ["v1", "conans", rest @ ..] => v1(p, rest),
        _ => None,
    }
}

fn v1(path: &str, rest: &[&str]) -> Option<ConanPath> {
    let recipe = Recipe::of(rest.get(..4)?)?;
    let (pid, tail) = match &rest[4..] {
        ["packages", pid, tail @ ..] if !pid.is_empty() => (Some(pid.to_string()), tail),
        tail => (None, tail),
    };
    match tail {
        ["search"] if pid.is_none() => Some(ConanPath::V1RecipeSearch),
        ["digest"] => Some(ConanPath::V1Digest(recipe, pid)),
        ["download_urls"] => Some(ConanPath::V1DownloadUrls),
        [file] if !file.is_empty() && *file != "packages" => {
            Some(ConanPath::V1File(path.to_string()))
        }
        _ => None,
    }
}

/// The native path below the native mount of `raw_path` (as sent, leading
/// `/`): the unprefixed `/conans/` form is the v2 API.
pub fn native_path(raw_path: &str) -> String {
    v2_alias(raw_path)
}

/// The Nexus content type of a conan file, `None` to keep the native one.
pub fn content_type(path: &str) -> Option<&'static str> {
    if path.ends_with(".py") {
        Some(PYTHON)
    } else if path.ends_with(".txt") {
        Some("text/plain")
    } else if path.ends_with(".tgz") {
        Some("application/gzip")
    } else {
        None
    }
}

fn empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp
}

fn html(status: StatusCode, head: bool) -> Response {
    let resp = NexusError::html(status).into_response();
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn json_answer(doc: &Value, head: bool) -> Response {
    let body = doc.to_string().into_bytes();
    let len = body.len();
    let mut resp = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    resp
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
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
    if head {
        if let HeadRule::Fixed(status) = head::rule("conan", path) {
            return Ok(html(status, true));
        }
    }
    let path = v2_alias(path);
    let kind = ctx.repo.kind;
    let read = matches!(*method, Method::GET | Method::HEAD);
    let parsed = parse(&path);
    match (parsed, kind, read) {
        (Some(ConanPath::V2Ping), NexusType::Group, true) => {
            return Ok(html(StatusCode::BAD_REQUEST, head))
        }
        (Some(ConanPath::V2Ping), _, true) => return Ok(html(StatusCode::NOT_FOUND, head)),
        (Some(ConanPath::RecipeSearch(r)), NexusType::Hosted | NexusType::Proxy, true) => {
            let (parts, _) = request.into_parts();
            return Ok(recipe_search(ctx, &parts, &ctx.repo.repo.key, &r).await);
        }
        (Some(ConanPath::V1Search), NexusType::Hosted, true) => {
            return Ok(json_answer(&json!({"results": []}), head))
        }
        (Some(ConanPath::V1RecipeSearch), NexusType::Hosted, true) => {
            return Ok(json_answer(&json!({}), head))
        }
        (Some(ConanPath::V1Digest(r, pid)), NexusType::Hosted, true) => {
            return Ok(digest(ctx, &path, &r, pid.as_deref(), head).await)
        }
        (Some(ConanPath::V1DownloadUrls | ConanPath::V1Digest(..)), NexusType::Hosted, _) => {
            return Ok(html(StatusCode::NOT_FOUND, head))
        }
        (Some(ConanPath::V1File(file)), NexusType::Hosted, true) => {
            return Ok(v1_read(ctx, &file, head).await)
        }
        (Some(ConanPath::V1File(file)), NexusType::Hosted, false) if *method == Method::PUT => {
            return Ok(v1_upload(ctx, &file, request).await)
        }
        _ => {}
    }
    if kind == NexusType::Group
        && read
        && path.starts_with("/v2/conans/")
        && path != "/v2/conans/search"
    {
        let (parts, _) = request.into_parts();
        return Ok(group_read(ctx, &parts, &path, head).await);
    }
    Err(Box::new(request))
}

// ------------------------------------------------------------ v2 reads ----

/// `GET /conan/<key><sub>` on the native router.
async fn native_get(
    ctx: &Ctx<'_>,
    parts: &axum::http::request::Parts,
    key: &str,
    sub: &str,
) -> Response {
    let uri = format!("/conan/{}{}", urlencoding::encode(key), sub);
    let req = match super::npm::request_like(parts, Method::GET, &uri, Bytes::new()) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match ctx.native.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    }
}

/// The base of a recipe in the v2 API.
fn recipe_base(r: &Recipe) -> String {
    format!(
        "/v2/conans/{}/{}/{}/{}",
        urlencoding::encode(&r.name),
        urlencoding::encode(&r.version),
        urlencoding::encode(&r.user),
        urlencoding::encode(&r.channel)
    )
}

/// The `revision` of a native `latest` document.
fn revision_of(body: &[u8]) -> Option<String> {
    let doc: Value = serde_json::from_slice(body).ok()?;
    doc.get("revision")?.as_str().map(str::to_string)
}

/// The packages of the latest revision of `r` on the repository `key`:
/// its `latest`, then that revision's `search`.
async fn recipe_search(
    ctx: &Ctx<'_>,
    parts: &axum::http::request::Parts,
    key: &str,
    r: &Recipe,
) -> Response {
    let base = recipe_base(r);
    let latest = native_get(ctx, parts, key, &format!("{base}/latest")).await;
    if latest.status() != StatusCode::OK {
        return latest;
    }
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: the `latest` revision document (JSON), capped at MAX_DOC (1 MiB) (#1608)
    let body = match axum::body::to_bytes(latest.into_body(), MAX_DOC).await {
        Ok(b) => b,
        Err(_) => return html(StatusCode::NOT_FOUND, false),
    };
    let Some(rev) = revision_of(&body) else {
        return html(StatusCode::NOT_FOUND, false);
    };
    let sub = format!("{base}/revisions/{}/search", urlencoding::encode(&rev));
    native_get(ctx, parts, key, &sub).await
}

/// A group read: its members in order, the first `200` wins.
async fn group_read(
    ctx: &Ctx<'_>,
    parts: &axum::http::request::Parts,
    path: &str,
    head: bool,
) -> Response {
    let search = parse(path);
    let mut last = None;
    for m in ctx.repo.members() {
        match handlers::find(ctx.state, m).await {
            Ok(Some(r)) if r.format == "conan" && r.online() => {}
            _ => continue,
        }
        let resp = match &search {
            Some(ConanPath::RecipeSearch(r)) => recipe_search(ctx, parts, m, r).await,
            _ => native_get(ctx, parts, m, path).await,
        };
        if resp.status() == StatusCode::OK {
            let resp = finish_read(&Method::GET, path, resp).await;
            return if head { head::mirror(resp).await } else { resp };
        }
        last.get_or_insert(resp);
    }
    match last {
        Some(resp) if head => head::mirror(resp).await,
        Some(resp) => resp,
        None => html(StatusCode::NOT_FOUND, head),
    }
}

/// A revision time as Nexus writes it: UTC with millisecond precision and
/// a `Z` suffix. Anything unparsable is kept.
pub fn nexus_time(t: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(t)
        .map(|d| {
            d.with_timezone(&chrono::Utc)
                .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                .to_string()
        })
        .unwrap_or_else(|_| t.to_string())
}

/// `doc` with every revision `time` (the document's own and those of its
/// `revisions`) in the Nexus form.
pub fn nexus_times(mut doc: Value) -> Value {
    fn fix(v: &mut Value) {
        if let Some(t) = v.get("time").and_then(Value::as_str).map(nexus_time) {
            v["time"] = Value::String(t);
        }
    }
    fix(&mut doc);
    if let Some(revs) = doc.get_mut("revisions").and_then(Value::as_array_mut) {
        revs.iter_mut().for_each(fix);
    }
    doc
}

/// The reference a `revisions` document names: `("reference",
/// "<n>/<v>@<u>/<c>")` for a recipe, `("packageReference",
/// "<ref>#<rrev>:<pid>")` for a package. A `_/_` user and channel are left
/// out, as conan writes them.
pub fn reference_of(path: &str) -> Option<(&'static str, String)> {
    let p = path.trim_matches('/');
    let segs: Vec<&str> = p.split('/').collect();
    let reference = |n: &str, v: &str, u: &str, c: &str| {
        if u == "_" && c == "_" {
            format!("{n}/{v}")
        } else {
            format!("{n}/{v}@{u}/{c}")
        }
    };
    match segs.as_slice() {
        ["v2", "conans", n, v, u, c, "revisions"] => Some(("reference", reference(n, v, u, c))),
        ["v2", "conans", n, v, u, c, "revisions", rr, "packages", pid, "revisions"] => Some((
            "packageReference",
            format!("{}#{rr}:{pid}", reference(n, v, u, c)),
        )),
        _ => None,
    }
}

/// Whether `path` is a `latest` or `revisions` document.
fn is_revision_doc(path: &str) -> bool {
    let p = path.trim_end_matches('/');
    p.starts_with("/v2/conans/") && (p.ends_with("/latest") || p.ends_with("/revisions"))
}

/// A conan read as Nexus sends it: the Nexus content type of a file and
/// Nexus revision times.
pub async fn finish_read(method: &Method, path: &str, mut response: Response) -> Response {
    if !matches!(*method, Method::GET | Method::HEAD) || response.status() != StatusCode::OK {
        return response;
    }
    let path = v2_alias(path);
    if path.contains("/files/") {
        if let Some(ct) = content_type(&path) {
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
        }
        return response;
    }
    if !is_revision_doc(&path) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a revision-list document (JSON), capped at MAX_DOC (1 MiB) (#1608)
    let Ok(bytes) = axum::body::to_bytes(body, MAX_DOC).await
    else {
        return html(StatusCode::INTERNAL_SERVER_ERROR, false);
    };
    let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    let mut doc = nexus_times(doc);
    if let (Some((key, reference)), Some(obj)) = (reference_of(&path), doc.as_object_mut()) {
        obj.entry(key).or_insert(Value::String(reference));
    }
    let out = doc.to_string();
    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(out.len()));
    Response::from_parts(parts, Body::from(out))
}

/// A conan write as Nexus answers it: a stored v2 file is `200`, empty.
pub fn finish_write(method: &Method, response: Response) -> Response {
    if *method == Method::PUT && response.status().is_success() {
        return empty(StatusCode::OK);
    }
    response
}

// ------------------------------------------------------------- v1 files ----

#[derive(arsenal_store::FromRow)]
struct Row {
    size_bytes: i64,
    storage_key: String,
}

async fn row_at(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<Row>> {
    arsenal_store::query_as(
        "SELECT size_bytes, storage_key FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false LIMIT 1",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_optional(db)
    .await
}

async fn v1_read(ctx: &Ctx<'_>, file: &str, head: bool) -> Response {
    let row = match row_at(&ctx.state.db, ctx.repo.repo.id, file).await {
        Ok(Some(r)) => r,
        Ok(None) => return html(StatusCode::NOT_FOUND, head),
        Err(e) => return db_error(e),
    };
    let body = if head {
        Body::empty()
    } else {
        let storage = match ctx
            .state
            .storage_for_repo(&ctx.repo.repo.storage_location())
        {
            Ok(s) => s,
            Err(e) => return NexusError::from(e).into_response(),
        };
        match storage.get_stream(&row.storage_key).await {
            Ok(s) => Body::from_stream(s),
            Err(e) => return NexusError::from(e).into_response(),
        }
    };
    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(file).unwrap_or("application/octet-stream")),
    );
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    resp
}

async fn v1_upload(ctx: &Ctx<'_>, file: &str, request: Request) -> Response {
    let Some(user_id) = ctx.principal.user().map(|u| u.user_id) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let existing = match row_at(&ctx.state.db, ctx.repo.repo.id, file).await {
        Ok(r) => r,
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "conan",
        &ctx.repo.repo.key,
        file,
        existing.is_some(),
    ) {
        return refusal;
    }
    #[allow(clippy::disallowed_methods)]
    let body = match axum::body::to_bytes(request.into_body(), MAX_V1_FILE).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let segs: Vec<&str> = file.split('/').collect();
    let stored = StoredFile {
        path: file,
        name: segs.get(2).copied().unwrap_or(file),
        version: segs.get(3).copied(),
        content_type: content_type(file).unwrap_or("application/octet-stream"),
    };
    match store_bytes(ctx.state, ctx.repo, "conan", user_id, &stored, body).await {
        Ok(_) => empty(StatusCode::OK),
        Err(resp) => resp,
    }
}

/// The v1 directory below the repository of a recipe or package.
fn v1_dir(r: &Recipe, pid: Option<&str>) -> String {
    let base = format!(
        "v1/conans/{}/{}/{}/{}",
        r.name, r.version, r.user, r.channel
    );
    match pid {
        Some(p) => format!("{base}/packages/{p}"),
        None => base,
    }
}

/// The `digest` document: the URL of the manifest under the Nexus layout.
pub fn digest_doc(repo_url: &str, r: &Recipe, pid: Option<&str>) -> Value {
    let mut url = format!("{repo_url}/{}", r.nexus_dir());
    if let Some(p) = pid {
        url.push_str(&format!("/packages/{p}"));
    }
    url.push_str("/conanmanifest.txt");
    json!({ "conanmanifest.txt": url })
}

async fn digest(ctx: &Ctx<'_>, _path: &str, r: &Recipe, pid: Option<&str>, head: bool) -> Response {
    let manifest = format!("{}/conanmanifest.txt", v1_dir(r, pid));
    match row_at(&ctx.state.db, ctx.repo.repo.id, &manifest).await {
        Ok(Some(_)) => {}
        Ok(None) => return html(StatusCode::NOT_FOUND, head),
        Err(e) => return db_error(e),
    }
    let repo_url = repo_base(ctx.base_url, &ctx.repo.repo.key);
    json_answer(&digest_doc(&repo_url, r, pid), head)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe() -> Recipe {
        Recipe::of(&["zlib", "1.0", "ep", "stable"]).unwrap()
    }

    #[test]
    fn the_unprefixed_form_is_v2() {
        assert_eq!(
            v2_alias("/conans/a/1/u/c/latest"),
            "/v2/conans/a/1/u/c/latest"
        );
        assert_eq!(v2_alias("/v1/ping"), "/v1/ping");
        assert_eq!(native_path("/conans/a/1/u/c"), "/v2/conans/a/1/u/c");
    }

    #[test]
    fn paths_are_parsed() {
        assert_eq!(parse("/v2/ping"), Some(ConanPath::V2Ping));
        assert_eq!(parse("/v1/ping"), None);
        assert_eq!(
            parse("/v2/conans/zlib/1.0/ep/stable/search"),
            Some(ConanPath::RecipeSearch(recipe()))
        );
        assert_eq!(parse("/v2/conans/search"), None);
        assert_eq!(
            parse("/v2/conans/zlib/1.0/ep/stable/revisions/r/search"),
            None
        );
        assert_eq!(parse("/v1/conans/search"), Some(ConanPath::V1Search));
        assert_eq!(
            parse("/v1/conans/zlib/1.0/ep/stable/search"),
            Some(ConanPath::V1RecipeSearch)
        );
        assert_eq!(
            parse("/v1/conans/zlib/1.0/ep/stable/digest"),
            Some(ConanPath::V1Digest(recipe(), None))
        );
        assert_eq!(
            parse("/v1/conans/zlib/1.0/ep/stable/packages/ab/digest"),
            Some(ConanPath::V1Digest(recipe(), Some("ab".into())))
        );
        assert_eq!(
            parse("/v1/conans/zlib/1.0/ep/stable/packages/ab/download_urls"),
            Some(ConanPath::V1DownloadUrls)
        );
        assert_eq!(
            parse("/v1/conans/zlib/1.0/ep/stable/conanfile.py"),
            Some(ConanPath::V1File(
                "v1/conans/zlib/1.0/ep/stable/conanfile.py".into()
            ))
        );
        assert_eq!(
            parse("/v1/conans/zlib/1.0/ep/stable/packages/ab/conan_package.tgz"),
            Some(ConanPath::V1File(
                "v1/conans/zlib/1.0/ep/stable/packages/ab/conan_package.tgz".into()
            ))
        );
        assert_eq!(parse("/v1/conans/zlib/1.0/ep"), None);
        assert_eq!(parse("/v1/conans/zlib/1.0/ep/stable/packages"), None);
    }

    #[test]
    fn digest_names_the_manifest_user_first() {
        assert_eq!(
            digest_doc("http://h/repository/r", &recipe(), None),
            json!({"conanmanifest.txt": "http://h/repository/r/conans/ep/zlib/1.0/stable/conanmanifest.txt"})
        );
        assert_eq!(
            digest_doc("http://h/repository/r", &recipe(), Some("ab")),
            json!({"conanmanifest.txt": "http://h/repository/r/conans/ep/zlib/1.0/stable/packages/ab/conanmanifest.txt"})
        );
        assert_eq!(
            v1_dir(&recipe(), Some("ab")),
            "v1/conans/zlib/1.0/ep/stable/packages/ab"
        );
    }

    #[test]
    fn files_have_the_nexus_content_types() {
        assert_eq!(content_type("a/conanfile.py"), Some(PYTHON));
        assert_eq!(content_type("a/conanmanifest.txt"), Some("text/plain"));
        assert_eq!(
            content_type("a/conan_package.tgz"),
            Some("application/gzip")
        );
        assert_eq!(content_type("a/build.log"), None);
        assert_eq!(
            revision_of(br#"{"revision":"ab","time":"t"}"#).as_deref(),
            Some("ab")
        );
        assert_eq!(revision_of(b"nope"), None);
    }

    #[test]
    fn revision_times_are_utc_millis_with_z() {
        assert_eq!(
            nexus_time("2026-11-28T21:34:36.310286+00:00"),
            "2026-11-28T21:34:36.310Z"
        );
        assert_eq!(
            nexus_time("2026-11-28T23:00:00+02:00"),
            "2026-11-28T21:00:00.000Z"
        );
        assert_eq!(nexus_time("nope"), "nope");
        let doc = nexus_times(json!({
            "reference": "a/1@u/c",
            "revisions": [{"revision": "r", "time": "2026-01-01T00:00:00+00:00"}]
        }));
        assert_eq!(doc["revisions"][0]["time"], "2026-01-01T00:00:00.000Z");
        assert!(doc.get("time").is_none());
        assert!(is_revision_doc("/v2/conans/a/1/u/c/latest"));
        assert!(is_revision_doc(
            "/v2/conans/a/1/u/c/revisions/r/packages/p/revisions"
        ));
        assert!(!is_revision_doc("/v2/conans/a/1/u/c/revisions/r/files"));
        assert_eq!(
            reference_of("/v2/conans/a/1/u/c/revisions"),
            Some(("reference", "a/1@u/c".to_string()))
        );
        assert_eq!(
            reference_of("/v2/conans/a/1/_/_/revisions"),
            Some(("reference", "a/1".to_string()))
        );
        assert_eq!(
            reference_of("/v2/conans/a/1/u/c/revisions/rr/packages/p/revisions"),
            Some(("packageReference", "a/1@u/c#rr:p".to_string()))
        );
        assert_eq!(reference_of("/v2/conans/a/1/u/c/latest"), None);
    }

    #[tokio::test]
    async fn latest_times_are_rewritten() {
        let resp = finish_read(
            &Method::GET,
            "/conans/a/1/u/c/latest",
            Response::new(Body::from(
                r#"{"revision":"r","time":"2026-01-01T00:00:00+00:00"}"#,
            )),
        )
        .await;
        #[allow(clippy::disallowed_methods)]
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        let doc: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            doc,
            json!({"revision":"r","time":"2026-01-01T00:00:00.000Z"})
        );
    }

    #[tokio::test]
    async fn reads_get_the_python_type_and_writes_are_empty() {
        let resp = finish_read(
            &Method::GET,
            "/v2/conans/a/1/u/c/revisions/r/files/conanfile.py",
            Response::new(Body::from("x")),
        )
        .await;
        assert_eq!(resp.headers()[header::CONTENT_TYPE], PYTHON);
        let resp = finish_read(
            &Method::GET,
            "/v2/conans/a/1/u/c/revisions/r/files",
            Response::new(Body::empty()),
        )
        .await;
        assert!(resp.headers().get(header::CONTENT_TYPE).is_none());
        let mut created = Response::new(Body::from("{}"));
        *created.status_mut() = StatusCode::CREATED;
        assert_eq!(finish_write(&Method::PUT, created).status(), StatusCode::OK);
        let mut gone = Response::new(Body::empty());
        *gone.status_mut() = StatusCode::NOT_FOUND;
        assert_eq!(
            finish_write(&Method::PUT, gone).status(),
            StatusCode::NOT_FOUND
        );
    }
}
