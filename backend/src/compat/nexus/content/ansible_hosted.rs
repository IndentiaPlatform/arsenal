//! Ansible Galaxy repositories under `/repository/<r>/` as Nexus serves them
//! (N7.4, REQ-NEXUS-FMT-B-024..027, 064..066).
//!
//! Every ansiblegalaxy path is answered here; the fork has no native mount.
//!
//! - `GET /` → the API root (`available_versions.v3`); `api` → `404`.
//! - Publish (hosted only): `POST api/v3/artifacts/collections/` (also
//!   `api/v3/collections/artifacts/` and `.../published/collections/artifacts/`)
//!   with multipart `file` reads the archive's `MANIFEST.json`, applies the
//!   write policy (ALLOW_ONCE republish → the Galaxy `409` errors document),
//!   stores it at `<ns>/<n>/<v>/<ns>-<n>-<v>.tar.gz` and answers `202`
//!   `{task, id}`; `api/v3/imports/collections/<id>/` is that import task
//!   (always completed), an unknown one the Nexus `404` text.
//! - Two parallel metadata trees, `api/v3/collections/<ns>/<n>/` and
//!   `api/v3/plugin/ansible/content/published/collections/index/<ns>/<n>/`,
//!   each with `versions/` and `versions/<v>/`; `.../index/` and
//!   `.../index/<ns>/` list the collections. Artifacts are served at
//!   `.../published/collections/artifacts/<ns>-<n>-<v>.tar.gz` and at the
//!   stored path.
//! - A proxy reads the upstream's documents through the proxy cache
//!   (negative cache, stale-if-error; nothing cached and the upstream failing
//!   → `503`) and rewrites `download_url` onto itself.
//! - A group merges its members' version lists in member order (the first
//!   member per version wins), passes the answering member's version
//!   document through unchanged and serves an artifact from the first member
//!   that has it. Proxies and groups take no upload (`404`).

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::head::{self, HeadRule};
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::nuget::repo_base;
use super::nuget_hosted::{store_bytes, StoredFile};

const FORMAT: &str = "ansiblegalaxy";
const JSON: &str = "application/json";
const OCTETS: &str = "application/octet-stream";
/// The published tree below the repository.
const PUBLISHED: &str = "api/v3/plugin/ansible/content/published/collections";
/// The largest archive a publish reads.
const MAX_ARCHIVE: usize = 100 << 20;
/// The largest upstream document read.
const MAX_METADATA: usize = 16 << 20;
/// How deep groups of groups are followed.
const MAX_DEPTH: usize = 8;
/// At most this many import tasks are remembered (oldest dropped first).
const TASK_CAP: usize = 4096;

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
    pub base_url: &'a str,
}

/// A collection `<ns>.<n>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Coll {
    pub ns: String,
    pub name: String,
}

impl Coll {
    fn file(&self, version: &str) -> String {
        format!("{}-{}-{version}.tar.gz", self.ns, self.name)
    }

    /// The stored path of a hosted archive.
    pub fn stored_path(&self, version: &str) -> String {
        format!("{}/{}/{version}/{}", self.ns, self.name, self.file(version))
    }

    /// The artifact URL on the repository at `repo_url`.
    pub fn download_url(&self, repo_url: &str, version: &str) -> String {
        format!("{repo_url}/{PUBLISHED}/artifacts/{}", self.file(version))
    }

    /// The upstream path of the collection document (`sub` below it).
    fn upstream(&self, sub: &str) -> String {
        format!("{PUBLISHED}/index/{}/{}/{sub}", self.ns, self.name)
    }
}

/// An ansiblegalaxy path below the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgPath {
    Root,
    Publish,
    Task(String),
    Index(Option<String>),
    Collection(Coll),
    Versions(Coll),
    Version(Coll, String),
    Artifact(Coll, String),
}

/// A namespace or collection name: `[a-z0-9_]`, not starting with `_`.
pub fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('_')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn version_ok(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

fn coll(ns: &str, name: &str) -> Option<Coll> {
    (name_ok(ns) && name_ok(name)).then(|| Coll {
        ns: ns.into(),
        name: name.into(),
    })
}

/// `<ns>-<n>-<v>.tar.gz` → the collection and version.
pub fn split_file(file: &str) -> Option<(Coll, String)> {
    let stem = file.strip_suffix(".tar.gz")?;
    let mut it = stem.splitn(3, '-');
    let (ns, name, v) = (it.next()?, it.next()?, it.next()?);
    version_ok(v).then_some(())?;
    Some((coll(ns, name)?, v.to_string()))
}

/// The collection routes below a collection document.
fn below(c: Coll, rest: &[&str]) -> Option<AgPath> {
    Some(match rest {
        [] => AgPath::Collection(c),
        ["versions"] => AgPath::Versions(c),
        ["versions", v] if version_ok(v) => AgPath::Version(c, v.to_string()),
        _ => return None,
    })
}

/// Parses `path` (decoded, leading `/`, trailing `/` optional).
pub fn parse(method: &Method, path: &str) -> Option<AgPath> {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let published: Vec<&str> = PUBLISHED.split('/').collect();
    if *method == Method::POST {
        return match segs.as_slice() {
            ["api", "v3", "artifacts", "collections"]
            | ["api", "v3", "collections", "artifacts"] => Some(AgPath::Publish),
            s if s.strip_prefix(&published[..]) == Some(&["artifacts"][..]) => {
                Some(AgPath::Publish)
            }
            _ => None,
        };
    }
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    if let Some(rest) = segs.strip_prefix(&published[..]) {
        return match rest {
            ["index"] => Some(AgPath::Index(None)),
            ["index", ns] if name_ok(ns) => Some(AgPath::Index(Some(ns.to_string()))),
            ["index", ns, n, more @ ..] => below(coll(ns, n)?, more),
            ["artifacts", file] => split_file(file).map(|(c, v)| AgPath::Artifact(c, v)),
            _ => None,
        };
    }
    match segs.as_slice() {
        [] => Some(AgPath::Root),
        ["api", "v3", "imports", "collections", id] => Some(AgPath::Task(id.to_string())),
        ["api", "v3", "collections", "artifacts", file] => {
            split_file(file).map(|(c, v)| AgPath::Artifact(c, v))
        }
        ["api", "v3", "collections", ns, n, more @ ..] => below(coll(ns, n)?, more),
        [ns, n, v, file] => {
            let c = coll(ns, n)?;
            (version_ok(v) && *file == c.file(v)).then(|| AgPath::Artifact(c, v.to_string()))
        }
        _ => None,
    }
}

// --------------------------------------------------------------- documents

/// The API root document.
pub fn root_doc() -> Value {
    json!({
        "available_versions": {"v3": "api/v3/"},
        "server_version": crate::compat::nexus::system::info::nexus_version(),
        "description": "Sonatype Nexus Repository - Ansible Galaxy",
    })
}

/// Orders versions by semver (unparsable ones first, by text).
fn cmp_versions(a: &str, b: &str) -> std::cmp::Ordering {
    match (semver::Version::parse(a), semver::Version::parse(b)) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => std::cmp::Ordering::Greater,
        (Err(_), Ok(_)) => std::cmp::Ordering::Less,
        _ => a.cmp(b),
    }
}

/// The highest release of `versions`, else the highest version.
pub fn highest(versions: &[String]) -> Option<&str> {
    let release = |v: &&String| semver::Version::parse(v).is_ok_and(|v| v.pre.is_empty());
    versions
        .iter()
        .filter(release)
        .max_by(|a, b| cmp_versions(a, b))
        .or_else(|| versions.iter().max_by(|a, b| cmp_versions(a, b)))
        .map(String::as_str)
}

/// The `versions/` document of `versions` (highest first).
pub fn versions_doc(mut versions: Vec<String>) -> Value {
    versions.sort_by(|a, b| cmp_versions(b, a));
    let data: Vec<Value> = versions
        .iter()
        .map(|v| json!({"version": v, "href": format!("{v}/")}))
        .collect();
    json!({"meta": {"count": data.len()}, "data": data})
}

/// The version strings of an upstream `versions/` document.
pub fn versions_of(doc: &Value) -> Vec<String> {
    doc.get("data")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|e| e.get("version")?.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The collection metadata of a manifest's `collection_info`.
fn collection_metadata(info: &Value) -> Value {
    let pick = |k: &str, d: Value| info.get(k).cloned().filter(|v| !v.is_null()).unwrap_or(d);
    json!({
        "license": pick("license", json!([])),
        "description": pick("description", json!("")),
        "authors": pick("authors", json!([])),
        "tags": pick("tags", json!([])),
        "homepage": pick("homepage", Value::Null),
        "issues": pick("issues", Value::Null),
        "repository": pick("repository", Value::Null),
        "documentation": pick("documentation", Value::Null),
    })
}

fn stamp(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

/// One hosted version: its manifest info and archive.
#[derive(Debug, Clone)]
pub struct Stored {
    pub coll: Coll,
    pub version: String,
    pub info: Value,
    pub size: i64,
    pub sha256: String,
    pub created: DateTime<Utc>,
}

/// The `versions/<v>/` document of a hosted version on `repo_url`.
pub fn version_doc(repo_url: &str, s: &Stored) -> Value {
    let mut metadata = collection_metadata(&s.info);
    let deps = s
        .info
        .get("dependencies")
        .cloned()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if let Some(m) = metadata.as_object_mut() {
        m.insert("dependencies".into(), deps);
    }
    json!({
        "href": "",
        "namespace": {"name": s.coll.ns},
        "collection": {"name": s.coll.name, "href": "../../../"},
        "name": s.coll.name,
        "version": s.version,
        "download_url": s.coll.download_url(repo_url, &s.version),
        "artifact": {"size": s.size, "sha256": s.sha256},
        "metadata": metadata,
        "created_at": stamp(&s.created),
        "updated_at": stamp(&s.created),
    })
}

/// The collection document of the hosted versions `all` (non-empty).
pub fn collection_doc(all: &[Stored]) -> Option<Value> {
    let versions: Vec<String> = all.iter().map(|s| s.version.clone()).collect();
    let top = highest(&versions)?;
    let top = all.iter().find(|s| s.version == top)?;
    let created = all.iter().map(|s| s.created).min()?;
    let updated = all.iter().map(|s| s.created).max()?;
    Some(json!({
        "href": "",
        "namespace": top.coll.ns,
        "name": top.coll.name,
        "deprecated": false,
        "versions_url": "versions/",
        "highest_version": {"href": format!("versions/{}/", top.version), "version": top.version},
        "metadata": collection_metadata(&top.info),
        "created_at": stamp(&created),
        "updated_at": stamp(&updated),
    }))
}

/// Sets `highest_version` of a collection document to the highest of
/// `versions` (a group's merged list).
pub fn with_highest(mut doc: Value, versions: &[String]) -> Value {
    if let (Some(top), Some(obj)) = (highest(versions), doc.as_object_mut()) {
        obj.insert(
            "highest_version".into(),
            json!({"href": format!("versions/{top}/"), "version": top}),
        );
    }
    doc
}

/// One index entry; `href` relative to the listing (`<ns>/<n>/` or `<n>/`).
pub fn index_entry(doc: &Value, in_namespace: bool) -> Value {
    let ns = doc.get("namespace").cloned().unwrap_or(Value::Null);
    let name = doc.get("name").cloned().unwrap_or(Value::Null);
    let n = name.as_str().unwrap_or_default();
    let href = if in_namespace {
        format!("{n}/")
    } else {
        format!("{}/{n}/", ns.as_str().unwrap_or_default())
    };
    let latest = doc
        .pointer("/highest_version/version")
        .cloned()
        .unwrap_or(Value::Null);
    json!({
        "namespace": ns,
        "name": name,
        "href": href,
        "latest_version": latest,
        "metadata": doc.get("metadata").cloned().unwrap_or_else(|| json!({})),
    })
}

/// An index listing of `entries`.
pub fn index_doc(entries: Vec<Value>) -> Value {
    json!({"meta": {"count": entries.len()}, "data": entries})
}

/// The Galaxy conflict document of an ALLOW_ONCE republish.
pub fn conflict_doc(c: &Coll, version: &str) -> Value {
    json!({
        "errors": [{
            "code": "conflict.collection_exists",
            "detail": "cannot be updated as asset already exists and redeploy is not allowed",
            "title": "Conflict",
            "status": "409",
        }],
        "namespace": c.ns,
        "name": c.name,
        "version": version,
    })
}

/// Points a version document's `download_url` at the repository at
/// `repo_url`; returns the upstream URL it had.
pub fn rewrite_download(doc: &mut Value, repo_url: &str, c: &Coll, v: &str) -> Option<String> {
    let obj = doc.as_object_mut()?;
    let old = obj
        .get("download_url")
        .and_then(Value::as_str)
        .map(str::to_string);
    obj.insert("download_url".into(), json!(c.download_url(repo_url, v)));
    old
}

/// The upstream URL of an artifact: the upstream document's own URL when it
/// lies below the remote, the published artifact path below it otherwise.
pub fn upstream_artifact(upstream: &str, entry_url: Option<&str>, c: &Coll, v: &str) -> String {
    let base = upstream.trim_end_matches('/');
    match entry_url {
        Some(u) if u.starts_with(&format!("{base}/")) => u.to_string(),
        _ => c.download_url(base, v),
    }
}

/// The `collection_info` of an archive's root `MANIFEST.json`.
pub fn manifest_of(archive: &[u8]) -> Result<Value, &'static str> {
    let read = crate::util::bounded_archive::read_metadata_from_tar_gz(archive, |p| {
        let p = p.to_string_lossy();
        p == "MANIFEST.json" || p == "./MANIFEST.json"
    })
    .map_err(|_| "Invalid collection archive")?;
    let bytes = read.ok_or("MANIFEST.json not found in archive")?;
    let doc: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid MANIFEST.json")?;
    match doc.get("collection_info") {
        Some(info @ Value::Object(_)) => Ok(info.clone()),
        _ => Err("Invalid MANIFEST.json"),
    }
}

// ------------------------------------------------------------ import tasks

#[derive(Clone)]
struct Task {
    repository_id: Uuid,
    at: DateTime<Utc>,
    coll: Coll,
    version: String,
    seq: u64,
}

fn tasks() -> &'static Mutex<(u64, HashMap<Uuid, Task>)> {
    static T: OnceLock<Mutex<(u64, HashMap<Uuid, Task>)>> = OnceLock::new();
    T.get_or_init(|| Mutex::new((0, HashMap::new())))
}

fn record_task(repository_id: Uuid, coll: Coll, version: String) -> Uuid {
    let id = Uuid::new_v4();
    let mut guard = tasks().lock().unwrap_or_else(|e| e.into_inner());
    let (seq, map) = &mut *guard;
    while map.len() >= TASK_CAP {
        let Some(oldest) = map.iter().min_by_key(|(_, t)| t.seq).map(|(k, _)| *k) else {
            break;
        };
        map.remove(&oldest);
    }
    *seq += 1;
    map.insert(
        id,
        Task {
            repository_id,
            at: Utc::now(),
            coll,
            version,
            seq: *seq,
        },
    );
    id
}

fn find_task(repository_id: Uuid, id: &str) -> Option<(Uuid, Task)> {
    let id = Uuid::parse_str(id).ok()?;
    let guard = tasks().lock().unwrap_or_else(|e| e.into_inner());
    let t = guard.1.get(&id)?;
    (t.repository_id == repository_id).then(|| (id, t.clone()))
}

fn task_doc(id: Uuid, t: &Task) -> Value {
    json!({
        "id": id,
        "state": "completed",
        "created_at": stamp(&t.at),
        "started_at": stamp(&t.at),
        "finished_at": stamp(&t.at),
        "namespace": t.coll.ns,
        "name": t.coll.name,
        "version": t.version,
        "error": null,
        "messages": [],
    })
}

// ---------------------------------------------------------------- answers ----

fn strip(resp: Response, head: bool) -> Response {
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn page(status: StatusCode, head: bool) -> Response {
    strip(NexusError::html(status).into_response(), head)
}

fn json_answer(status: StatusCode, doc: &Value, head: bool) -> Response {
    let body = doc.to_string();
    let len = body.len();
    let mut resp = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    resp
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

fn bad_request(text: &str) -> Response {
    NexusError::plain(StatusCode::BAD_REQUEST, text.to_string()).into_response()
}

/// Found → the document, missing → `404`, a failure → its answer.
fn doc_answer(found: Result<Option<Value>, Response>, head: bool) -> Response {
    match found {
        Ok(Some(doc)) => json_answer(StatusCode::OK, &doc, head),
        Ok(None) => page(StatusCode::NOT_FOUND, head),
        Err(resp) => strip(resp, head),
    }
}

/// Answers every ansiblegalaxy request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Response {
    let head = *method == Method::HEAD;
    if head {
        if let HeadRule::Fixed(status) = head::rule(FORMAT, path) {
            return head::fixed(status);
        }
    }
    let hosted = ctx.repo.kind == NexusType::Hosted;
    let (state, repo, base) = (ctx.state, ctx.repo, ctx.base_url);
    match parse(method, path) {
        Some(AgPath::Root) => json_answer(StatusCode::OK, &root_doc(), head),
        Some(AgPath::Publish) if hosted => publish(ctx, request).await,
        Some(AgPath::Task(id)) => match find_task(repo.repo.id, &id) {
            Some((id, t)) => json_answer(StatusCode::OK, &task_doc(id, &t), head),
            None => strip(
                NexusError::plain(
                    StatusCode::NOT_FOUND,
                    format!("No import task found with id: {id}"),
                )
                .into_response(),
                head,
            ),
        },
        Some(AgPath::Index(ns)) => {
            let found = index(state, repo, ns.as_deref(), 0).await;
            doc_answer(found.map(|l| l.map(index_doc)), head)
        }
        Some(AgPath::Collection(c)) => doc_answer(collection(state, repo, &c, 0).await, head),
        Some(AgPath::Versions(c)) => {
            let found = versions(state, repo, &c, 0).await;
            doc_answer(found.map(|l| l.map(versions_doc)), head)
        }
        Some(AgPath::Version(c, v)) => {
            doc_answer(version(state, repo, base, &c, &v, 0).await, head)
        }
        Some(AgPath::Artifact(c, v)) => match artifact(state, repo, &c, &v, head, 0).await {
            Ok(Some(resp)) => resp,
            Ok(None) => page(StatusCode::NOT_FOUND, head),
            Err(resp) => strip(resp, head),
        },
        _ => page(StatusCode::NOT_FOUND, head),
    }
}

// ---------------------------------------------------------------- publish ----

/// The `file` part of a multipart form.
async fn form_file(content_type: &str, body: Bytes) -> Option<Bytes> {
    let boundary = multer::parse_boundary(content_type).ok()?;
    let stream = futures::stream::once(async move { Ok::<_, std::io::Error>(body) });
    let mut mp = multer::Multipart::new(stream, boundary);
    loop {
        let field = mp.next_field().await.ok()??;
        if field.name() == Some("file") {
            return field.bytes().await.ok();
        }
    }
}

async fn publish(ctx: &Ctx<'_>, request: Request) -> Response {
    let Some(user_id) = ctx.principal.user().map(|u| u.user_id) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    #[allow(clippy::disallowed_methods)]
    let body = match axum::body::to_bytes(request.into_body(), MAX_ARCHIVE).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let Some(file) = form_file(&content_type, body).await else {
        return bad_request("Missing file in upload");
    };
    let info = match manifest_of(&file) {
        Ok(i) => i,
        Err(e) => return bad_request(e),
    };
    let field = |k: &str| info.get(k).and_then(Value::as_str).unwrap_or_default();
    let Some(c) = coll(field("namespace"), field("name")) else {
        return bad_request("Invalid collection namespace or name in MANIFEST.json");
    };
    let version = field("version").to_string();
    if !version_ok(&version) {
        return bad_request("Invalid collection version in MANIFEST.json");
    }
    let path = c.stored_path(&version);
    let existed = match archive_row(&ctx.state.db, ctx.repo.repo.id, &path).await {
        Ok(r) => r.is_some(),
        Err(e) => return db_error(e),
    };
    let policy = ctx.repo.write_policy();
    if existed && policy == "ALLOW_ONCE" {
        return json_answer(StatusCode::CONFLICT, &conflict_doc(&c, &version), false);
    }
    if let Some(refusal) =
        super::policy::write_policy_refusal(&policy, FORMAT, &ctx.repo.repo.key, &path, existed)
    {
        return refusal;
    }
    let display = format!("{}.{}", c.ns, c.name);
    let stored = StoredFile {
        path: &path,
        name: &display,
        version: Some(&version),
        content_type: OCTETS,
    };
    let id = match store_bytes(ctx.state, ctx.repo, "ansible", user_id, &stored, file).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if let Err(e) = arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'ansible', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(id)
    .bind(json!({"collection_info": info}))
    .execute(&ctx.state.db)
    .await
    {
        return db_error(e);
    }
    let task = record_task(ctx.repo.repo.id, c, version);
    let repo_url = repo_base(ctx.base_url, &ctx.repo.repo.key);
    json_answer(
        StatusCode::ACCEPTED,
        &json!({
            "task": format!("{repo_url}/api/v3/imports/collections/{task}/"),
            "id": task,
        }),
        false,
    )
}

// ----------------------------------------------------------------- hosted ----

#[derive(arsenal_store::FromRow)]
struct Row {
    path: String,
    size_bytes: i64,
    checksum_sha256: String,
    created_at: DateTime<Utc>,
    metadata: Option<Value>,
}

/// The hosted versions of `repository_id`, optionally of one namespace or
/// collection.
async fn hosted_rows(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    ns: Option<&str>,
    name: Option<&str>,
) -> arsenal_store::Result<Vec<Stored>> {
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT a.path, a.size_bytes, a.checksum_sha256, a.created_at, am.metadata \
         FROM artifacts a LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND a.path LIKE '%.tar.gz' \
           AND ($2::text IS NULL OR split_part(a.path, '/', 1) = $2) \
           AND ($3::text IS NULL OR split_part(a.path, '/', 2) = $3) \
         ORDER BY a.created_at ASC",
    )
    .bind(repository_id)
    .bind(ns)
    .bind(name)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().filter_map(stored_of).collect())
}

fn stored_of(r: Row) -> Option<Stored> {
    let segs: Vec<&str> = r.path.split('/').collect();
    let [ns, n, v, file] = segs.as_slice() else {
        return None;
    };
    let c = coll(ns, n)?;
    (*file == c.file(v)).then_some(())?;
    let info = r
        .metadata
        .as_ref()
        .and_then(|m| m.get("collection_info"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    Some(Stored {
        coll: c,
        version: v.to_string(),
        info,
        size: r.size_bytes,
        sha256: r.checksum_sha256,
        created: r.created_at,
    })
}

/// Groups hosted versions by collection, in first-seen order.
fn by_collection(all: Vec<Stored>) -> Vec<Vec<Stored>> {
    let mut order: Vec<Coll> = Vec::new();
    let mut map: HashMap<Coll, Vec<Stored>> = HashMap::new();
    for s in all {
        if !map.contains_key(&s.coll) {
            order.push(s.coll.clone());
        }
        map.entry(s.coll.clone()).or_default().push(s);
    }
    order.into_iter().filter_map(|c| map.remove(&c)).collect()
}

#[derive(arsenal_store::FromRow)]
struct ArchiveRow {
    size_bytes: i64,
    storage_key: String,
}

async fn archive_row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<ArchiveRow>> {
    arsenal_store::query_as(
        "SELECT size_bytes, storage_key FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_optional(db)
    .await
}

async fn hosted_archive(
    state: &SharedState,
    repo: &Resolved,
    c: &Coll,
    v: &str,
    head: bool,
) -> Result<Option<Response>, Response> {
    let Some(row) = archive_row(&state.db, repo.repo.id, &c.stored_path(v))
        .await
        .map_err(db_error)?
    else {
        return Ok(None);
    };
    let body = if head {
        Body::empty()
    } else {
        let storage = state
            .storage_for_repo(&repo.repo.storage_location())
            .map_err(|e| NexusError::from(e).into_response())?;
        let stream = storage
            .get_stream(&row.storage_key)
            .await
            .map_err(|e| NexusError::from(e).into_response())?;
        Body::from_stream(stream)
    };
    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(OCTETS));
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    Ok(Some(resp))
}

// ------------------------------------------------------------------ proxy ----

/// The proxy service and the remote URL of the proxy `repo`.
fn proxy_parts<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
) -> Result<(&'a crate::services::proxy_service::ProxyService, &'a str), Response> {
    match (
        state.proxy_service.as_deref(),
        repo.repo.upstream_url.as_deref(),
    ) {
        (Some(p), Some(u)) => Ok((p, u)),
        _ => Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response()),
    }
}

/// The upstream document at `path` through the proxy cache: `None` for an
/// upstream miss; an unreachable or failing upstream with nothing cached →
/// `503`.
async fn proxy_doc(
    state: &SharedState,
    repo: &Resolved,
    path: &str,
) -> Result<Option<Value>, Response> {
    let (proxy, upstream) = proxy_parts(state, repo)?;
    let fetched = crate::api::handlers::proxy_helpers::proxy_fetch_capped(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        path,
        MAX_METADATA,
    )
    .await;
    match fetched {
        Ok((bytes, _)) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(resp) => {
            let status = resp.status();
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if super::proxy::is_upstream_failure(status) {
                return Err(
                    NexusError::html(super::proxy::upstream_failure_status(FORMAT)).into_response(),
                );
            }
            Err(resp)
        }
    }
}

async fn proxy_archive(
    state: &SharedState,
    repo: &Resolved,
    c: &Coll,
    v: &str,
    head: bool,
) -> Result<Option<Response>, Response> {
    let (proxy, upstream) = proxy_parts(state, repo)?;
    let doc = proxy_doc(state, repo, &c.upstream(&format!("versions/{v}/")))
        .await
        .ok()
        .flatten();
    let entry_url = doc
        .as_ref()
        .and_then(|d| d.get("download_url")?.as_str().map(str::to_string));
    let fetch = upstream_artifact(upstream, entry_url.as_deref(), c, v);
    let fetched = crate::api::handlers::proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        &fetch,
        &c.stored_path(v),
        crate::models::repository::RepositoryFormat::Generic,
        head,
    )
    .await;
    match fetched {
        Ok(result) => {
            let resp =
                crate::api::handlers::proxy_helpers::stream_fetch_result(result, OCTETS, None)
                    .unwrap_or_else(|r| r);
            let (mut parts, body) = resp.into_parts();
            parts
                .headers
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(OCTETS));
            Ok(Some(Response::from_parts(parts, body)))
        }
        Err(resp) => {
            let status = resp.status();
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if super::proxy::is_upstream_failure(status) {
                return Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response());
            }
            Err(resp)
        }
    }
}

// ------------------------------------------------------------- every type ----

type Found<T> = Result<Option<T>, Response>;

/// The online ansiblegalaxy members of a group, in member order.
async fn members(state: &SharedState, repo: &Resolved) -> Vec<Resolved> {
    let mut out = Vec::new();
    for m in repo.members() {
        if let Ok(Some(r)) = handlers::find(state, m).await {
            if r.format == FORMAT && r.online() {
                out.push(r);
            }
        }
    }
    out
}

/// The collection listing of `repo` (one namespace or all).
fn index<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    ns: Option<&'a str>,
    depth: usize,
) -> futures::future::BoxFuture<'a, Found<Vec<Value>>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => {
                let all = hosted_rows(&state.db, repo.repo.id, ns, None)
                    .await
                    .map_err(db_error)?;
                let list: Vec<Value> = by_collection(all)
                    .iter()
                    .filter_map(|vs| collection_doc(vs))
                    .map(|d| index_entry(&d, ns.is_some()))
                    .collect();
                Ok(Some(list))
            }
            NexusType::Proxy => {
                let path = match ns {
                    Some(ns) => format!("{PUBLISHED}/index/{ns}/"),
                    None => format!("{PUBLISHED}/index/"),
                };
                Ok(proxy_doc(state, repo, &path).await?.map(|d| {
                    d.get("data")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                }))
            }
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                let mut seen = HashSet::new();
                let mut out = Vec::new();
                for m in members(state, repo).await {
                    let Ok(Some(list)) = index(state, &m, ns, depth + 1).await else {
                        continue;
                    };
                    for e in list {
                        let key = format!("{}/{}", e["namespace"], e["name"]);
                        if seen.insert(key) {
                            out.push(e);
                        }
                    }
                }
                Ok(Some(out))
            }
        }
    })
}

/// The versions of `c` on `repo`, `None` when it has none.
fn versions<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    c: &'a Coll,
    depth: usize,
) -> futures::future::BoxFuture<'a, Found<Vec<String>>> {
    Box::pin(async move {
        let list = match repo.kind {
            NexusType::Hosted => hosted_rows(&state.db, repo.repo.id, Some(&c.ns), Some(&c.name))
                .await
                .map_err(db_error)?
                .into_iter()
                .map(|s| s.version)
                .collect(),
            NexusType::Proxy => match proxy_doc(state, repo, &c.upstream("versions/")).await? {
                Some(d) => versions_of(&d),
                None => Vec::new(),
            },
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                let mut seen = HashSet::new();
                let mut out = Vec::new();
                for m in members(state, repo).await {
                    if let Ok(Some(list)) = versions(state, &m, c, depth + 1).await {
                        out.extend(list.into_iter().filter(|v| seen.insert(v.clone())));
                    }
                }
                out
            }
        };
        Ok((!list.is_empty()).then_some(list))
    })
}

/// The collection document of `c` on `repo`.
fn collection<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    c: &'a Coll,
    depth: usize,
) -> futures::future::BoxFuture<'a, Found<Value>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => {
                let all = hosted_rows(&state.db, repo.repo.id, Some(&c.ns), Some(&c.name))
                    .await
                    .map_err(db_error)?;
                Ok(collection_doc(&all))
            }
            NexusType::Proxy => proxy_doc(state, repo, &c.upstream("")).await,
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for m in members(state, repo).await {
                    if let Ok(Some(doc)) = collection(state, &m, c, depth + 1).await {
                        let merged = versions(state, repo, c, depth).await.ok().flatten();
                        return Ok(Some(match merged {
                            Some(vs) => with_highest(doc, &vs),
                            None => doc,
                        }));
                    }
                }
                Ok(None)
            }
        }
    })
}

/// The `versions/<v>/` document of `c` on `repo`, its `download_url` on the
/// repository that answers.
fn version<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    base: &'a str,
    c: &'a Coll,
    v: &'a str,
    depth: usize,
) -> futures::future::BoxFuture<'a, Found<Value>> {
    Box::pin(async move {
        let repo_url = repo_base(base, &repo.repo.key);
        match repo.kind {
            NexusType::Hosted => {
                let all = hosted_rows(&state.db, repo.repo.id, Some(&c.ns), Some(&c.name))
                    .await
                    .map_err(db_error)?;
                Ok(all
                    .iter()
                    .find(|s| s.version == v)
                    .map(|s| version_doc(&repo_url, s)))
            }
            NexusType::Proxy => {
                let found = proxy_doc(state, repo, &c.upstream(&format!("versions/{v}/"))).await?;
                Ok(found.map(|mut d| {
                    rewrite_download(&mut d, &repo_url, c, v);
                    d
                }))
            }
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for m in members(state, repo).await {
                    if let Ok(Some(doc)) = version(state, &m, base, c, v, depth + 1).await {
                        return Ok(Some(doc));
                    }
                }
                Ok(None)
            }
        }
    })
}

/// The artifact of `c` `v` on `repo`, `None` when it has none.
fn artifact<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    c: &'a Coll,
    v: &'a str,
    head: bool,
    depth: usize,
) -> futures::future::BoxFuture<'a, Found<Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_archive(state, repo, c, v, head).await,
            NexusType::Proxy => proxy_archive(state, repo, c, v, head).await,
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for m in members(state, repo).await {
                    if let Ok(Some(resp)) = artifact(state, &m, c, v, head, depth + 1).await {
                        return Ok(Some(resp));
                    }
                }
                Ok(None)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(ns: &str, n: &str) -> Coll {
        coll(ns, n).unwrap()
    }

    #[test]
    fn paths_are_parsed() {
        let get = Method::GET;
        assert_eq!(parse(&get, "/"), Some(AgPath::Root));
        assert_eq!(parse(&get, "/api"), None);
        for p in [
            "/api/v3/artifacts/collections/",
            "/api/v3/collections/artifacts/",
            "/api/v3/plugin/ansible/content/published/collections/artifacts/",
        ] {
            assert_eq!(parse(&Method::POST, p), Some(AgPath::Publish), "{p}");
        }
        assert_eq!(parse(&get, "/api/v3/artifacts/collections/"), None);
        assert_eq!(
            parse(&get, "/api/v3/imports/collections/abc/"),
            Some(AgPath::Task("abc".into()))
        );
        for tree in [
            "/api/v3/collections",
            "/api/v3/plugin/ansible/content/published/collections/index",
        ] {
            assert_eq!(
                parse(&get, &format!("{tree}/ns/n/")),
                Some(AgPath::Collection(c("ns", "n")))
            );
            assert_eq!(
                parse(&get, &format!("{tree}/ns/n/versions/")),
                Some(AgPath::Versions(c("ns", "n")))
            );
            assert_eq!(
                parse(&Method::HEAD, &format!("{tree}/ns/n/versions/1.0.0-b/")),
                Some(AgPath::Version(c("ns", "n"), "1.0.0-b".into()))
            );
        }
        let idx = "/api/v3/plugin/ansible/content/published/collections/index";
        assert_eq!(parse(&get, &format!("{idx}/")), Some(AgPath::Index(None)));
        assert_eq!(
            parse(&get, &format!("{idx}/ns/")),
            Some(AgPath::Index(Some("ns".into())))
        );
        assert_eq!(
            parse(
                &get,
                "/api/v3/plugin/ansible/content/published/collections/artifacts/ns-n-1.0.0-rc.1.tar.gz"
            ),
            Some(AgPath::Artifact(c("ns", "n"), "1.0.0-rc.1".into()))
        );
        assert_eq!(
            parse(&get, "/ns/n/1.0.0/ns-n-1.0.0.tar.gz"),
            Some(AgPath::Artifact(c("ns", "n"), "1.0.0".into()))
        );
        assert_eq!(parse(&get, "/ns/n/1.0.0/other.tar.gz"), None);
        assert_eq!(parse(&get, "/api/v3/collections/NS/n/"), None);
        assert_eq!(parse(&Method::DELETE, "/api/v3/collections/ns/n/"), None);
    }

    #[test]
    fn files_split_into_collection_and_version() {
        assert_eq!(
            split_file("a_b-c-2.0.0.tar.gz"),
            Some((c("a_b", "c"), "2.0.0".into()))
        );
        assert_eq!(split_file("a-b.tar.gz"), None);
        assert_eq!(split_file("a-b-1.zip"), None);
        let x = c("ns", "n");
        assert_eq!(x.stored_path("1.0.0"), "ns/n/1.0.0/ns-n-1.0.0.tar.gz");
        assert_eq!(
            x.download_url("http://h/repository/r", "1.0.0"),
            "http://h/repository/r/api/v3/plugin/ansible/content/published/collections/artifacts/ns-n-1.0.0.tar.gz"
        );
    }

    fn stored(v: &str) -> Stored {
        Stored {
            coll: c("ns", "n"),
            version: v.into(),
            info: json!({"license": ["MIT"], "description": "d", "authors": ["a"], "dependencies": {}}),
            size: 3,
            sha256: "abc".into(),
            created: Utc::now(),
        }
    }

    #[test]
    fn documents_have_the_nexus_shape() {
        let all = vec![stored("1.0.0"), stored("1.1.0"), stored("2.0.0-dev")];
        let doc = collection_doc(&all).unwrap();
        assert_eq!(
            doc["highest_version"],
            json!({"href": "versions/1.1.0/", "version": "1.1.0"})
        );
        assert_eq!(doc["versions_url"], "versions/");
        assert_eq!(doc["metadata"]["license"], json!(["MIT"]));
        let vs = versions_doc(vec!["1.0.0".into(), "1.1.0".into()]);
        assert_eq!(
            vs,
            json!({"meta": {"count": 2}, "data": [
                {"version": "1.1.0", "href": "1.1.0/"},
                {"version": "1.0.0", "href": "1.0.0/"}]})
        );
        assert_eq!(versions_of(&vs), vec!["1.1.0", "1.0.0"]);
        let v = version_doc("http://h/repository/r", &all[0]);
        assert_eq!(v["artifact"], json!({"size": 3, "sha256": "abc"}));
        assert_eq!(v["metadata"]["dependencies"], json!({}));
        assert_eq!(v["namespace"], json!({"name": "ns"}));
        assert_eq!(v["collection"], json!({"name": "n", "href": "../../../"}));
        let e = index_entry(&doc, false);
        assert_eq!(e["href"], "ns/n/");
        assert_eq!(e["latest_version"], "1.1.0");
        assert_eq!(index_entry(&doc, true)["href"], "n/");
        assert_eq!(index_doc(vec![e])["meta"]["count"], 1);
        let up = with_highest(doc, &["3.0.0".into()]);
        assert_eq!(up["highest_version"]["version"], "3.0.0");
    }

    #[test]
    fn conflicts_and_rewrites() {
        let x = c("ns", "n");
        let d = conflict_doc(&x, "1.0.0");
        assert_eq!(d["errors"][0]["status"], "409");
        assert_eq!(d["version"], "1.0.0");
        let mut doc = json!({"download_url": "http://up/r/x.tar.gz"});
        let old = rewrite_download(&mut doc, "http://h/repository/p", &x, "1.0.0");
        assert_eq!(old.as_deref(), Some("http://up/r/x.tar.gz"));
        assert_eq!(
            doc["download_url"],
            x.download_url("http://h/repository/p", "1.0.0")
        );
        assert_eq!(
            upstream_artifact("http://up/r/", old.as_deref(), &x, "1.0.0"),
            "http://up/r/x.tar.gz"
        );
        assert_eq!(
            upstream_artifact("http://up/r", Some("http://evil/x"), &x, "1.0.0"),
            x.download_url("http://up/r", "1.0.0")
        );
    }

    #[test]
    fn tasks_belong_to_their_repository() {
        let (r1, r2) = (Uuid::new_v4(), Uuid::new_v4());
        let id = record_task(r1, c("ns", "n"), "1.0.0".into());
        assert!(find_task(r2, &id.to_string()).is_none());
        let (found, t) = find_task(r1, &id.to_string()).unwrap();
        assert_eq!(found, id);
        let doc = task_doc(id, &t);
        assert_eq!(doc["state"], "completed");
        assert!(doc["finished_at"].is_string());
        assert!(find_task(r1, "nope").is_none());
    }

    #[test]
    fn the_manifest_is_read_from_the_archive_root() {
        let mut tar = tar::Builder::new(Vec::new());
        let m = br#"{"collection_info":{"namespace":"ns","name":"n","version":"1.0.0"}}"#;
        let mut h = tar::Header::new_gnu();
        h.set_size(m.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, "MANIFEST.json", &m[..]).unwrap();
        let raw = tar.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, &raw).unwrap();
        let tgz = gz.finish().unwrap();
        assert_eq!(manifest_of(&tgz).unwrap()["name"], "n");
        assert!(manifest_of(b"junk").is_err());
        assert_eq!(root_doc()["available_versions"], json!({"v3": "api/v3/"}));
    }
}
