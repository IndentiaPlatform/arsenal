//! Hugging Face (plan C4, CLOUD-016..020, 042) at
//! `$AF/api/huggingfaceml/<key>/...`, in the ML layout (`mlRepoLayout`):
//!
//! `models|datasets/<org>/<name>/<revision>_<timestamp>/` holds the
//! revision's files under `model/` (`dataset/` for a dataset) and its info
//! document `huggingface_<kind>_info.json`, which carries the commit as
//! property `huggingfaceml.generated.revision.sha1`.
//!
//! Hosted repositories answer the hub write protocol: `api/repos/create`,
//! `preupload` (every file `regular`), the NDJSON `commit` (base64 `file`
//! lines, `lfsFile` lines naming an object uploaded through the Git LFS
//! batch endpoint, `deletedFile`), `revision` info and `resolve` with
//! `ETag` + `X-Repo-Commit`. A commit lands in the revision's current
//! folder (the first commit opens `<rev>_<now>`) and gets a fresh 40-hex
//! commit id.
//!
//! Hub extras (REQ-AF-STORAGE-030) on every class: `api/whoami-v2` names
//! the caller, `api/validate-yaml` checks a card's front matter, `migrate`
//! is a `409` (nothing to migrate). On a hosted repository also the
//! `api/models` / `api/datasets` listings (latest revision of each id),
//! `tree/<rev>`, `paths-info/<rev>`, `branch/<name>` (acknowledged for an
//! existing repository; a branch is opened by its first commit) and
//! `complete_multipart` (acknowledged: LFS objects arrive in one `PUT`).
//!
//! A remote proxies `revision` info and `resolve` from its upstream hub and
//! caches both in the ML layout (the timestamp is the revision's
//! `lastModified`), the info file with the revision property. Everything
//! else (remote listings and trees, virtuals) stays with the native handler.

use std::borrow::Cow;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{json, value::RawValue, Value};
use sha1::Sha1;
use sha2::Digest;

use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::Properties;
use crate::compat::error::ArtifactoryError;
use crate::compat::spool;
use crate::models::repository::RepositoryFormat;

use super::super::hooks::{self, FmtRepo};
use super::super::index::{props, store};
use super::super::lang::{content_uri, deploy_body, deploy_bytes, readable, stored, sub_request};
use super::super::urls;

/// The property naming the commit of a revision info file.
pub const REVISION_SHA1: &str = "huggingfaceml.generated.revision.sha1";

/// Largest commit payload (base64 inflates the files by a third).
const COMMIT_CAP: usize = 1 << 30;
/// Largest LFS object accepted through the batch upload action.
const LFS_CAP: usize = 4 << 30;
/// Largest upstream revision document read.
const INFO_CAP: usize = 16 << 20;

// ---------------------------------------------------------- coordinates ----

/// A hub repository kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Model,
    Dataset,
}

impl Kind {
    fn from_plural(s: &str) -> Option<Self> {
        match s {
            "models" => Some(Self::Model),
            "datasets" => Some(Self::Dataset),
            _ => None,
        }
    }

    /// `models` / `datasets`: the API segment and the layout root.
    pub fn plural(self) -> &'static str {
        match self {
            Self::Model => "models",
            Self::Dataset => "datasets",
        }
    }

    /// `model` / `dataset`: the folder of a revision's files.
    pub fn singular(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Dataset => "dataset",
        }
    }

    /// The info document of a revision folder.
    pub fn info_file(self) -> String {
        crate::compat::later::format_ops::hf_info_file(self.singular()) // H22
    }

    /// The URL prefix of a repository's web paths (`datasets/` for a
    /// dataset, nothing for a model).
    fn web_prefix(self) -> &'static str {
        match self {
            Self::Model => "",
            Self::Dataset => "datasets/",
        }
    }
}

/// A Hugging Face request this module answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    ReposCreate,
    Preupload {
        kind: Kind,
        id: String,
        rev: String,
    },
    Commit {
        kind: Kind,
        id: String,
        rev: String,
    },
    Info {
        kind: Kind,
        id: String,
        rev: String,
    },
    Resolve {
        kind: Kind,
        id: String,
        rev: String,
        file: String,
    },
    LfsBatch {
        kind: Kind,
        id: String,
    },
    LfsObject {
        kind: Kind,
        id: String,
        oid: String,
    },
    /// `api/whoami-v2`.
    WhoAmI,
    /// `api/validate-yaml`.
    ValidateYaml,
    /// `migrate`.
    Migrate,
    /// `api/models` / `api/datasets`.
    List {
        kind: Kind,
    },
    /// `api/<kinds>/<id>/tree/<rev>`.
    Tree {
        kind: Kind,
        id: String,
        rev: String,
    },
    /// `POST api/<kinds>/<id>/paths-info/<rev>`.
    PathsInfo {
        kind: Kind,
        id: String,
        rev: String,
    },
    /// `POST api/<kinds>/<id>/branch/<name>`.
    Branch {
        kind: Kind,
        id: String,
    },
    /// `PUT|POST api/<kinds>/complete_multipart/<id>/<oid>`.
    CompleteMultipart,
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', '\0'])
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|d| d.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

/// A repository id of one (`name`) or two (`org/name`) segments.
fn repo_id(segs: &[String]) -> Option<String> {
    (matches!(segs.len(), 1 | 2) && segs.iter().all(|s| valid_segment(s))).then(|| segs.join("/"))
}

/// A 64-hex LFS object id.
pub fn valid_oid(oid: &str) -> bool {
    oid.len() == 64 && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The operation of `<method> <rest>` (`rest` still percent-encoded);
/// `None` leaves the request to the native handler.
pub fn parse(method: &Method, rest: &str) -> Option<Op> {
    let segs: Vec<String> = rest.trim_matches('/').split('/').map(decode).collect();
    let s: Vec<&str> = segs.iter().map(String::as_str).collect();
    let read = matches!(*method, Method::GET | Method::HEAD);
    let post = *method == Method::POST;
    match s.as_slice() {
        ["api", "repos", "create"] => return post.then_some(Op::ReposCreate),
        ["api", "whoami-v2"] if read => return Some(Op::WhoAmI),
        ["api", "validate-yaml"] if post => return Some(Op::ValidateYaml),
        ["migrate"] if read => return Some(Op::Migrate),
        ["api", kinds] if read => return Kind::from_plural(kinds).map(|kind| Op::List { kind }),
        _ => {}
    }
    if s.first() == Some(&"api") && s.len() >= 3 {
        let kind = Kind::from_plural(s[1])?;
        let tail = &segs[2..];
        // api/<kinds>/complete_multipart/<id>/<oid>
        if tail[0] == "complete_multipart" && matches!(*method, Method::PUT | Method::POST) {
            let oid = tail.last()?;
            return (tail.len() >= 3
                && valid_segment(oid)
                && repo_id(&tail[1..tail.len() - 1]).is_some())
            .then_some(Op::CompleteMultipart);
        }
        // api/<kinds>/<id>/<action>/<rev>
        if tail.len() >= 3 {
            let (id, action) = (&tail[..tail.len() - 2], tail[tail.len() - 2].as_str());
            let rev = tail[tail.len() - 1].clone();
            if let (Some(id), true) = (repo_id(id), valid_segment(&rev)) {
                match action {
                    "preupload" if post => return Some(Op::Preupload { kind, id, rev }),
                    "commit" if post => return Some(Op::Commit { kind, id, rev }),
                    "revision" if read => return Some(Op::Info { kind, id, rev }),
                    "tree" if read => return Some(Op::Tree { kind, id, rev }),
                    "paths-info" if post => return Some(Op::PathsInfo { kind, id, rev }),
                    "branch" if post => return Some(Op::Branch { kind, id }),
                    _ => {}
                }
            }
        }
        if read && tail.len() == 2 {
            let id = repo_id(tail)?;
            return Some(Op::Info {
                kind,
                id,
                rev: "main".into(),
            });
        }
        return None;
    }
    let (kind, body) = match s.first().copied() {
        Some("datasets") => (Kind::Dataset, &segs[1..]),
        _ => (Kind::Model, &segs[..]),
    };
    // <id>.git/info/lfs/objects/(batch|<oid>)
    if let Some(at) = body.iter().position(|p| p.ends_with(".git")) {
        let mut id_segs = body[..=at].to_vec();
        let last = id_segs.last_mut()?;
        *last = last.strip_suffix(".git")?.to_string();
        let id = repo_id(&id_segs)?;
        let after: Vec<&str> = body[at + 1..].iter().map(String::as_str).collect();
        return match after.as_slice() {
            ["info", "lfs", "objects", "batch"] if post => Some(Op::LfsBatch { kind, id }),
            ["info", "lfs", "objects", oid]
                if valid_oid(oid) && (read || *method == Method::PUT) =>
            {
                Some(Op::LfsObject {
                    kind,
                    id,
                    oid: oid.to_ascii_lowercase(),
                })
            }
            _ => None,
        };
    }
    // <id>/resolve/<rev>/<file...>
    if !read {
        return None;
    }
    let at = body.iter().position(|p| p == "resolve")?;
    let id = repo_id(&body[..at])?;
    let rev = body.get(at + 1)?.clone();
    let file = &body[at + 2..];
    (valid_segment(&rev) && !file.is_empty() && file.iter().all(|f| valid_segment(f))).then(|| {
        Op::Resolve {
            kind,
            id,
            rev,
            file: file.join("/"),
        }
    })
}

/// The layout root of a repository: `models/<org>/<name>`.
pub fn root(kind: Kind, id: &str) -> String {
    format!("{}/{id}", kind.plural())
}

/// The revision folder `<root>/<rev>_<ts>`.
pub fn folder(kind: Kind, id: &str, rev: &str, ts: i64) -> String {
    let stamp = crate::compat::later::format_ops::hf_folder_stamp(ts); // H22
    format!("{}/{rev}_{stamp}", root(kind, id))
}

/// Where a revision's file is stored.
pub fn file_path(kind: Kind, folder: &str, file: &str) -> String {
    format!("{folder}/{}/{file}", kind.singular())
}

/// Where a staged LFS object is stored until a commit names it.
pub fn lfs_path(kind: Kind, id: &str, oid: &str) -> String {
    format!("{}/.lfs/{oid}", root(kind, id))
}

/// `(rev, ts)` of a stored info file directly under `root`.
pub fn info_folder(root: &str, kind: Kind, path: &str) -> Option<(String, i64)> {
    let rest = path
        .trim_start_matches('/')
        .strip_prefix(root)?
        .strip_prefix('/')?;
    let (folder, file) = rest.split_once('/')?;
    if file != kind.info_file() {
        return None;
    }
    let (rev, ts) = folder.rsplit_once('_')?;
    Some((
        rev.to_string(),
        crate::compat::later::format_ops::hf_folder_millis(ts)?,
    )) // H22
}

/// The 40-hex id of a new commit.
pub fn commit_oid(parent: Option<&str>, id: &str, rev: &str, files: &[(String, String)]) -> String {
    let mut h = Sha1::new();
    h.update(parent.unwrap_or_default());
    h.update(id);
    h.update(rev);
    for (path, sha) in files {
        h.update(path);
        h.update(sha);
    }
    h.update(
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
            .to_le_bytes(),
    );
    hex::encode(h.finalize())
}

fn is_commit_hash(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The revision document of a hosted revision.
pub fn info_doc(kind: Kind, id: &str, sha: &str, siblings: &[String], modified: &str) -> Value {
    let author = id.split_once('/').map(|(o, _)| o).unwrap_or_default();
    let siblings: Vec<Value> = siblings.iter().map(|f| json!({"rfilename": f})).collect();
    let mut doc = json!({
        "_id": sha,
        "id": id,
        "author": author,
        "sha": sha,
        "lastModified": modified,
        "private": false,
        "disabled": false,
        "gated": false,
        "downloads": 0,
        "likes": 0,
        "tags": [],
        "siblings": siblings,
    });
    if kind == Kind::Model {
        doc["modelId"] = json!(id);
    }
    doc
}

/// `(sha, lastModified as epoch millis)` of an upstream revision document.
pub fn upstream_revision(doc: &Value) -> Option<(String, i64)> {
    let sha = doc.get("sha")?.as_str().filter(|s| is_commit_hash(s))?;
    let ts = doc
        .get("lastModified")
        .and_then(Value::as_str)
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.timestamp_millis())
        .unwrap_or(0);
    Some((sha.to_string(), ts))
}

/// One line of a commit payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    File { path: String, content: Bytes },
    LfsFile { path: String, oid: String },
    Delete(String),
}

fn valid_file(path: &str) -> bool {
    !path.is_empty() && path.split('/').all(valid_segment)
}

/// A commit line whose values are still JSON text in the payload: a file's
/// content is most of it and is decoded without a copy in between.
#[derive(Deserialize)]
struct RawLine<'a> {
    #[serde(borrow, default)]
    key: Option<&'a RawValue>,
    #[serde(borrow, default)]
    value: Option<&'a RawValue>,
}

#[derive(Default, Deserialize)]
struct RawOperation<'a> {
    #[serde(borrow, default)]
    path: Option<&'a RawValue>,
    #[serde(borrow, default)]
    content: Option<&'a RawValue>,
    #[serde(borrow, default)]
    encoding: Option<&'a RawValue>,
    #[serde(borrow, default)]
    oid: Option<&'a RawValue>,
}

/// The string `raw` holds, borrowed when it has no escapes; `None` when it
/// is absent or no string.
fn raw_text<'a>(raw: Option<&'a RawValue>) -> Option<Cow<'a, str>> {
    #[derive(Deserialize)]
    struct Text<'a>(#[serde(borrow)] Cow<'a, str>);
    serde_json::from_str::<Text<'a>>(raw?.get())
        .ok()
        .map(|t| t.0)
}

/// The operations of an NDJSON commit payload (header and unknown keys are
/// ignored). `Err` names the first bad line. Blocking: file contents are
/// decoded, large ones to disk.
pub fn commit_lines(body: &[u8]) -> Result<Vec<Line>, String> {
    let mut out = Vec::new();
    for (n, raw) in body.split(|b| *b == b'\n').enumerate() {
        if raw.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let bad = |why: &str| format!("Invalid commit line {}: {why}", n + 1);
        let line: RawLine = serde_json::from_slice(raw).map_err(|e| bad(&e.to_string()))?;
        let value: RawOperation = line
            .value
            .and_then(|v| serde_json::from_str(v.get()).ok())
            .unwrap_or_default();
        let path = || {
            raw_text(value.path)
                .map(|p| p.trim_start_matches('/').to_string())
                .filter(|p| valid_file(p))
                .ok_or_else(|| bad("path"))
        };
        match raw_text(line.key).as_deref().unwrap_or_default() {
            "file" => {
                let path = path()?;
                let content = raw_text(value.content).unwrap_or_default();
                let content = match raw_text(value.encoding).as_deref() {
                    Some("base64") => spool::decode_base64(content.trim().as_bytes())
                        .ok_or_else(|| bad("content is not base64"))?,
                    _ => Bytes::from(content.into_owned()),
                };
                out.push(Line::File { path, content });
            }
            "lfsFile" => {
                let path = path()?;
                let oid = raw_text(value.oid)
                    .filter(|o| valid_oid(o))
                    .ok_or_else(|| bad("oid"))?;
                out.push(Line::LfsFile {
                    path,
                    oid: oid.to_ascii_lowercase(),
                });
            }
            "deletedFile" => out.push(Line::Delete(path()?)),
            _ => {}
        }
    }
    Ok(out)
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

fn hub_error(status: StatusCode, code: &str, message: &str) -> Response {
    let mut resp = (status, axum::Json(json!({ "error": message }))).into_response();
    if let Ok(v) = HeaderValue::from_str(code) {
        resp.headers_mut().insert("x-error-code", v);
    }
    resp
}

fn repo_not_found(id: &str) -> Response {
    hub_error(
        StatusCode::NOT_FOUND,
        "RepoNotFound",
        &format!("Repository {id} not found"),
    )
}

fn revision_not_found(id: &str, rev: &str) -> Response {
    hub_error(
        StatusCode::NOT_FOUND,
        "RevisionNotFound",
        &format!("Revision {rev} not found in {id}"),
    )
}

fn internal(e: impl std::fmt::Display) -> Response {
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
}

// ------------------------------------------------------------------ serve ----

/// Answer a Hugging Face request; `Err` gives it back for the native route.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "huggingfaceml")
    else {
        return Err(Box::new(request));
    };
    if let Some(t) =
        crate::compat::later::hf_tree::parse(request.method(), rest, request.uri().query())
            .filter(|_| hosted(&repo.rclass))
    {
        return Ok(crate::compat::later::hf_tree::serve(state, &repo, t, request).await);
    } // H22b
    let Some(op) = parse(request.method(), rest) else {
        return Err(Box::new(request));
    };
    match op {
        Op::WhoAmI => return Ok(whoami(state, request).await),
        Op::ValidateYaml => return Ok(validate_yaml(request).await),
        Op::Migrate => {
            return Ok(ArtifactoryError::new(
                StatusCode::CONFLICT,
                format!("Repository '{key}' has nothing to migrate"),
            )
            .into_response())
        }
        _ => {}
    }
    let base = format!(
        "{}/api/huggingfaceml/{key}",
        urls::Bases::of_request(request.headers(), request.uri()).af
    );
    if hosted(&repo.rclass) {
        return Ok(Hosted {
            state,
            repo: &repo,
            base: &base,
        }
        .serve(op, request)
        .await);
    }
    if repo.rclass == "remote" {
        return match op {
            Op::Info { kind, id, rev } => {
                Ok(
                    remote_info(state, &repo, request.headers(), kind, &id, &rev)
                        .await
                        .map(|(doc, _, _)| (StatusCode::OK, axum::Json(doc)).into_response())
                        .unwrap_or_else(|r| r),
                )
            }
            Op::Resolve {
                kind,
                id,
                rev,
                file,
            } => Ok(remote_resolve(state, &repo, request, kind, &id, &rev, &file).await),
            _ => Err(Box::new(request)),
        };
    }
    Err(Box::new(request))
}

/// The current revision folder of a hosted repository.
struct Current {
    folder: String,
    sha: String,
}

struct Hosted<'a> {
    state: &'a SharedState,
    repo: &'a FmtRepo,
    base: &'a str,
}

impl Hosted<'_> {
    async fn serve(&self, op: Op, request: Request) -> Response {
        let headers = request.headers().clone();
        if let Err(refusal) = readable(&headers, &self.repo.key).await {
            return refusal;
        }
        match op {
            Op::ReposCreate => self.create(request).await,
            Op::Preupload { kind, id, rev } => self.preupload(request, kind, &id, &rev).await,
            Op::Commit { kind, id, rev } => self.commit(request, kind, &id, &rev).await,
            Op::Info { kind, id, rev } => match self.current(kind, &id, &rev).await {
                Ok(Some(cur)) => {
                    match store::read(self.state, &self.repo.key, &self.info(kind, &cur)).await {
                        Ok(Some(bytes)) => (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "application/json")],
                            bytes,
                        )
                            .into_response(),
                        Ok(None) => revision_not_found(&id, &rev),
                        Err(e) => internal(e),
                    }
                }
                Ok(None) if self.exists(kind, &id).await => revision_not_found(&id, &rev),
                Ok(None) => repo_not_found(&id),
                Err(resp) => resp,
            },
            Op::Resolve {
                kind,
                id,
                rev,
                file,
            } => self.resolve(request, kind, &id, &rev, &file).await,
            Op::LfsBatch { kind, id } => self.lfs_batch(request, kind, &id).await,
            Op::LfsObject { kind, id, oid } => self.lfs_object(request, kind, &id, &oid).await,
            Op::List { kind } => self.list(kind).await,
            Op::Tree { kind, id, rev } => {
                let recursive = request.uri().query().is_some_and(|q| {
                    url::form_urlencoded::parse(q.as_bytes())
                        .any(|(k, v)| k == "recursive" && matches!(v.as_ref(), "true" | "1"))
                });
                match self.files(kind, &id, &rev).await {
                    Ok(files) => axum::Json(tree(&files, recursive)).into_response(),
                    Err(resp) => resp,
                }
            }
            Op::PathsInfo { kind, id, rev } => {
                let wanted = paths_of(request).await;
                match self.files(kind, &id, &rev).await {
                    Ok(files) => axum::Json(paths_info(&files, &wanted)).into_response(),
                    Err(resp) => resp,
                }
            }
            Op::Branch { kind, id } => {
                if self.exists(kind, &id).await {
                    axum::Json(json!({})).into_response()
                } else {
                    repo_not_found(&id)
                }
            }
            Op::CompleteMultipart => axum::Json(json!({})).into_response(),
            // answered before the class dispatch in `serve`
            Op::WhoAmI | Op::ValidateYaml | Op::Migrate => {
                ArtifactoryError::not_found("Not Found").into_response()
            }
        }
    }

    /// The latest revision of every repository of `kind`, newest first.
    async fn list(&self, kind: Kind) -> Response {
        let info = format!("/{}", kind.info_file());
        let rows: Vec<(String, Option<String>)> = match arsenal_store::query_as(
            "SELECT a.path, p.value FROM artifacts a \
             LEFT JOIN compat_properties p ON p.repository_id = a.repository_id \
               AND p.path = a.path AND p.key = $3 \
             WHERE a.repository_id = $1 AND a.is_deleted = false \
               AND starts_with(a.path, $2) AND right(a.path, length($4)) = $4 \
             LIMIT $5",
        )
        .bind(self.repo.id)
        .bind(format!("{}/", kind.plural()))
        .bind(REVISION_SHA1)
        .bind(&info)
        .bind(LIST_CAP)
        .fetch_all(&self.state.db)
        .await
        {
            Ok(r) => r,
            Err(e) => return internal(e),
        };
        axum::Json(listing(kind, rows)).into_response()
    }

    /// The files of the current folder of `id@rev`.
    async fn files(&self, kind: Kind, id: &str, rev: &str) -> Result<Vec<HubFile>, Response> {
        let cur = match self.current(kind, id, rev).await? {
            Some(c) => c,
            None if self.exists(kind, id).await => return Err(revision_not_found(id, rev)),
            None => return Err(repo_not_found(id)),
        };
        let files_root = format!("{}/{}/", cur.folder, kind.singular());
        let rows: Vec<(String, Option<String>, i64)> = arsenal_store::query_as(
            "SELECT path, btrim(checksum_sha256::text), size_bytes FROM artifacts \
             WHERE repository_id = $1 AND is_deleted = false AND starts_with(path, $2) \
             ORDER BY path LIMIT $3",
        )
        .bind(self.repo.id)
        .bind(&files_root)
        .bind(LIST_CAP)
        .fetch_all(&self.state.db)
        .await
        .map_err(internal)?;
        Ok(rows
            .into_iter()
            .map(|(p, sha, size)| HubFile {
                path: p[files_root.len()..].to_string(),
                oid: sha.unwrap_or_default(),
                size,
            })
            .collect())
    }

    fn info(&self, kind: Kind, cur: &Current) -> String {
        format!("{}/{}", cur.folder, kind.info_file())
    }

    fn web_url(&self, kind: Kind, id: &str) -> String {
        format!("{}/{}{id}", self.base, kind.web_prefix())
    }

    async fn exists(&self, kind: Kind, id: &str) -> bool {
        arsenal_store::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM artifacts WHERE repository_id = $1 \
             AND is_deleted = false AND starts_with(path, $2))",
        )
        .bind(self.repo.id)
        .bind(format!("{}/", root(kind, id)))
        .fetch_one(&self.state.db)
        .await
        .unwrap_or(false)
    }

    /// The latest folder of `rev` (a branch name, or a commit id).
    async fn current(&self, kind: Kind, id: &str, rev: &str) -> Result<Option<Current>, Response> {
        let root = root(kind, id);
        let rows: Vec<(String, Option<String>)> = arsenal_store::query_as(
            "SELECT a.path, p.value FROM artifacts a \
             LEFT JOIN compat_properties p ON p.repository_id = a.repository_id \
               AND p.path = a.path AND p.key = $3 \
             WHERE a.repository_id = $1 AND a.is_deleted = false AND starts_with(a.path, $2)",
        )
        .bind(self.repo.id)
        .bind(format!("{root}/"))
        .bind(REVISION_SHA1)
        .fetch_all(&self.state.db)
        .await
        .map_err(internal)?;
        let mut best: Option<(i64, Current)> = None;
        for (path, sha) in rows {
            let Some((r, ts)) = info_folder(&root, kind, &path) else {
                continue;
            };
            let sha = sha.unwrap_or_default();
            if r != rev && !(is_commit_hash(rev) && sha.eq_ignore_ascii_case(rev)) {
                continue;
            }
            if best.as_ref().is_none_or(|(t, _)| ts > *t) {
                let folder = path[..path.len() - kind.info_file().len() - 1].to_string();
                best = Some((ts, Current { folder, sha }));
            }
        }
        Ok(best.map(|(_, c)| c))
    }

    async fn create(&self, request: Request) -> Response {
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: a repo-create JSON document, capped at 1 MiB (#1608)
        let body = axum::body::to_bytes(request.into_body(), 1 << 20)
            .await
            .unwrap_or_default();
        let doc: Value = serde_json::from_slice(&body).unwrap_or_default();
        let field = |k: &str| doc.get(k).and_then(Value::as_str).unwrap_or_default();
        let kind = match field("type") {
            "dataset" => Kind::Dataset,
            _ => Kind::Model,
        };
        let name = field("name");
        if name.is_empty() {
            return hub_error(StatusCode::BAD_REQUEST, "BadRequest", "name is required");
        }
        let id = match field("organization") {
            "" => name.to_string(),
            org => format!("{org}/{name}"),
        };
        (
            StatusCode::OK,
            axum::Json(json!({
                "name": id,
                "id": id,
                "url": self.web_url(kind, &id),
            })),
        )
            .into_response()
    }

    async fn preupload(&self, request: Request, kind: Kind, id: &str, rev: &str) -> Response {
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: a preupload file list (paths only, JSON), capped at 16 MiB; no file
        // content (#1608)
        let body = axum::body::to_bytes(request.into_body(), 16 << 20)
            .await
            .unwrap_or_default();
        let doc: Value = serde_json::from_slice(&body).unwrap_or_default();
        let files: Vec<Value> = doc
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|f| f.get("path").and_then(Value::as_str))
            .map(
                |p| json!({"path": p, "uploadMode": "regular", "shouldIgnore": false, "oid": null}),
            )
            .collect();
        let sha = self
            .current(kind, id, rev)
            .await
            .ok()
            .flatten()
            .map(|c| c.sha);
        (
            StatusCode::OK,
            axum::Json(json!({"files": files, "commitOid": sha})),
        )
            .into_response()
    }

    async fn commit(&self, request: Request, kind: Kind, id: &str, rev: &str) -> Response {
        let headers = request.headers().clone();
        let body = match spool::hold(request.into_body(), COMMIT_CAP).await {
            Ok(b) => b,
            Err(spool::SpoolError::Disk(e)) => return internal(e),
            Err(_) => {
                return hub_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "BadRequest",
                    "Commit too large",
                )
            }
        };
        let lines = match tokio::task::spawn_blocking(move || commit_lines(&body)).await {
            Ok(Ok(l)) => l,
            Ok(Err(e)) => return hub_error(StatusCode::BAD_REQUEST, "BadRequest", &e),
            Err(e) => return internal(e),
        };
        let current = match self.current(kind, id, rev).await {
            Ok(c) => c,
            Err(resp) => return resp,
        };
        let folder = current
            .as_ref()
            .map(|c| c.folder.clone())
            .unwrap_or_else(|| folder(kind, id, rev, chrono::Utc::now().timestamp_millis()));
        let key = &self.repo.key;
        for line in lines {
            let result = match line {
                Line::File { path, content } => {
                    deploy_bytes(&headers, key, &file_path(kind, &folder, &path), content).await
                }
                Line::LfsFile { path, oid } => {
                    let staged = lfs_path(kind, id, &oid);
                    match store::open(self.state, key, &staged).await {
                        Ok(Some((len, stream))) => {
                            let r = deploy_body(
                                &headers,
                                key,
                                &file_path(kind, &folder, &path),
                                Body::from_stream(stream),
                                Some(len),
                                None,
                            )
                            .await;
                            if r.is_ok() {
                                let _ = store::remove(self.state, key, &staged).await;
                            }
                            r
                        }
                        Ok(None) => Err(hub_error(
                            StatusCode::BAD_REQUEST,
                            "BadRequest",
                            &format!("LFS object {oid} for {path} was not uploaded"),
                        )),
                        Err(e) => Err(internal(e)),
                    }
                }
                Line::Delete(path) => {
                    let uri = content_uri(key, &file_path(kind, &folder, &path));
                    match sub_request(&headers, &Method::DELETE, &uri) {
                        Some(req) => {
                            let resp = stored(req, &uri).await;
                            if resp.status().is_success() || resp.status() == StatusCode::NOT_FOUND
                            {
                                Ok(())
                            } else {
                                Err(resp)
                            }
                        }
                        None => Ok(()),
                    }
                }
            };
            if let Err(resp) = result {
                return resp;
            }
        }
        // Siblings and the new commit id from what the folder now holds.
        let files_root = format!("{folder}/{}/", kind.singular());
        let rows: Vec<(String, Option<String>)> = match arsenal_store::query_as(
            "SELECT path, checksum_sha256::text FROM artifacts WHERE repository_id = $1 \
             AND is_deleted = false AND starts_with(path, $2) ORDER BY path",
        )
        .bind(self.repo.id)
        .bind(&files_root)
        .fetch_all(&self.state.db)
        .await
        {
            Ok(r) => r,
            Err(e) => return internal(e),
        };
        let files: Vec<(String, String)> = rows
            .into_iter()
            .map(|(p, s)| (p[files_root.len()..].to_string(), s.unwrap_or_default()))
            .collect();
        let sha = commit_oid(current.as_ref().map(|c| c.sha.as_str()), id, rev, &files);
        let siblings: Vec<String> = files.iter().map(|(p, _)| p.clone()).collect();
        let modified = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let doc = info_doc(kind, id, &sha, &siblings, &modified);
        let info = format!("{folder}/{}", kind.info_file());
        let bytes = Bytes::from(serde_json::to_vec_pretty(&doc).unwrap_or_default());
        if let Err(e) = store::put(self.state, key, &info, bytes, "application/json").await {
            return internal(e);
        }
        let revision: Properties = vec![
            (REVISION_SHA1.into(), vec![sha.clone()]),
            ("huggingfaceml.revision".into(), vec![rev.to_string()]),
        ];
        if let Err(e) = props::set(self.state, key, &info, &revision).await {
            return internal(e);
        }
        (
            StatusCode::OK,
            axum::Json(json!({
                "success": true,
                "commitOid": sha,
                "commitUrl": format!("{}/commit/{sha}", self.web_url(kind, id)),
            })),
        )
            .into_response()
    }

    async fn resolve(
        &self,
        request: Request,
        kind: Kind,
        id: &str,
        rev: &str,
        file: &str,
    ) -> Response {
        let cur = match self.current(kind, id, rev).await {
            Ok(Some(c)) => c,
            Ok(None) if self.exists(kind, id).await => return revision_not_found(id, rev),
            Ok(None) => return repo_not_found(id),
            Err(resp) => return resp,
        };
        let path = file_path(kind, &cur.folder, file);
        let sha256: Option<String> = arsenal_store::query_scalar(
            "SELECT checksum_sha256::text FROM artifacts WHERE repository_id = $1 \
             AND is_deleted = false AND path = $2",
        )
        .bind(self.repo.id)
        .bind(&path)
        .fetch_optional(&self.state.db)
        .await
        .ok()
        .flatten();
        let Some(sha256) = sha256 else {
            return hub_error(
                StatusCode::NOT_FOUND,
                "EntryNotFound",
                &format!("{file} does not exist on \"{rev}\""),
            );
        };
        let resp = stored(request, &content_uri(&self.repo.key, &path)).await;
        with_hub_headers(resp, &cur.sha, &sha256)
    }

    async fn lfs_batch(&self, request: Request, kind: Kind, id: &str) -> Response {
        let auth = request.headers().get(header::AUTHORIZATION).cloned();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: an LFS batch request (oids and sizes, JSON), capped at 16 MiB; no
        // object content (#1608)
        let body = axum::body::to_bytes(request.into_body(), 16 << 20)
            .await
            .unwrap_or_default();
        let doc: Value = serde_json::from_slice(&body).unwrap_or_default();
        let upload = doc.get("operation").and_then(Value::as_str) == Some("upload");
        let mut objects = Vec::new();
        for o in doc
            .get("objects")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let oid = o.get("oid").and_then(Value::as_str).unwrap_or_default();
            let size = o.get("size").cloned().unwrap_or(json!(0));
            if !valid_oid(oid) {
                objects.push(json!({"oid": oid, "size": size,
                    "error": {"code": 422, "message": "Invalid object id"}}));
                continue;
            }
            let href = format!(
                "{}/{}{id}.git/info/lfs/objects/{}",
                self.base,
                kind.web_prefix(),
                oid.to_ascii_lowercase()
            );
            let mut action = json!({"href": href});
            if let Some(v) = auth.as_ref().and_then(|v| v.to_str().ok()) {
                action["header"] = json!({"Authorization": v});
            }
            let action_name = if upload { "upload" } else { "download" };
            objects.push(json!({
                "oid": oid,
                "size": size,
                "authenticated": true,
                "actions": { action_name: action },
            }));
        }
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/vnd.git-lfs+json")],
            axum::Json(json!({"transfer": "basic", "objects": objects}))
                .into_response()
                .into_body(),
        )
            .into_response()
    }

    async fn lfs_object(&self, request: Request, kind: Kind, id: &str, oid: &str) -> Response {
        let path = lfs_path(kind, id, oid);
        if request.method() != Method::PUT {
            return stored(request, &content_uri(&self.repo.key, &path)).await;
        }
        let headers = request.headers().clone();
        let len = headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        if len.is_some_and(|n| n > LFS_CAP as u64) {
            return hub_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "BadRequest",
                "Object too large",
            );
        }
        // The object streams to the content deploy, which spools it and
        // refuses it (`409`) unless its SHA-256 is the oid, before anything is
        // stored: it is never held in memory (#1608).
        let body = Body::new(http_body_util::Limited::new(request.into_body(), LFS_CAP));
        match deploy_body(&headers, &self.repo.key, &path, body, len, Some(oid)).await {
            Ok(()) => StatusCode::OK.into_response(),
            Err(resp) => resp,
        }
    }
}

/// Most rows a listing, tree or paths-info reads.
const LIST_CAP: i64 = 10_000;

/// One file of a revision, its path below the revision's file folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubFile {
    pub path: String,
    pub oid: String,
    pub size: i64,
}

fn file_entry(f: &HubFile) -> Value {
    json!({"type": "file", "oid": f.oid, "size": f.size, "path": f.path})
}

fn dir_entry(path: &str) -> Value {
    json!({"type": "directory", "oid": "", "size": 0, "path": path})
}

/// The tree of a revision's root: its files and first-level directories,
/// or every file when `recursive`.
pub fn tree(files: &[HubFile], recursive: bool) -> Value {
    if recursive {
        return Value::Array(files.iter().map(file_entry).collect());
    }
    let mut dirs = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for f in files {
        match f.path.split_once('/') {
            Some((dir, _)) => {
                if dirs.insert(dir.to_string()) {
                    out.push(dir_entry(dir));
                }
            }
            None => out.push(file_entry(f)),
        }
    }
    Value::Array(out)
}

/// The entries of the `wanted` paths that exist: a file, or a directory
/// holding files.
pub fn paths_info(files: &[HubFile], wanted: &[String]) -> Value {
    let mut out = Vec::new();
    for w in wanted {
        let w = w.trim_matches('/');
        if let Some(f) = files.iter().find(|f| f.path == w) {
            out.push(file_entry(f));
        } else if !w.is_empty() && files.iter().any(|f| f.path.starts_with(&format!("{w}/"))) {
            out.push(dir_entry(w));
        }
    }
    Value::Array(out)
}

/// The `paths` of a paths-info request: a form (`paths=` repeated) or a
/// JSON `{"paths": [...]}` body.
async fn paths_of(request: Request) -> Vec<String> {
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a paths-info path list (form or JSON), capped at 1 MiB (#1608)
    let body = axum::body::to_bytes(request.into_body(), 1 << 20)
        .await
        .unwrap_or_default();
    if let Ok(doc) = serde_json::from_slice::<Value>(&body) {
        return match doc.get("paths") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            Some(Value::String(p)) => vec![p.clone()],
            _ => Vec::new(),
        };
    }
    url::form_urlencoded::parse(&body)
        .filter(|(k, _)| k == "paths")
        .map(|(_, v)| v.into_owned())
        .collect()
}

/// The listing of `kind` from `(info file path, commit)` rows: the newest
/// revision folder of each repository id, newest first.
pub fn listing(kind: Kind, rows: Vec<(String, Option<String>)>) -> Value {
    let mut latest: std::collections::HashMap<String, (i64, String)> =
        std::collections::HashMap::new();
    let prefix = format!("{}/", kind.plural());
    let suffix = format!("/{}", kind.info_file());
    for (path, sha) in rows {
        let Some(rest) = path
            .strip_prefix(&prefix)
            .and_then(|r| r.strip_suffix(&suffix))
        else {
            continue;
        };
        let Some((id, folder)) = rest.rsplit_once('/') else {
            continue;
        };
        // H22: the ISO stamp of new folders, or the millis of older ones.
        let Some(ts) = folder
            .rsplit_once('_')
            .and_then(|(_, ts)| crate::compat::later::format_ops::hf_folder_millis(ts))
        else {
            continue;
        };
        if id.split('/').count() > 2 || !id.split('/').all(valid_segment) {
            continue;
        }
        let sha = sha.unwrap_or_default();
        if latest.get(id).is_none_or(|(t, _)| ts > *t) {
            latest.insert(id.to_string(), (ts, sha));
        }
    }
    let mut items: Vec<(String, i64, String)> = latest
        .into_iter()
        .map(|(id, (ts, sha))| (id, ts, sha))
        .collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Value::Array(
        items
            .into_iter()
            .map(|(id, ts, sha)| {
                let modified = chrono::DateTime::from_timestamp_millis(ts)
                    .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
                    .unwrap_or_default();
                let mut doc = info_doc(kind, &id, &sha, &[], &modified);
                if let Some(o) = doc.as_object_mut() {
                    o.remove("siblings");
                }
                doc
            })
            .collect(),
    )
}

/// `api/whoami-v2`: the authenticated caller in the hub's shape.
async fn whoami(state: &SharedState, request: Request) -> Response {
    use crate::api::middleware::auth::{extract_token, try_resolve_auth_outcome, AuthOutcome};
    let auth = crate::compat::auth::CompatAuthState::new(state);
    let path = request.uri().path().to_string();
    match try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await {
        AuthOutcome::Resolved(user) => {
            axum::Json(whoami_doc(&user.username, &user.email)).into_response()
        }
        AuthOutcome::NoCredential => hub_error(
            StatusCode::UNAUTHORIZED,
            "Unauthorized",
            "Invalid credentials in Authorization header",
        ),
        outcome => crate::compat::npm_api::refusal(&path, outcome),
    }
}

/// The whoami document of `name`.
pub fn whoami_doc(name: &str, email: &str) -> Value {
    json!({
        "type": "user",
        "id": name,
        "name": name,
        "fullname": name,
        "email": email,
        "emailVerified": true,
        "isPro": false,
        "orgs": [],
        "auth": {"type": "access_token", "accessToken": {"displayName": name, "role": "write"}},
    })
}

/// `api/validate-yaml`: `{}` when the `content` front matter (or the whole
/// content) parses as YAML, else `400` naming the error.
async fn validate_yaml(request: Request) -> Response {
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a validate-yaml request carrying a model card, capped at 4 MiB (#1608)
    let body = axum::body::to_bytes(request.into_body(), 4 << 20)
        .await
        .unwrap_or_default();
    let doc: Value = serde_json::from_slice(&body).unwrap_or_default();
    let content = doc.get("content").and_then(Value::as_str).unwrap_or("");
    match yaml_error(content) {
        None => axum::Json(json!({})).into_response(),
        Some(e) => hub_error(StatusCode::BAD_REQUEST, "BadRequest", &e),
    }
}

/// The YAML error of a card's front matter, `None` when it parses.
pub fn yaml_error(content: &str) -> Option<String> {
    let front = content
        .strip_prefix("---")
        .and_then(|r| r.split_once("\n---").map(|(f, _)| f))
        .unwrap_or(content);
    serde_yaml::from_str::<serde_yaml::Value>(front)
        .err()
        .map(|e| format!("Invalid YAML: {e}"))
}

/// A resolve answer with `X-Repo-Commit` and an `ETag` (the content digest
/// when the content layer set none).
fn with_hub_headers(mut resp: Response, commit: &str, digest: &str) -> Response {
    if !resp.status().is_success() {
        return resp;
    }
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(commit) {
        h.insert("x-repo-commit", v);
    }
    if !h.contains_key(header::ETAG) {
        if let Ok(v) = HeaderValue::from_str(&format!("\"{}\"", digest.trim())) {
            h.insert(header::ETAG, v);
        }
    }
    resp
}

// ----------------------------------------------------------------- remote ----

pub(crate) async fn upstream_url(state: &SharedState, repo: &FmtRepo) -> Option<String> {
    let url: Option<Option<String>> =
        arsenal_store::query_scalar("SELECT upstream_url FROM repositories WHERE id = $1")
            .bind(repo.id)
            .fetch_optional(&state.db)
            .await
            .ok()?;
    url.flatten()
        .map(|u| u.trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty())
}

/// The upstream revision document of `id@rev` with its commit and ML
/// folder. The document is cached at `<root>/latest_lead/<rev>/` and, once
/// its commit is known, at `<rev>_<lastModified>/`, which carries the
/// revision property.
async fn remote_info(
    state: &SharedState,
    repo: &FmtRepo,
    headers: &HeaderMap,
    kind: Kind,
    id: &str,
    rev: &str,
) -> Result<(Value, String, String), Response> {
    readable(headers, &repo.key).await?;
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        upstream_url(state, repo).await,
    ) else {
        return Err(repo_not_found(id));
    };
    let api = format!("{upstream}/api/{}/{id}/revision/", kind.plural());
    let enc = urlencoding::encode(rev);
    let lead = format!("{}/latest_lead/{rev}/{}", root(kind, id), kind.info_file());
    let upstream = upstream.as_str();
    let fetch = |fetch: String, cache: String| async move {
        proxy_helpers::proxy_fetch_capped_with_cache_key(
            proxy, repo.id, &repo.key, upstream, &fetch, &cache, INFO_CAP,
        )
        .await
    };
    let (bytes, _) = match fetch(format!("{api}{enc}"), lead).await {
        Ok(b) => b,
        Err(resp) => return Err(crate::compat::content::translate(&Method::GET, resp).await),
    };
    let doc: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let Some((sha, ts)) = upstream_revision(&doc) else {
        return Err(revision_not_found(id, rev));
    };
    let folder = folder(kind, id, rev, ts);
    let info = format!("{folder}/{}", kind.info_file());
    if fetch(format!("{api}{sha}"), info.clone()).await.is_ok() {
        let p: Properties = vec![(REVISION_SHA1.into(), vec![sha.clone()])];
        if let Err(e) = props::set(state, &repo.key, &info, &p).await {
            tracing::warn!(error = %e, key = %repo.key, info, "HF revision property not set");
        }
    }
    Ok((doc, sha, folder))
}

async fn remote_resolve(
    state: &SharedState,
    repo: &FmtRepo,
    request: Request,
    kind: Kind,
    id: &str,
    rev: &str,
    file: &str,
) -> Response {
    let (_, sha, folder) = match remote_info(state, repo, request.headers(), kind, id, rev).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        upstream_url(state, repo).await,
    ) else {
        return repo_not_found(id);
    };
    let encoded: Vec<String> = file
        .split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect();
    let url = format!(
        "{upstream}/{}{id}/resolve/{sha}/{}",
        kind.web_prefix(),
        encoded.join("/")
    );
    let cache = file_path(kind, &folder, file);
    let is_head = request.method() == Method::HEAD;
    let fetched = proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.id,
        &repo.key,
        &upstream,
        &url,
        &cache,
        RepositoryFormat::Generic,
        is_head,
    )
    .await
    .and_then(|r| {
        proxy_helpers::stream_fetch_result(
            r,
            "application/octet-stream",
            Some(store::file_name(file)),
        )
    });
    let resp = match fetched {
        Ok(resp) => resp,
        Err(resp) => return crate::compat::content::translate(&Method::GET, resp).await,
    };
    let digest = hex::encode(Sha1::digest(format!("{sha}/{file}")));
    with_hub_headers(resp, &sha, &digest)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn p(m: Method, rest: &str) -> Option<Op> {
        parse(&m, rest)
    }

    #[test]
    fn parse_api_operations() {
        assert_eq!(p(Method::POST, "api/repos/create"), Some(Op::ReposCreate));
        assert_eq!(p(Method::GET, "api/repos/create"), None);
        assert_eq!(
            p(Method::POST, "api/models/o/n/preupload/main"),
            Some(Op::Preupload {
                kind: Kind::Model,
                id: "o/n".into(),
                rev: "main".into()
            })
        );
        assert_eq!(
            p(Method::POST, "api/datasets/o/n/commit/main"),
            Some(Op::Commit {
                kind: Kind::Dataset,
                id: "o/n".into(),
                rev: "main".into()
            })
        );
        // A revision with a slash would nest the ML folder: native route.
        assert_eq!(
            p(Method::GET, "api/models/gpt2/revision/refs%2Fpr%2F1"),
            None
        );
        assert_eq!(
            p(Method::GET, "api/models/gpt2/revision/v1"),
            Some(Op::Info {
                kind: Kind::Model,
                id: "gpt2".into(),
                rev: "v1".into()
            })
        );
        assert_eq!(
            p(Method::GET, "api/models/o/n"),
            Some(Op::Info {
                kind: Kind::Model,
                id: "o/n".into(),
                rev: "main".into()
            })
        );
        assert_eq!(
            p(Method::GET, "api/models"),
            Some(Op::List { kind: Kind::Model })
        );
        assert_eq!(
            p(Method::GET, "api/models/o/n/tree/main"),
            Some(Op::Tree {
                kind: Kind::Model,
                id: "o/n".into(),
                rev: "main".into()
            })
        );
        assert_eq!(p(Method::POST, "api/spaces/o/n/commit/main"), None);
    }

    #[test]
    fn parse_hub_extras() {
        assert_eq!(p(Method::GET, "api/whoami-v2"), Some(Op::WhoAmI));
        assert_eq!(p(Method::POST, "api/validate-yaml"), Some(Op::ValidateYaml));
        assert_eq!(p(Method::GET, "migrate"), Some(Op::Migrate));
        assert_eq!(
            p(Method::GET, "api/datasets"),
            Some(Op::List {
                kind: Kind::Dataset
            })
        );
        assert_eq!(p(Method::GET, "api/spaces"), None);
        assert_eq!(
            p(Method::POST, "api/models/o/n/paths-info/main"),
            Some(Op::PathsInfo {
                kind: Kind::Model,
                id: "o/n".into(),
                rev: "main".into()
            })
        );
        assert_eq!(
            p(Method::POST, "api/models/o/n/branch/dev"),
            Some(Op::Branch {
                kind: Kind::Model,
                id: "o/n".into()
            })
        );
        assert_eq!(
            p(Method::PUT, "api/models/complete_multipart/o/n/abc"),
            Some(Op::CompleteMultipart)
        );
        assert_eq!(
            p(Method::GET, "api/models/complete_multipart/o/n/abc"),
            None
        );
    }

    #[test]
    fn listing_tree_and_paths_info() {
        let rows = vec![
            (
                "models/o/a/main_10/.jfrog_huggingface_model_info.json".to_string(),
                Some("s1".to_string()),
            ),
            (
                "models/o/a/main_2026-12-04T14:56:00.593Z/.jfrog_huggingface_model_info.json"
                    .to_string(),
                Some("s2".to_string()),
            ),
            (
                "models/b/main_5/.jfrog_huggingface_model_info.json".to_string(),
                None,
            ),
            (
                "models/x/y/z/main_5/.jfrog_huggingface_model_info.json".to_string(),
                None,
            ),
        ];
        let l = listing(Kind::Model, rows);
        let ids: Vec<&str> = l
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["o/a", "b"]);
        assert_eq!(l[0]["sha"], "s2");
        assert_eq!(l[0]["modelId"], "o/a");
        assert!(l[0].get("siblings").is_none());
        let files = vec![
            HubFile {
                path: "a.txt".into(),
                oid: "h".into(),
                size: 5,
            },
            HubFile {
                path: "d/b.bin".into(),
                oid: "g".into(),
                size: 1,
            },
        ];
        let t = tree(&files, false);
        assert_eq!(
            t[0],
            json!({"type": "file", "oid": "h", "size": 5, "path": "a.txt"})
        );
        assert_eq!(t[1]["type"], "directory");
        assert_eq!(tree(&files, true).as_array().unwrap().len(), 2);
        let i = paths_info(&files, &["a.txt".into(), "d".into(), "nope".into()]);
        assert_eq!(i.as_array().unwrap().len(), 2);
        assert_eq!(i[1]["type"], "directory");
        assert_eq!(whoami_doc("u", "e")["name"], "u");
        assert!(yaml_error("---\nlicense: mit\n---\n").is_none());
        assert!(yaml_error("---\nlicense: [mit\n---\n").is_some());
    }

    #[test]
    fn parse_resolve_and_lfs() {
        assert_eq!(
            p(Method::HEAD, "o/n/resolve/main/sub/config.json"),
            Some(Op::Resolve {
                kind: Kind::Model,
                id: "o/n".into(),
                rev: "main".into(),
                file: "sub/config.json".into()
            })
        );
        assert_eq!(
            p(Method::GET, "datasets/o/n/resolve/main/train.csv"),
            Some(Op::Resolve {
                kind: Kind::Dataset,
                id: "o/n".into(),
                rev: "main".into(),
                file: "train.csv".into()
            })
        );
        assert_eq!(p(Method::GET, "o/n/resolve/main/../x"), None);
        assert_eq!(p(Method::PUT, "o/n/resolve/main/x"), None);
        let oid = "a".repeat(64);
        assert_eq!(
            p(Method::POST, "o/n.git/info/lfs/objects/batch"),
            Some(Op::LfsBatch {
                kind: Kind::Model,
                id: "o/n".into()
            })
        );
        assert_eq!(
            p(
                Method::PUT,
                &format!("datasets/o/n.git/info/lfs/objects/{oid}")
            ),
            Some(Op::LfsObject {
                kind: Kind::Dataset,
                id: "o/n".into(),
                oid: oid.clone()
            })
        );
        assert_eq!(p(Method::PUT, "o/n.git/info/lfs/objects/abc"), None);
    }

    #[test]
    fn ml_layout_paths() {
        let f = folder(Kind::Model, "o/n", "main", 1700000000000);
        assert_eq!(f, "models/o/n/main_2023-11-14T22:13:20.000Z");
        assert_eq!(
            file_path(Kind::Model, &f, "config.json"),
            "models/o/n/main_2023-11-14T22:13:20.000Z/model/config.json"
        );
        assert_eq!(
            file_path(Kind::Dataset, "datasets/o/d/main_1", "a.csv"),
            "datasets/o/d/main_1/dataset/a.csv"
        );
        assert_eq!(
            info_folder(
                "models/o/n",
                Kind::Model,
                &format!("{f}/.jfrog_huggingface_model_info.json")
            ),
            Some(("main".into(), 1700000000000))
        );
        assert_eq!(
            info_folder("models/o/n", Kind::Model, "models/o/n/main_1/model/x.json"),
            None
        );
        assert_eq!(
            info_folder(
                "models/o/n",
                Kind::Model,
                "models/o/n/latest_lead/main/.jfrog_huggingface_model_info.json"
            ),
            None
        );
        assert_eq!(lfs_path(Kind::Model, "o/n", "ab"), "models/o/n/.lfs/ab");
    }

    #[test]
    fn commit_payload_lines() {
        let oid = "b".repeat(64);
        let body = format!(
            "{{\"key\":\"header\",\"value\":{{\"summary\":\"s\"}}}}\n\
             {{\"key\":\"file\",\"value\":{{\"content\":\"aGk=\",\"path\":\"a/b.txt\",\"encoding\":\"base64\"}}}}\n\
             {{\"key\":\"lfsFile\",\"value\":{{\"path\":\"w.bin\",\"algo\":\"sha256\",\"oid\":\"{oid}\"}}}}\n\
             {{\"key\":\"deletedFile\",\"value\":{{\"path\":\"old.txt\"}}}}\n\n"
        );
        assert_eq!(
            commit_lines(body.as_bytes()).unwrap(),
            vec![
                Line::File {
                    path: "a/b.txt".into(),
                    content: Bytes::from_static(b"hi")
                },
                Line::LfsFile {
                    path: "w.bin".into(),
                    oid
                },
                Line::Delete("old.txt".into()),
            ]
        );
        assert!(commit_lines(b"{\"key\":\"file\",\"value\":{\"path\":\"../x\"}}").is_err());
        assert!(commit_lines(b"not json").is_err());
        assert!(commit_lines(
            b"{\"key\":\"file\",\"value\":{\"path\":\"x\",\"content\":\"!!\",\"encoding\":\"base64\"}}"
        )
        .is_err());
    }

    #[test]
    fn commit_ids_are_40_hex_and_fresh() {
        let files = vec![("a".to_string(), "1".to_string())];
        let a = commit_oid(None, "o/n", "main", &files);
        let b = commit_oid(Some(&a), "o/n", "main", &files);
        assert!(is_commit_hash(&a) && is_commit_hash(&b));
        assert_ne!(a, b);
    }

    #[test]
    fn info_documents() {
        let d = info_doc(Kind::Model, "o/n", "s", &["config.json".into()], "t");
        assert_eq!(d["id"], "o/n");
        assert_eq!(d["modelId"], "o/n");
        assert_eq!(d["author"], "o");
        assert_eq!(d["siblings"][0]["rfilename"], "config.json");
        let d = info_doc(Kind::Dataset, "x", "s", &[], "t");
        assert!(d.get("modelId").is_none());
        assert_eq!(d["author"], "");
    }

    #[test]
    fn upstream_revisions() {
        let sha = "c".repeat(40);
        let doc = json!({"sha": sha, "lastModified": "2024-01-02T03:04:05.000Z"});
        assert_eq!(upstream_revision(&doc), Some((sha.clone(), 1704164645000)));
        assert_eq!(upstream_revision(&json!({"sha": sha})), Some((sha, 0)));
        assert_eq!(upstream_revision(&json!({"sha": "short"})), None);
    }

    #[test]
    fn hub_headers_are_added_to_successes_only() {
        let ok = with_hub_headers(StatusCode::OK.into_response(), "abc", "dd");
        assert_eq!(ok.headers()["x-repo-commit"], "abc");
        assert_eq!(ok.headers()[header::ETAG], "\"dd\"");
        let mut tagged = StatusCode::OK.into_response();
        tagged
            .headers_mut()
            .insert(header::ETAG, HeaderValue::from_static("\"x\""));
        assert_eq!(
            with_hub_headers(tagged, "abc", "dd").headers()[header::ETAG],
            "\"x\""
        );
        let nf = with_hub_headers(StatusCode::NOT_FOUND.into_response(), "abc", "dd");
        assert!(nf.headers().get("x-repo-commit").is_none());
        assert_eq!(repo_not_found("o/n").status(), StatusCode::NOT_FOUND);
    }
}
