//! PyPI under `/repository/<r>/` as Nexus serves it (N6.4,
//! REQ-NEXUS-FMT-A-060..065): the parts the native handler cannot answer.
//!
//! - Upload: the twine multipart `POST /` is checked here (missing `content`
//!   part, write policy at the Nexus path `packages/<p>/<v>/<file>`), sent
//!   on to the native upload and answered `200` with an empty body. The
//!   name as sent and the form metadata (summary, keywords, ...) are kept in
//!   migration **627_nexus_pypi_uploads.sql**: the asset shows
//!   `pypi:{name, version}` and `pypi.<field>` searches match the form.
//! - Hosted `simple/` pages (HTML and PEP 691 JSON, negotiated) are built
//!   from the artifact rows, so the versions, hashes, sizes, upload times
//!   and sidecar digests come from one place; a group merges its members'
//!   files (hosted members from their rows, the others from their native
//!   pages) by file name.
//! - `POST /pypi`: the legacy XML-RPC `search`, over the hosted rows.

use std::collections::{BTreeSet, HashMap};

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};
use sha1::Digest;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::handlers::escape_like_literal;
use crate::api::handlers::pypi::normalize_pep503;
use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::pypi::{self, Read};
use super::pypi_index::{self as index, FileEntry, Form};

/// The largest upload held in memory to read its form.
const MAX_UPLOAD: usize = 512 << 20;
/// The largest XML-RPC call read.
const MAX_CALL: usize = 1 << 20;
/// Nexus's text for an upload without a file part.
pub const NO_CONTENT: &str = "Invalid multipart upload: missing required 'content' field";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
}

/// Answers what the Nexus layer answers itself; gives the request back for
/// the native route otherwise.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let kind = ctx.repo.kind;
    if path.trim_end_matches('/') == "/pypi" {
        // Only the XML-RPC POST lives there.
        return Ok(match *method {
            Method::POST => xmlrpc(ctx, request).await,
            _ => not_found(*method == Method::HEAD),
        });
    }
    if *method == Method::POST && kind == NexusType::Hosted && matches!(path, "/" | "") {
        return Ok(upload(ctx, request).await);
    }
    if !matches!(*method, Method::GET | Method::HEAD) || kind == NexusType::Proxy {
        return Err(Box::new(request));
    }
    let Some(read) = pypi::read_of(path) else {
        return Err(Box::new(request));
    };
    if matches!(read, Read::Package { .. }) {
        return Err(Box::new(request));
    }
    let accept = request
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let form = match read {
        Read::RootJson | Read::ProjectJson(_) => Form::Json,
        _ => index::negotiate(accept.as_deref()),
    };
    let head = *method == Method::HEAD;
    let slash = path.ends_with('/');
    let answer = match &read {
        Read::Root | Read::RootJson => {
            let projects = match kind {
                NexusType::Group => group_projects(ctx, request).await,
                _ => hosted_projects(ctx.state, ctx.repo).await,
            };
            match projects {
                Ok((names, at)) => page(form, &names, None, at, slash, head),
                Err(resp) => resp,
            }
        }
        Read::Project(p) | Read::ProjectJson(p) => {
            let project = normalize_pep503(p);
            let files = match kind {
                NexusType::Group => group_files(ctx, &project, request).await,
                _ => hosted_files(ctx.state, ctx.repo, &project).await,
            };
            match files {
                Ok(files) if files.is_empty() => not_found(head),
                Ok(files) => {
                    let at = files.iter().filter_map(|f| f.upload_time).max();
                    let names = BTreeSet::from([project]);
                    page(form, &names, Some(&files), at, slash, head)
                }
                Err(resp) => resp,
            }
        }
        Read::Package { .. } => unreachable!("handled above"),
    };
    Ok(answer)
}

fn not_found(head: bool) -> Response {
    let resp = NexusError::html(StatusCode::NOT_FOUND).into_response();
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// A rendered page: the body in `form`, its type, `ETag` (sha1 of the
/// body), `Last-Modified` (the newest file, or now) and length.
fn page(
    form: Form,
    names: &BTreeSet<String>,
    files: Option<&[FileEntry]>,
    at: Option<DateTime<Utc>>,
    slash: bool,
    head: bool,
) -> Response {
    let (body, content_type) = match (form, files) {
        (Form::Json, None) => (index::root_json(names).to_string(), index::JSON_TYPE),
        (Form::Html, None) => (index::root_html(names), index::HTML_TYPE),
        (Form::Json, Some(f)) => {
            let p = names.iter().next().map(String::as_str).unwrap_or("");
            (index::project_json(p, f).to_string(), index::JSON_TYPE)
        }
        (Form::Html, Some(f)) => {
            let p = names.iter().next().map(String::as_str).unwrap_or("");
            (
                index::project_html(p, f, index::link_prefix(slash)),
                index::HTML_TYPE,
            )
        }
    };
    let etag = format!("\"{}\"", hex::encode(sha1::Sha1::digest(body.as_bytes())));
    let at = at.unwrap_or_else(Utc::now);
    let len = body.len();
    let mut resp = if head {
        Response::new(Body::empty())
    } else {
        Response::new(Body::from(body))
    };
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    if let Ok(v) = HeaderValue::from_str(&at.format("%a, %d %b %Y %H:%M:%S GMT").to_string()) {
        h.insert(header::LAST_MODIFIED, v);
    }
    resp
}

/// One live file row of a hosted PyPI repository.
#[derive(Debug, arsenal_store::FromRow)]
struct FileRow {
    path: String,
    version: Option<String>,
    size_bytes: i64,
    checksum_sha256: String,
    storage_key: String,
    created_at: DateTime<Utc>,
    /// `Requires-Python` of the distribution, as the upload stored it
    /// (the form field, else the archive's metadata).
    requires_python: Option<String>,
}

/// `(project, file)` of a native hosted path (`<p>/<v>/<file>`), via its
/// Nexus path; `None` for anything that is not a distribution file.
fn project_and_file(native: &str) -> Option<(String, String, String)> {
    let nexus = pypi::asset_path(native);
    let mut segs = nexus.split('/');
    if segs.next() != Some("packages") {
        return None;
    }
    let project = segs.next()?.to_string();
    let file = nexus.rsplit('/').next()?.to_string();
    if file.ends_with(".metadata") || file.is_empty() {
        return None;
    }
    Some((project, file, nexus))
}

/// The projects of the hosted `repo` and the newest upload.
async fn hosted_projects(
    state: &SharedState,
    repo: &Resolved,
) -> Result<(BTreeSet<String>, Option<DateTime<Utc>>), Response> {
    let rows: Vec<(String, DateTime<Utc>)> = arsenal_store::query_as(
        "SELECT path, created_at FROM artifacts WHERE repository_id = $1 AND is_deleted = false",
    )
    .bind(repo.repo.id)
    .fetch_all(&state.db)
    .await
    .map_err(db_error)?;
    let mut names = BTreeSet::new();
    let mut at = None;
    for (path, created) in rows {
        if let Some((p, _, _)) = project_and_file(&path) {
            names.insert(p);
            at = at.max(Some(created));
        }
    }
    Ok((names, at))
}

/// The files of `project` (normalized) in the hosted `repo`, by file name.
async fn hosted_files(
    state: &SharedState,
    repo: &Resolved,
    project: &str,
) -> Result<Vec<FileEntry>, Response> {
    let rows: Vec<FileRow> = arsenal_store::query_as(
        "SELECT a.path, a.version, a.size_bytes, a.checksum_sha256, a.storage_key, a.created_at, \
                am.metadata -> 'pkg_info' ->> 'requires_python' AS requires_python \
         FROM artifacts a LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false \
           AND (a.name = $2 OR ltrim(a.path, '/') LIKE $3 ESCAPE '\\')",
    )
    .bind(repo.repo.id)
    .bind(project)
    .bind(format!("{}/%", escape_like_literal(project)))
    .fetch_all(&state.db)
    .await
    .map_err(db_error)?;
    let mut out = Vec::new();
    for row in rows {
        let Some((p, file, nexus)) = project_and_file(&row.path) else {
            continue;
        };
        if p != project {
            continue;
        }
        let sha256 = row.checksum_sha256.trim().to_lowercase();
        let metadata_sha256 = if file.ends_with(".whl") {
            pypi::sidecar(state, repo, &row.storage_key, &sha256)
                .await
                .map(|s| s.sha256.clone())
        } else {
            None
        };
        out.push(FileEntry {
            filename: file,
            path: nexus,
            sha256: Some(sha256),
            metadata_sha256,
            // pip skips a file whose `data-requires-python` excludes the running
            // interpreter; without it an incompatible newest version is chosen.
            requires_python: row.requires_python.filter(|rp| !rp.trim().is_empty()),
            size: Some(row.size_bytes),
            upload_time: Some(row.created_at),
            version: row.version,
        });
    }
    out.sort_by(|a, b| a.filename.cmp(&b.filename));
    Ok(out)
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

fn is_hosted_pypi(m: &Resolved) -> bool {
    m.kind == NexusType::Hosted && m.format == "pypi"
}

/// The native HTML page `tail` (below `simple/`) of the member `m`.
async fn member_page(
    native: &axum::Router,
    parts: &axum::http::request::Parts,
    m: &str,
    tail: &str,
) -> Option<String> {
    let uri = format!("/pypi/{}/simple/{tail}", urlencoding::encode(m));
    let mut req = super::npm::request_like(parts, Method::GET, &uri, Bytes::new()).ok()?;
    pypi::prepare_page_request(&mut req);
    let resp = match native.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    if resp.status() != StatusCode::OK || resp.headers().contains_key(header::CONTENT_ENCODING) {
        return None;
    }
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a member's simple-index HTML page, capped at 64 MiB (#1608)
    let bytes = axum::body::to_bytes(resp.into_body(), 64 << 20)
        .await
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The union of the members' projects.
async fn group_projects(
    ctx: &Ctx<'_>,
    request: Request,
) -> Result<(BTreeSet<String>, Option<DateTime<Utc>>), Response> {
    let (parts, _) = request.into_parts();
    let mut names = BTreeSet::new();
    let mut at = None;
    for m in members(ctx.state, ctx.repo).await {
        if is_hosted_pypi(&m) {
            let (n, t) = hosted_projects(ctx.state, &m).await?;
            names.extend(n);
            at = at.max(t);
        } else if let Some(html) = member_page(ctx.native, &parts, &m.repo.key, "").await {
            let mount = pypi::simple_mount(&m.repo.key);
            names.extend(pypi::anchors(&html).iter().filter_map(|a| {
                pypi::nexus_href(&a.href, &mount, true)
                    .map(|h| normalize_pep503(h.trim_end_matches('/')))
            }));
        }
    }
    Ok((names, at))
}

/// The members' files of `project`, merged by file name.
async fn group_files(
    ctx: &Ctx<'_>,
    project: &str,
    request: Request,
) -> Result<Vec<FileEntry>, Response> {
    let (parts, _) = request.into_parts();
    let mut lists = Vec::new();
    let tail = format!("{}/", urlencoding::encode(project));
    for m in members(ctx.state, ctx.repo).await {
        if is_hosted_pypi(&m) {
            lists.push(hosted_files(ctx.state, &m, project).await?);
        } else if let Some(html) = member_page(ctx.native, &parts, &m.repo.key, &tail).await {
            let mount = pypi::simple_mount(&m.repo.key);
            lists.push(
                pypi::anchors(&html)
                    .iter()
                    .filter_map(|a| {
                        let href = pypi::nexus_href(&a.href, &mount, false)?;
                        index::entry_of_anchor(&href, &a.attrs, &a.text)
                    })
                    .collect(),
            );
        }
    }
    Ok(index::merge(lists))
}

/// The fields of a multipart upload: text fields by name, and the file
/// name of the `content` part (`Some("")` when it has none).
#[derive(Debug, Default)]
struct UploadForm {
    fields: HashMap<String, String>,
    content: Option<String>,
}

async fn read_form(content_type: &str, body: Bytes) -> Option<UploadForm> {
    let boundary = multer::parse_boundary(content_type).ok()?;
    let stream = futures::stream::once(async move { Ok::<_, std::io::Error>(body) });
    let mut mp = multer::Multipart::new(stream, boundary);
    let mut form = UploadForm::default();
    while let Ok(Some(field)) = mp.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        if name == "content" {
            form.content = Some(field.file_name().unwrap_or("").to_string());
            continue;
        }
        if let Ok(text) = field.text().await {
            form.fields.entry(name).or_insert(text);
        }
    }
    Some(form)
}

/// The form fields kept for search: everything but the protocol fields.
pub fn form_metadata(fields: &HashMap<String, String>) -> Value {
    let skip = [
        ":action",
        "protocol_version",
        "md5_digest",
        "sha256_digest",
        "blake2_256_digest",
    ];
    let map: serde_json::Map<String, Value> = fields
        .iter()
        .filter(|(k, v)| !skip.contains(&k.as_str()) && !v.is_empty())
        .map(|(k, v)| (k.clone(), json!(v)))
        .collect();
    Value::Object(map)
}

/// The twine upload (`POST /` of a hosted repository).
async fn upload(ctx: &Ctx<'_>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    // The upload is read whole to see its form before the native upload.
    #[allow(clippy::disallowed_methods)]
    let Ok(body) = axum::body::to_bytes(body, MAX_UPLOAD).await
    else {
        return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
            .into_response();
    };
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let Some(form) = read_form(content_type, body.clone()).await else {
        return NexusError::plain(StatusCode::BAD_REQUEST, "Invalid multipart upload")
            .into_response();
    };
    let Some(file) = form.content.clone().filter(|f| !f.is_empty()) else {
        return NexusError::plain(StatusCode::BAD_REQUEST, NO_CONTENT).into_response();
    };
    let sent_name = form.fields.get("name").cloned().unwrap_or_default();
    let project = normalize_pep503(&sent_name);
    let version = form.fields.get("version").cloned().unwrap_or_default();
    let native_path = format!("{project}/{version}/{file}");
    let nexus_path = format!("packages/{native_path}");
    let repo = ctx.repo;
    let current = match super::policy::current(&ctx.state.db, repo.repo.id, &native_path).await {
        Ok(c) => c,
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &repo.write_policy(),
        "pypi",
        &repo.repo.key,
        &nexus_path,
        current.is_some(),
    ) {
        return refusal;
    }
    let uri = format!("/pypi/{}/", urlencoding::encode(&repo.repo.key));
    let req = match super::npm::request_like(&parts, Method::POST, &uri, body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let resp = match ctx.native.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    if !resp.status().is_success() {
        return resp;
    }
    let recorded = arsenal_store::query(
        "INSERT INTO nexus_pypi_uploads (artifact_id, name, form) \
         SELECT id, $3, $4 FROM artifacts \
          WHERE repository_id = $1 AND path IN ($2, '/' || $2) AND is_deleted = false \
         ON CONFLICT (artifact_id) DO UPDATE SET name = EXCLUDED.name, form = EXCLUDED.form",
    )
    .bind(repo.repo.id)
    .bind(&native_path)
    .bind(&sent_name)
    .bind(form_metadata(&form.fields))
    .execute(&ctx.state.db)
    .await;
    if let Err(e) = recorded {
        tracing::warn!(error = %e, "nexus pypi: upload form not recorded");
    }
    let mut ok = Response::new(Body::empty());
    ok.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(0));
    ok
}

/// The upload form of each artifact of `ids` (`name as sent`, form).
pub(crate) async fn forms(
    db: &arsenal_store::StorePool,
    ids: &[Uuid],
) -> HashMap<Uuid, (String, Value)> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let rows: Vec<(Uuid, String, Value)> = arsenal_store::query_as(
        "SELECT artifact_id, name, form FROM nexus_pypi_uploads WHERE artifact_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    rows.into_iter().map(|(id, n, f)| (id, (n, f))).collect()
}

/// Whether the form `value` of a field matches `pred`: the whole value or
/// any of its comma/space separated words.
pub fn form_value_matches(value: &str, pred: impl Fn(&str) -> bool) -> bool {
    pred(value)
        || value
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|w| !w.is_empty())
            .any(pred)
}

// ------------------------------------------------------------- XML-RPC ----

static METHOD: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?s)<methodName>\s*([^<]*?)\s*</methodName>").expect("method regex"));
static MEMBER: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?s)<member>\s*<name>\s*([^<]*?)\s*</name>\s*<value>(.*?)</value>\s*</member>")
        .expect("member regex")
});
static STRING: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?s)<string>([^<]*)</string>").expect("string regex"));
static OPERATOR: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?s)</struct>\s*</value>\s*</param>\s*<param>\s*<value>\s*(?:<string>)?\s*([A-Za-z]+)",
    )
    .expect("operator regex")
});

/// A parsed `search(spec, operator)` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchCall {
    /// `(field, values)` pairs of the spec struct.
    pub spec: Vec<(String, Vec<String>)>,
    /// `true` for `and`.
    pub all: bool,
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Parses an XML-RPC `search` call; `Err` carries the fault text.
pub fn parse_search(body: &str) -> Result<SearchCall, String> {
    let method = METHOD
        .captures(body)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .ok_or_else(|| "not an XML-RPC call".to_string())?;
    if method != "search" {
        return Err(format!("unsupported method {method}"));
    }
    let spec = MEMBER
        .captures_iter(body)
        .map(|c| {
            let name = c[1].to_string();
            let value = &c[2];
            let values: Vec<String> = if value.contains("<string>") {
                STRING
                    .captures_iter(value)
                    .map(|s| unescape(s[1].trim()))
                    .collect()
            } else {
                vec![unescape(value.trim())]
            };
            (name, values)
        })
        .collect();
    let all = OPERATOR
        .captures(body)
        .is_some_and(|c| c[1].eq_ignore_ascii_case("and"));
    Ok(SearchCall { spec, all })
}

/// One searchable release: project, version, the name as sent and form.
#[derive(Debug, Clone, Default)]
pub struct Release {
    pub project: String,
    pub version: String,
    pub form: Value,
}

impl Release {
    fn field(&self, name: &str) -> Option<String> {
        match name {
            "name" => Some(self.project.clone()),
            "version" => Some(self.version.clone()),
            _ => self
                .form
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_string),
        }
    }

    fn matches_term(&self, field: &str, term: &str) -> bool {
        let Some(have) = self.field(field) else {
            return false;
        };
        let term = term.to_lowercase();
        match field {
            "name" => {
                let sent = self
                    .form
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase();
                have.contains(&normalize_pep503(&term)) || sent.contains(&term)
            }
            "version" => have == term,
            _ => have.to_lowercase().contains(&term),
        }
    }

    /// Whether the release answers `call`.
    pub fn matches(&self, call: &SearchCall) -> bool {
        let mut each = call
            .spec
            .iter()
            .map(|(field, values)| values.iter().any(|v| self.matches_term(field, v)));
        if call.all {
            !call.spec.is_empty() && each.all(|m| m)
        } else {
            each.any(|m| m)
        }
    }
}

/// The `methodResponse` of `hits` (one array parameter).
pub fn search_response(hits: &[Release]) -> String {
    let mut data = String::new();
    for r in hits {
        let summary = r.field("summary").unwrap_or_default();
        data.push_str(&format!(
            "<value><struct>\
             <member><name>_pypi_ordering</name><value><int>0</int></value></member>\
             <member><name>name</name><value><string>{}</string></value></member>\
             <member><name>summary</name><value><string>{}</string></value></member>\
             <member><name>version</name><value><string>{}</string></value></member>\
             </struct></value>",
            xml_escape(&r.project),
            xml_escape(&summary),
            xml_escape(&r.version)
        ));
    }
    let data = if data.is_empty() {
        "<data/>".to_string()
    } else {
        format!("<data>{data}</data>")
    };
    format!(
        "<?xml version='1.0'?>\n<methodResponse><params><param><value><array>{data}</array></value></param></params></methodResponse>\n"
    )
}

/// An XML-RPC fault.
pub fn fault(text: &str) -> String {
    format!(
        "<?xml version='1.0'?>\n<methodResponse><fault><value><struct>\
         <member><name>faultCode</name><value><int>1</int></value></member>\
         <member><name>faultString</name><value><string>{}</string></value></member>\
         </struct></value></fault></methodResponse>\n",
        xml_escape(text)
    )
}

fn xml_response(body: String) -> Response {
    let mut resp = Response::new(Body::from(body));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml"),
    );
    resp
}

/// The releases of the hosted `repo`, one per project and version.
async fn releases(state: &SharedState, repo: &Resolved) -> Vec<Release> {
    let rows: Vec<(Uuid, String, Option<String>)> = arsenal_store::query_as(
        "SELECT id, path, version FROM artifacts \
         WHERE repository_id = $1 AND is_deleted = false ORDER BY path",
    )
    .bind(repo.repo.id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let ids: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
    let forms = forms(&state.db, &ids).await;
    let mut out: Vec<Release> = Vec::new();
    for (id, path, version) in rows {
        let Some((project, file, _)) = project_and_file(&path) else {
            continue;
        };
        let version = version
            .or_else(|| crate::api::handlers::pypi::version_from_pypi_filename(&file))
            .unwrap_or_default();
        let mut form = forms.get(&id).map(|f| f.1.clone()).unwrap_or(json!({}));
        if let (Some((sent, _)), Some(o)) = (forms.get(&id), form.as_object_mut()) {
            o.insert("name".into(), json!(sent));
        }
        match out
            .iter_mut()
            .find(|r| r.project == project && r.version == version)
        {
            Some(r) if r.form.as_object().is_none_or(|o| o.is_empty()) => r.form = form,
            Some(_) => {}
            None => out.push(Release {
                project,
                version,
                form,
            }),
        }
    }
    out
}

/// `POST /pypi`: the XML-RPC `search` over the hosted rows (of the
/// repository, or of a group's hosted members).
async fn xmlrpc(ctx: &Ctx<'_>, request: Request) -> Response {
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: an XML-RPC search call, capped at MAX_CALL (1 MiB) (#1608)
    let Ok(body) = axum::body::to_bytes(request.into_body(), MAX_CALL).await
    else {
        return xml_response(fault("call too large"));
    };
    let call = match parse_search(&String::from_utf8_lossy(&body)) {
        Ok(c) => c,
        Err(text) => return xml_response(fault(&text)),
    };
    let found = match ctx.repo.kind {
        NexusType::Group => members(ctx.state, ctx.repo).await,
        _ => Vec::new(),
    };
    let repos: Vec<&Resolved> = match ctx.repo.kind {
        NexusType::Group => found.iter().collect(),
        _ => vec![ctx.repo],
    };
    let mut hits = Vec::new();
    for r in repos.into_iter().filter(|r| is_hosted_pypi(r)) {
        hits.extend(
            releases(ctx.state, r)
                .await
                .into_iter()
                .filter(|rel| rel.matches(&call)),
        );
    }
    xml_response(search_response(&hits))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALL: &str = "<?xml version='1.0'?><methodCall><methodName>search</methodName><params><param><value><struct><member><name>name</name><value><string>ep-rpc-pkg</string></value></member></struct></value></param><param><value><string>or</string></value></param></params></methodCall>";

    #[test]
    fn parses_a_search_call() {
        let c = parse_search(CALL).unwrap();
        assert_eq!(c.spec, vec![("name".into(), vec!["ep-rpc-pkg".into()])]);
        assert!(!c.all);
        let and = CALL.replace("<string>or</string>", "<string>and</string>");
        assert!(parse_search(&and).unwrap().all);
        let arr = CALL.replace(
            "<value><string>ep-rpc-pkg</string></value></member>",
            "<value><array><data><value><string>a</string></value><value><string>b</string></value></data></array></value></member>",
        );
        assert_eq!(parse_search(&arr).unwrap().spec[0].1, ["a", "b"]);
        assert!(parse_search("<methodCall><methodName>list</methodName></methodCall>").is_err());
        assert!(parse_search("junk").is_err());
    }

    #[test]
    fn releases_match_and_render() {
        let rel = Release {
            project: "ep-rpc-pkg".into(),
            version: "1.0.0".into(),
            form: json!({"name": "Ep.Rpc_Pkg", "summary": "Hello <World>", "keywords": "a,b"}),
        };
        let call = parse_search(CALL).unwrap();
        assert!(rel.matches(&call));
        let other = SearchCall {
            spec: vec![("name".into(), vec!["nope".into()])],
            all: false,
        };
        assert!(!rel.matches(&other));
        let both = SearchCall {
            spec: vec![
                ("summary".into(), vec!["world".into()]),
                ("version".into(), vec!["1.0.0".into()]),
            ],
            all: true,
        };
        assert!(rel.matches(&both));
        assert!(!rel.matches(&SearchCall {
            spec: vec![],
            all: false
        }));
        let out = search_response(std::slice::from_ref(&rel));
        let line = out.lines().nth(1).unwrap();
        assert!(line.starts_with("<methodResponse><params><param><value><array><data><value>"));
        assert!(line.ends_with("</data></array></value></param></params></methodResponse>"));
        assert!(line.contains("Hello &lt;World&gt;"));
        assert!(search_response(&[]).contains("<array><data/></array>"));
        assert!(fault("x").contains("<fault>"));
    }

    #[test]
    fn form_metadata_and_matching() {
        let fields = HashMap::from([
            (":action".to_string(), "file_upload".to_string()),
            ("keywords".to_string(), "kwa,kwb".to_string()),
            ("summary".to_string(), String::new()),
        ]);
        assert_eq!(form_metadata(&fields), json!({"keywords": "kwa,kwb"}));
        assert!(form_value_matches("kwa,kwb", |w| w == "kwb"));
        assert!(form_value_matches("kwa kwb", |w| w == "kwa"));
        assert!(!form_value_matches("kwa,kwb", |w| w == "kwc"));
    }

    #[test]
    fn native_paths_name_project_and_file() {
        assert_eq!(
            project_and_file("a-b/1.0/a_b-1.0-py3-none-any.whl"),
            Some((
                "a-b".into(),
                "a_b-1.0-py3-none-any.whl".into(),
                "packages/a-b/1.0/a_b-1.0-py3-none-any.whl".into()
            ))
        );
        assert_eq!(
            project_and_file("a/1.0/a-1.0-py3-none-any.whl.metadata"),
            None
        );
        assert_eq!(project_and_file("simple/a/"), None);
    }

    #[tokio::test]
    async fn reads_the_upload_form() {
        let body = "--XX\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\nEp.Up_Pkg\r\n\
--XX\r\nContent-Disposition: form-data; name=\"content\"; filename=\"f.whl\"\r\n\r\nPK\r\n--XX--\r\n";
        let f = read_form("multipart/form-data; boundary=XX", Bytes::from(body))
            .await
            .unwrap();
        assert_eq!(f.fields["name"], "Ep.Up_Pkg");
        assert_eq!(f.content.as_deref(), Some("f.whl"));
        let body = "--XX\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\nx\r\n--XX--\r\n";
        let f = read_form("multipart/form-data; boundary=XX", Bytes::from(body))
            .await
            .unwrap();
        assert!(f.content.is_none());
        assert!(read_form("text/plain", Bytes::new()).await.is_none());
    }
}
