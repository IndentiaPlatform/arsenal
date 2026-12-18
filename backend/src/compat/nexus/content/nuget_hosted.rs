//! NuGet hosted and group repositories under `/repository/<r>/` as Nexus
//! serves them (N6.6, REQ-NEXUS-FMT-A-080..087): the parts the native NuGet
//! routes do not answer the Nexus way. Proxies stay with [`super::nuget`].
//!
//! - Push: `PUT <r>/` and `PUT <r>/symbols` are read whole. A symbol package
//!   (pushed to `symbols`, a `SymbolsPackage`, or a legacy
//!   `*.symbols.nupkg` file name) is stored next to its package as
//!   `<id>/<v>/<id>.<v>.snupkg` (`.symbols.nupkg` for the legacy name);
//!   without a `.pdb` inside it is a `400` OData error. Every portable PDB
//!   in it is published under `symbols/<pdb>/<guid>1/<pdb>`. Anything else
//!   goes to the native push and its `.nuspec` is kept
//!   (`nexus_nuget_nuspecs`, migration **629**). A group takes no push (`404`).
//! - V3 reads built from the artifact rows and the kept `.nuspec`s: the flat
//!   container (`v3/content/<id>/index.json`, `.nupkg`, `<id>.nuspec`),
//!   registrations (`v3/registration/[<n>/]<id>/index.json` and
//!   `<id>/<v>.json`, anything else a `404` with Nexus's text), catalog
//!   entries (`v3/catalog/<id>.<v>.json`) and search (`v3/query/<n>`).
//! - V2 OData: the service document, `$metadata`, `Packages(Id,Version)`,
//!   `FindPackagesById()`, `Search()` with their `$count`s, the deprecation
//!   error of an unfiltered `Packages()`, `package-versions/<id>` and the
//!   package at `<id>/<v>`.
//! - Symbols: `symbols/index.json` and the published PDBs, readable without
//!   credentials ([`anonymous`]).
//! - A group merges its hosted members (the first member per version wins);
//!   when none of them has anything it leaves the read to the native group.

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sha2::Digest;
use std::collections::HashMap;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::nuget_meta::{self as meta, Package, Urls};
use super::nuget_symbols as sym;

/// The largest package read whole on a push.
const MAX_PACKAGE: usize = 512 << 20;
/// A package as Nexus sends it.
pub const ZIP_TYPE: &str = "application/zip";
const JSON_TYPE: &str = "application/json";
const XML_TYPE: &str = "application/xml";
const TEXT_TYPE: &str = "text/plain";
const PDB_TYPE: &str = "application/octet-stream";
const NO_PDB: &str = "Symbol package must contain at least one .pdb file.";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
    /// `<scheme>://<host>` of the request.
    pub base_url: &'a str,
}

impl Ctx<'_> {
    fn rb(&self) -> String {
        super::nuget::repo_base(self.base_url, &self.repo.repo.key)
    }
}

/// What a request below the repository asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    SymbolsIndex,
    Pdb(String),
    Versions(String),
    /// `(id, version, file)` in the flat container.
    ContentFile(String, String, String),
    /// Registration path below the base, with the ordinal it came with.
    Registration(Option<String>, String),
    Catalog(String),
    Search,
    ServiceDocument,
    Metadata,
    Entry(String, String),
    FindById {
        count: bool,
    },
    SearchV2 {
        count: bool,
    },
    Deprecated,
    PackageVersions(String),
    /// `<id>/<v>`: the package itself.
    Package(String, String),
    /// `<id>/<v>/<file>`: a symbol package file.
    SymbolFile(String, String, SymbolKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    Snupkg,
    Legacy,
}

impl SymbolKind {
    fn ext(self) -> &'static str {
        match self {
            Self::Snupkg => "snupkg",
            Self::Legacy => "symbols.nupkg",
        }
    }
}

fn is_ordinal(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `rest` without a leading resource ordinal (`3/<id>/index.json`).
pub fn split_ordinal(rest: &str) -> (Option<String>, &str) {
    match rest.split_once('/') {
        Some((n, tail)) if is_ordinal(n) && tail.contains('/') => (Some(n.to_string()), tail),
        _ => (None, rest),
    }
}

/// The read `path` (decoded, leading `/`) names, if the Nexus layer answers it.
pub fn parse_read(path: &str) -> Option<Read> {
    let p = path.strip_prefix('/')?;
    match p {
        "" => return Some(Read::ServiceDocument),
        "$metadata" => return Some(Read::Metadata),
        "symbols/index.json" => return Some(Read::SymbolsIndex),
        "FindPackagesById()" => return Some(Read::FindById { count: false }),
        "FindPackagesById()/$count" => return Some(Read::FindById { count: true }),
        "Search()" => return Some(Read::SearchV2 { count: false }),
        "Search()/$count" => return Some(Read::SearchV2 { count: true }),
        "Packages" | "Packages()" | "Packages/$count" | "Packages()/$count" => {
            return Some(Read::Deprecated)
        }
        _ => {}
    }
    if p.starts_with("symbols/") {
        return sym::lookup_path(p).map(Read::Pdb);
    }
    if let Some(rest) = p.strip_prefix("v3/content/") {
        let (_, rest) = split_ordinal(rest);
        let segs: Vec<&str> = rest.split('/').collect();
        return match segs.as_slice() {
            [id, "index.json"] if !id.is_empty() => Some(Read::Versions(id.to_lowercase())),
            [id, v, file] if !id.is_empty() && !v.is_empty() => Some(Read::ContentFile(
                id.to_lowercase(),
                v.to_lowercase(),
                file.to_lowercase(),
            )),
            _ => None,
        };
    }
    if let Some(rest) = p.strip_prefix("v3/registration/") {
        let (n, rest) = split_ordinal(rest);
        return Some(Read::Registration(n, rest.to_string()));
    }
    if let Some(rest) = p.strip_prefix("v3/catalog/") {
        let name = rest.strip_suffix(".json")?;
        return (!name.is_empty() && !name.contains('/'))
            .then(|| Read::Catalog(name.to_lowercase()));
    }
    if let Some(rest) = p.strip_prefix("v3/query/") {
        return (!rest.is_empty() && !rest.contains('/')).then_some(Read::Search);
    }
    if let Some(id) = p.strip_prefix("package-versions/") {
        return (!id.is_empty() && !id.contains('/'))
            .then(|| Read::PackageVersions(id.to_lowercase()));
    }
    if let Some(seg) = p.strip_suffix("/$value").or(Some(p)) {
        if let Some((id, v)) = meta::packages_key(seg) {
            return Some(if seg.len() == p.len() {
                Read::Entry(id, v)
            } else {
                Read::Package(id.to_lowercase(), v.to_lowercase())
            });
        }
    }
    let segs: Vec<&str> = p.split('/').collect();
    let reserved = |s: &str| matches!(s, "v2" | "v3" | "api" | "symbols");
    match segs.as_slice() {
        [id, v] if !id.is_empty() && !v.is_empty() && !reserved(id) => {
            Some(Read::Package(id.to_lowercase(), v.to_lowercase()))
        }
        [id, v, file] if !id.is_empty() && !v.is_empty() && !reserved(id) => {
            let f = file.to_ascii_lowercase();
            let kind = if f.ends_with(".symbols.nupkg") {
                SymbolKind::Legacy
            } else if f.ends_with(".snupkg") {
                SymbolKind::Snupkg
            } else {
                return None;
            };
            Some(Read::SymbolFile(id.to_lowercase(), v.to_lowercase(), kind))
        }
        _ => None,
    }
}

/// Answers what the Nexus layer answers itself; gives the request back for
/// the native route otherwise.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    match (ctx.repo.kind, method.clone()) {
        (NexusType::Hosted, Method::PUT) => match path {
            "/" => Ok(push(ctx, false, request).await),
            "/symbols" | "/symbols/" => Ok(push(ctx, true, request).await),
            _ => Err(Box::new(request)),
        },
        (NexusType::Hosted | NexusType::Group, Method::GET | Method::HEAD) => {
            let Some(read) = parse_read(path) else {
                return Err(Box::new(request));
            };
            let query = request.uri().query().map(str::to_string);
            let head = *method == Method::HEAD;
            answer_read(ctx, &read, query.as_deref(), head, request).await
        }
        _ => Err(Box::new(request)),
    }
}

/// The reads answered without credentials: the symbol index and the
/// published PDBs. `None` for anything else.
pub(crate) async fn anonymous(
    state: &SharedState,
    repo: &Resolved,
    method: &Method,
    path: &str,
    base_url: &str,
) -> Option<Response> {
    if repo.format != "nuget"
        || repo.kind == NexusType::Proxy
        || !matches!(*method, Method::GET | Method::HEAD)
    {
        return None;
    }
    let head = *method == Method::HEAD;
    match parse_read(path)? {
        Read::SymbolsIndex => Some(symbols_index(
            &super::nuget::repo_base(base_url, &repo.repo.key),
            head,
        )),
        Read::Pdb(p) => Some(pdb(state, repo, &p, head).await),
        _ => None,
    }
}

// --------------------------------------------------------------- answers ----

fn with_body(status: StatusCode, content_type: &str, body: Bytes, head: bool) -> Response {
    let len = body.len();
    let mut resp = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    resp
}

fn json_answer(doc: &Value, head: bool) -> Response {
    with_body(
        StatusCode::OK,
        JSON_TYPE,
        Bytes::from(doc.to_string()),
        head,
    )
}

fn not_found(head: bool) -> Response {
    let resp = NexusError::html(StatusCode::NOT_FOUND).into_response();
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn plain_not_found(text: &str, head: bool) -> Response {
    let resp = NexusError::plain(StatusCode::NOT_FOUND, text).into_response();
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

fn symbols_index(rb: &str, head: bool) -> Response {
    let at = format!("{rb}/symbols");
    json_answer(
        &json!({"version": "3.0.0", "resources": [
            {"@id": at, "@type": "PackagePublish/2.0.0"},
            {"@id": at, "@type": "SymbolPackagePublish/4.9.0"},
        ]}),
        head,
    )
}

async fn answer_read(
    ctx: &Ctx<'_>,
    read: &Read,
    query: Option<&str>,
    head: bool,
    request: Request,
) -> Result<Response, Box<Request>> {
    let rb = ctx.rb();
    let group = ctx.repo.kind == NexusType::Group;
    match read {
        Read::SymbolsIndex => return Ok(symbols_index(&rb, head)),
        Read::Pdb(p) => return Ok(pdb(ctx.state, ctx.repo, p, head).await),
        Read::ServiceDocument => {
            return Ok(with_body(
                StatusCode::OK,
                XML_TYPE,
                Bytes::from_static(meta::SERVICE_DOCUMENT.as_bytes()),
                head,
            ))
        }
        Read::Metadata => {
            return Ok(with_body(
                StatusCode::OK,
                XML_TYPE,
                Bytes::from_static(meta::ODATA_METADATA.as_bytes()),
                head,
            ))
        }
        Read::Deprecated => {
            return Ok(with_body(
                StatusCode::BAD_REQUEST,
                XML_TYPE,
                Bytes::from_static(meta::DEPRECATED.as_bytes()),
                head,
            ))
        }
        Read::Search => {
            let q = query_param(query, "q").unwrap_or_default();
            if let Err(text) = meta::search_terms(&q) {
                return Ok(NexusError::plain(StatusCode::BAD_REQUEST, text).into_response());
            }
        }
        _ => {}
    }
    let lid = match read {
        Read::Versions(id)
        | Read::ContentFile(id, ..)
        | Read::PackageVersions(id)
        | Read::Package(id, _)
        | Read::SymbolFile(id, ..) => Some(id.clone()),
        Read::Entry(id, _) => Some(id.to_lowercase()),
        Read::Registration(_, rest) => rest.split('/').next().map(str::to_lowercase),
        Read::FindById { .. } => query_param(query, "id").map(|i| i.to_lowercase()),
        _ => None,
    };
    let sources = match sources(ctx).await {
        Ok(s) => s,
        Err(resp) => return Ok(resp),
    };
    let found = match packages(ctx.state, &sources, lid.as_deref()).await {
        Ok(f) => f,
        Err(resp) => return Ok(resp),
    };
    if group && found.is_empty() && sources.len() < ctx.repo.members().len() {
        // Nothing in the hosted members: the native group asks the others.
        return Err(Box::new(request));
    }
    let resp = match read {
        Read::Versions(id) => match found.get(id) {
            Some(ps) => json_answer(&meta::versions_document(&ps.packages()), head),
            None => plain_not_found("The specified blob does not exist.", head),
        },
        Read::ContentFile(id, v, file) => {
            let Some(e) = found.get(id).and_then(|ps| ps.version(v)) else {
                return Ok(not_found(head));
            };
            if *file == format!("{id}.{v}.nupkg") {
                serve_row(ctx.state, &e.source, &e.row, ZIP_TYPE, head).await
            } else if *file == format!("{id}.nuspec") {
                with_body(StatusCode::OK, XML_TYPE, e.nuspec.clone(), head)
            } else {
                not_found(head)
            }
        }
        Read::Package(id, v) => match found.get(id).and_then(|ps| ps.version(v)) {
            Some(e) => serve_row(ctx.state, &e.source, &e.row, ZIP_TYPE, head).await,
            None => odata_not_found(head),
        },
        Read::SymbolFile(id, v, kind) => match found.get(id).and_then(|ps| ps.version(v)) {
            Some(e) => {
                symbol_file(
                    ctx.state,
                    &e.source,
                    id,
                    &e.package.nuspec.version,
                    *kind,
                    head,
                )
                .await
            }
            None => symbol_file_any(ctx.state, &sources, id, v, *kind, head).await,
        },
        Read::Registration(n, rest) => {
            let urls = registration_urls(&rb, n.as_deref(), group);
            registration(&found, rest, &urls, head)
        }
        Read::Catalog(name) => {
            let urls = registration_urls(&rb, None, group);
            let hit = found.values().flat_map(|ps| ps.entries.iter()).find(|e| {
                format!("{}.{}", e.package.lower_id(), e.package.lower_version()) == *name
            });
            match hit {
                Some(e) => json_answer(&meta::catalog_entry(&e.package, &urls), head),
                None => not_found(head),
            }
        }
        Read::Search => {
            let urls = registration_urls(&rb, None, group);
            search(&found, query, &urls, head)
        }
        Read::Entry(id, v) => match found.get(&id.to_lowercase()) {
            Some(ps) => {
                let all = ps.packages();
                let flags = meta::latest_flags(&all);
                match all
                    .iter()
                    .position(|p| p.nuspec.version.eq_ignore_ascii_case(v))
                {
                    Some(i) => with_body(
                        StatusCode::OK,
                        XML_TYPE,
                        Bytes::from(meta::v2_entry(&all[i], flags[i], &rb, true)),
                        head,
                    ),
                    None => odata_not_found(head),
                }
            }
            None => odata_not_found(head),
        },
        Read::FindById { count } => {
            let id = lid.unwrap_or_default();
            let all = found.get(&id).map(|ps| ps.packages()).unwrap_or_default();
            let flags = meta::latest_flags(&all);
            let picked: Vec<(&Package, meta::Latest)> = all.iter().zip(flags).collect();
            v2_answer("FindPackagesById", &rb, &picked, *count, head)
        }
        Read::SearchV2 { count } => {
            let term = query_param(query, "searchTerm").unwrap_or_default();
            let pre = query_param(query, "includePrerelease")
                .is_some_and(|v| v.eq_ignore_ascii_case("true"));
            let terms: Vec<String> = term
                .split_whitespace()
                .map(|t| t.trim_end_matches('*').to_lowercase())
                .filter(|t| !t.is_empty())
                .collect();
            let mut lists: Vec<Vec<Package>> = Vec::new();
            for ps in found.values() {
                let all = ps.packages();
                if all.last().is_some_and(|p| meta::matches(&p.nuspec, &terms)) {
                    lists.push(all);
                }
            }
            lists.sort_by_key(|l| l.first().map(Package::lower_id));
            let mut picked = Vec::new();
            for all in &lists {
                let flags = meta::latest_flags(all);
                for (p, f) in all.iter().zip(flags) {
                    if pre || !meta::is_prerelease(&p.nuspec.version) {
                        picked.push((p, f));
                    }
                }
            }
            v2_answer("Search", &rb, &picked, *count, head)
        }
        Read::PackageVersions(id) => {
            let v: Vec<String> = found
                .get(id)
                .map(|ps| {
                    ps.packages()
                        .iter()
                        .map(|p| p.nuspec.version.clone())
                        .collect()
                })
                .unwrap_or_default();
            json_answer(&json!(v), head)
        }
        _ => not_found(head),
    };
    Ok(resp)
}

fn odata_not_found(head: bool) -> Response {
    with_body(
        StatusCode::NOT_FOUND,
        XML_TYPE,
        Bytes::from(meta::odata_error(404, "Not Found")),
        head,
    )
}

fn v2_answer(
    title: &str,
    rb: &str,
    picked: &[(&Package, meta::Latest)],
    count: bool,
    head: bool,
) -> Response {
    if count {
        return with_body(
            StatusCode::OK,
            TEXT_TYPE,
            Bytes::from(picked.len().to_string()),
            head,
        );
    }
    let entries: Vec<String> = picked
        .iter()
        .map(|(p, f)| meta::v2_entry(p, *f, rb, false))
        .collect();
    let body = meta::v2_feed(title, rb, &Utc::now(), &entries);
    with_body(StatusCode::OK, XML_TYPE, Bytes::from(body), head)
}

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    meta::odata_param(query, name)
}

fn registration_urls(rb: &str, ordinal: Option<&str>, group: bool) -> Urls {
    let registration = match (ordinal, group) {
        (Some(n), _) => format!("{rb}/v3/registration/{n}/"),
        (None, true) => format!("{rb}/v3/registration/0/"),
        (None, false) => format!("{rb}/v3/registration/"),
    };
    Urls {
        rb: rb.to_string(),
        registration,
    }
}

fn registration(
    found: &HashMap<String, Versions>,
    rest: &str,
    urls: &Urls,
    head: bool,
) -> Response {
    let segs: Vec<&str> = rest.split('/').collect();
    let (id, file) = match segs.as_slice() {
        [id, file] if !id.is_empty() => (id.to_lowercase(), file.to_lowercase()),
        _ => {
            return plain_not_found(
                &format!(
                    "Metadata path pattern is not \"id/version.json\" Current metadata path {rest}"
                ),
                head,
            )
        }
    };
    let Some(ps) = found.get(&id) else {
        return not_found(head);
    };
    if file == "index.json" {
        return json_answer(&meta::registration_index(&id, &ps.packages(), urls), head);
    }
    match file.strip_suffix(".json").and_then(|v| ps.version(v)) {
        Some(e) => json_answer(
            &meta::leaf(&urls.leaf(&id, &e.package.lower_version())),
            head,
        ),
        None => not_found(head),
    }
}

fn search(
    found: &HashMap<String, Versions>,
    query: Option<&str>,
    urls: &Urls,
    head: bool,
) -> Response {
    let q = query_param(query, "q").unwrap_or_default();
    let terms = meta::search_terms(&q).unwrap_or_default();
    let pre = query_param(query, "prerelease").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let skip: usize = query_param(query, "skip")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let take: usize = query_param(query, "take")
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    let mut ids: Vec<&String> = found.keys().collect();
    ids.sort();
    let hits: Vec<Value> = ids
        .into_iter()
        .filter_map(|id| meta::search_hit(&found[id].packages(), pre, &terms, urls))
        .collect();
    let total = hits.len();
    let data: Vec<Value> = hits.into_iter().skip(skip).take(take).collect();
    json_answer(&json!({"totalHits": total, "data": data}), head)
}

// ------------------------------------------------------------------ data ----

/// A `.nupkg` artifact row.
#[derive(Debug, Clone, arsenal_store::FromRow)]
struct Row {
    id: Uuid,
    path: String,
    size_bytes: i64,
    checksum_sha256: String,
    storage_key: String,
    created_at: DateTime<Utc>,
}

/// One version of a package with where it lives.
#[derive(Clone)]
struct Entry {
    package: Package,
    nuspec: Bytes,
    row: Row,
    source: Source,
}

/// The hosted repository a package comes from.
#[derive(Clone)]
struct Source {
    id: Uuid,
    location: crate::storage::StorageLocation,
}

/// The versions of one package id, sorted, one entry per version.
#[derive(Default)]
struct Versions {
    entries: Vec<Entry>,
}

impl Versions {
    fn packages(&self) -> Vec<Package> {
        self.entries.iter().map(|e| e.package.clone()).collect()
    }
    fn version(&self, lower: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.package.lower_version() == lower)
    }
}

/// The hosted repositories whose packages `ctx.repo` shows: itself, or a
/// group's hosted nuget members in order.
async fn sources(ctx: &Ctx<'_>) -> Result<Vec<Source>, Response> {
    if ctx.repo.kind != NexusType::Group {
        return Ok(vec![Source {
            id: ctx.repo.repo.id,
            location: ctx.repo.repo.storage_location(),
        }]);
    }
    let mut out = Vec::new();
    for name in ctx.repo.members() {
        match handlers::find(ctx.state, name).await {
            Ok(Some(m)) if m.format == "nuget" && m.kind == NexusType::Hosted => out.push(Source {
                id: m.repo.id,
                location: m.repo.storage_location(),
            }),
            Ok(_) => {}
            Err(e) => return Err(e.into_response()),
        }
    }
    Ok(out)
}

/// Whether `path` is a hosted package file `<id>/<v>/<id>.<v>.nupkg`.
pub fn is_package_path(path: &str) -> bool {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match segs.as_slice() {
        [id, v, file] => {
            let f = file.to_ascii_lowercase();
            !f.ends_with(".symbols.nupkg") && f == format!("{id}.{v}.nupkg").to_ascii_lowercase()
        }
        _ => false,
    }
}

async fn rows_of(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    lid: Option<&str>,
) -> arsenal_store::Result<Vec<Row>> {
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT id, ltrim(path, '/') AS path, size_bytes, checksum_sha256, storage_key, created_at \
         FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND lower(path) LIKE '%.nupkg' \
           AND ($2::text IS NULL OR lower(split_part(ltrim(path, '/'), '/', 1)) = $2) \
         ORDER BY created_at",
    )
    .bind(repository_id)
    .bind(lid)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|r| is_package_path(&r.path))
        .collect())
}

/// The packages of `sources` (of id `lid`, or all), keyed by lower id; the
/// first source per version wins.
async fn packages(
    state: &SharedState,
    sources: &[Source],
    lid: Option<&str>,
) -> Result<HashMap<String, Versions>, Response> {
    let mut out: HashMap<String, Versions> = HashMap::new();
    for source in sources {
        let rows = rows_of(&state.db, source.id, lid).await.map_err(db_error)?;
        for e in describe(state, source, rows).await {
            let v = out.entry(e.package.lower_id()).or_default();
            if v.version(&e.package.lower_version()).is_none() {
                v.entries.push(e);
            }
        }
    }
    for v in out.values_mut() {
        v.entries.sort_by(|a, b| {
            meta::compare_versions(&a.package.nuspec.version, &b.package.nuspec.version)
        });
    }
    Ok(out)
}

/// The rows of one source with their `.nuspec`, read from the package the
/// first time and kept.
async fn describe(state: &SharedState, source: &Source, rows: Vec<Row>) -> Vec<Entry> {
    if rows.is_empty() {
        return Vec::new();
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let kept: HashMap<Uuid, (String, Vec<u8>, String)> =
        arsenal_store::query_as::<_, (Uuid, String, Vec<u8>, String)>(
            "SELECT artifact_id, sha256, nuspec, sha512 FROM nexus_nuget_nuspecs \
             WHERE artifact_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(id, sha256, nuspec, sha512)| (id, (sha256, nuspec, sha512)))
        .collect();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let (nuspec, sha512) = match kept.get(&row.id) {
            Some((sha256, n, s)) if sha256.eq_ignore_ascii_case(&row.checksum_sha256) => {
                (Bytes::from(n.clone()), s.clone())
            }
            _ => match read_stored(state, source, &row).await {
                Some(found) => found,
                None => continue,
            },
        };
        let Some(parsed) = meta::parse_nuspec(&String::from_utf8_lossy(&nuspec)) else {
            continue;
        };
        out.push(Entry {
            package: Package {
                nuspec: parsed,
                published: row.created_at,
                size: row.size_bytes,
                sha512_b64: meta::sha512_b64(&sha512),
            },
            nuspec,
            row,
            source: source.clone(),
        });
    }
    out
}

/// The root `.nuspec` of a package's bytes.
fn nuspec_of(bytes: &[u8]) -> Option<Vec<u8>> {
    crate::util::bounded_archive::read_metadata_from_zip(std::io::Cursor::new(bytes), |n| {
        !n.contains('/') && n.to_ascii_lowercase().ends_with(".nuspec")
    })
    .ok()
    .flatten()
}

/// Reads a stored package for its `.nuspec` and keeps it.
async fn read_stored(state: &SharedState, source: &Source, row: &Row) -> Option<(Bytes, String)> {
    let storage = state.storage_for_repo(&source.location).ok()?;
    let bytes = match storage.get(&row.storage_key).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(artifact = %row.id, error = %e, "nexus nuget: package unreadable");
            return None;
        }
    };
    let (nuspec, sha512) = tokio::task::spawn_blocking(move || {
        let n = nuspec_of(&bytes)?;
        Some((n, hex::encode(sha2::Sha512::digest(&bytes))))
    })
    .await
    .ok()
    .flatten()?;
    keep(&state.db, row.id, &row.checksum_sha256, &nuspec, &sha512).await;
    Some((Bytes::from(nuspec), sha512))
}

async fn keep(
    db: &arsenal_store::StorePool,
    artifact_id: Uuid,
    sha256: &str,
    nuspec: &[u8],
    sha512: &str,
) {
    let r = arsenal_store::query(
        "INSERT INTO nexus_nuget_nuspecs (artifact_id, sha256, nuspec, sha512) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (artifact_id) DO UPDATE \
         SET sha256 = EXCLUDED.sha256, nuspec = EXCLUDED.nuspec, sha512 = EXCLUDED.sha512",
    )
    .bind(artifact_id)
    .bind(sha256)
    .bind(nuspec)
    .bind(sha512)
    .execute(db)
    .await;
    if let Err(e) = r {
        tracing::warn!(artifact = %artifact_id, error = %e, "nexus nuget: nuspec not kept");
    }
}

/// A stored row streamed as `content_type` (no body for HEAD).
async fn serve_row(
    state: &SharedState,
    source: &Source,
    row: &Row,
    content_type: &str,
    head: bool,
) -> Response {
    let body = if head {
        Body::empty()
    } else {
        let storage = match state.storage_for_repo(&source.location) {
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
    if let Ok(v) = HeaderValue::from_str(content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    if let Ok(v) = HeaderValue::from_str(
        &row.created_at
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string(),
    ) {
        h.insert(header::LAST_MODIFIED, v);
    }
    resp
}

/// The live row at `path` (any case) in `source`.
async fn row_at(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<Row>> {
    arsenal_store::query_as(
        "SELECT id, ltrim(path, '/') AS path, size_bytes, checksum_sha256, storage_key, created_at \
         FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND lower(ltrim(path, '/')) = lower($2) \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_optional(db)
    .await
}

fn symbol_package_path(lid: &str, version: &str, kind: SymbolKind) -> String {
    let lv = version.to_lowercase();
    format!("{lid}/{lv}/{lid}.{lv}.{}", kind.ext())
}

async fn symbol_file(
    state: &SharedState,
    source: &Source,
    lid: &str,
    version: &str,
    kind: SymbolKind,
    head: bool,
) -> Response {
    match row_at(
        &state.db,
        source.id,
        &symbol_package_path(lid, version, kind),
    )
    .await
    {
        Ok(Some(row)) => serve_row(state, source, &row, ZIP_TYPE, head).await,
        Ok(None) => not_found(head),
        Err(e) => db_error(e),
    }
}

/// A symbol package whose package itself is not there.
async fn symbol_file_any(
    state: &SharedState,
    sources: &[Source],
    lid: &str,
    lv: &str,
    kind: SymbolKind,
    head: bool,
) -> Response {
    let path = symbol_package_path(lid, lv, kind);
    for source in sources {
        match row_at(&state.db, source.id, &path).await {
            Ok(Some(row)) => return serve_row(state, source, &row, ZIP_TYPE, head).await,
            Ok(None) => {}
            Err(e) => return db_error(e),
        }
    }
    not_found(head)
}

/// A published PDB of `repo` (or of a group's hosted members).
async fn pdb(state: &SharedState, repo: &Resolved, path: &str, head: bool) -> Response {
    let mut sources = vec![Source {
        id: repo.repo.id,
        location: repo.repo.storage_location(),
    }];
    if repo.kind == NexusType::Group {
        sources.clear();
        for name in repo.members() {
            if let Ok(Some(m)) = handlers::find(state, name).await {
                if m.format == "nuget" && m.kind == NexusType::Hosted {
                    sources.push(Source {
                        id: m.repo.id,
                        location: m.repo.storage_location(),
                    });
                }
            }
        }
    }
    for source in &sources {
        match row_at(&state.db, source.id, path).await {
            Ok(Some(row)) => return serve_row(state, source, &row, PDB_TYPE, head).await,
            Ok(None) => {}
            Err(e) => return db_error(e),
        }
    }
    not_found(head)
}

// ------------------------------------------------------------------ push ----

/// The package file of a push: the first file part of a multipart body, or
/// the raw body.
async fn package_part(content_type: &str, body: Bytes) -> Option<(Option<String>, Bytes)> {
    if !content_type.to_ascii_lowercase().contains("multipart/") {
        return Some((None, body));
    }
    let boundary = multer::parse_boundary(content_type).ok()?;
    let stream = futures::stream::once(async move { Ok::<_, std::io::Error>(body) });
    let mut mp = multer::Multipart::new(stream, boundary);
    while let Ok(Some(field)) = mp.next_field().await {
        let file = field.file_name().map(str::to_string);
        if file.is_none() && field.name() != Some("package") {
            continue;
        }
        let bytes = field.bytes().await.ok()?;
        return Some((file, bytes));
    }
    None
}

fn odata_bad_request(text: &str) -> Response {
    let mut resp = with_body(
        StatusCode::BAD_REQUEST,
        XML_TYPE,
        Bytes::from(meta::odata_error(400, text)),
        false,
    );
    if let Ok(reason) = hyper::ext::ReasonPhrase::try_from(text.as_bytes().to_vec()) {
        resp.extensions_mut().insert(reason);
    }
    resp
}

fn created() -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::CREATED;
    resp.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(0));
    resp
}

async fn push(ctx: &Ctx<'_>, symbols_route: bool, request: Request) -> Response {
    let Some(user) = ctx.principal.user().cloned() else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let (parts, body) = request.into_parts();
    // A package is read whole to look inside before it is stored.
    #[allow(clippy::disallowed_methods)]
    let body = match axum::body::to_bytes(body, MAX_PACKAGE).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let Some((file_name, package)) = package_part(&content_type, body.clone()).await else {
        return NexusError::plain(StatusCode::BAD_REQUEST, "Unable to parse form content")
            .into_response();
    };
    let bytes = package.clone();
    let looked = tokio::task::spawn_blocking(move || {
        let nuspec = nuspec_of(&bytes);
        let parsed = nuspec
            .as_deref()
            .and_then(|n| meta::parse_nuspec(&String::from_utf8_lossy(n)));
        (nuspec, parsed)
    })
    .await
    .ok();
    let (raw_nuspec, nuspec) = looked.unwrap_or((None, None));
    let legacy = file_name
        .as_deref()
        .is_some_and(|f| f.to_ascii_lowercase().ends_with(".symbols.nupkg"));
    let snupkg_name = file_name
        .as_deref()
        .is_some_and(|f| f.to_ascii_lowercase().ends_with(".snupkg"));
    let symbols = symbols_route
        || legacy
        || snupkg_name
        || nuspec.as_ref().is_some_and(meta::Nuspec::is_symbols);
    if !symbols {
        return native_push(ctx, &parts, body, package, raw_nuspec).await;
    }
    let Some(nuspec) = nuspec else {
        return odata_bad_request("Package does not contain a valid .nuspec file.");
    };
    let bytes = package.clone();
    let pdbs = tokio::task::spawn_blocking(move || sym::pdbs_of(&bytes))
        .await
        .unwrap_or_default();
    if pdbs.is_empty() && !legacy {
        return odata_bad_request(NO_PDB);
    }
    let kind = if legacy {
        SymbolKind::Legacy
    } else {
        SymbolKind::Snupkg
    };
    let lid = nuspec.id.to_lowercase();
    let path = symbol_package_path(&lid, &nuspec.version, kind);
    if crate::services::upload_service::validate_artifact_path(&path).is_err() {
        return odata_bad_request("Invalid package id or version.");
    }
    let exists = match super::policy::current(&ctx.state.db, ctx.repo.repo.id, &path).await {
        Ok(c) => c.is_some(),
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "nuget",
        &ctx.repo.repo.key,
        &path,
        exists,
    ) {
        return refusal;
    }
    let lv = nuspec.version.to_lowercase();
    if let Err(resp) =
        store_file(ctx, user.user_id, &path, &lid, Some(&lv), package, ZIP_TYPE).await
    {
        return resp;
    }
    crate::api::handlers::proxy_helpers::record_artifact_metadata(
        &ctx.state.db,
        match row_at(&ctx.state.db, ctx.repo.repo.id, &path).await {
            Ok(Some(r)) => r.id,
            _ => return created(),
        },
        ctx.repo.repo.id,
        "nuget",
        &json!({"id": nuspec.id, "version": nuspec.version, "symbols": true}),
    )
    .await;
    for (name, body) in pdbs {
        let Some(guid) = sym::portable_pdb_guid(&body) else {
            continue;
        };
        let at = sym::symbol_path(&name, &guid);
        if let Err(resp) = store_file(
            ctx,
            user.user_id,
            &at,
            &name.to_lowercase(),
            None,
            Bytes::from(body),
            PDB_TYPE,
        )
        .await
        {
            return resp;
        }
    }
    created()
}

/// A plain package: the native push, then its `.nuspec` is kept.
async fn native_push(
    ctx: &Ctx<'_>,
    parts: &axum::http::request::Parts,
    body: Bytes,
    package: Bytes,
    raw_nuspec: Option<Vec<u8>>,
) -> Response {
    let uri = format!(
        "/nuget/{}/api/v2/package/",
        urlencoding::encode(&ctx.repo.repo.key)
    );
    let req = match super::npm::request_like(parts, Method::PUT, &uri, body) {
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
    if let Some(raw) = raw_nuspec {
        if let Some(n) = meta::parse_nuspec(&String::from_utf8_lossy(&raw)) {
            let lid = n.id.to_lowercase();
            let path = format!("{lid}/{v}/{lid}.{v}.nupkg", v = n.version);
            if let Ok(Some(row)) = row_at(&ctx.state.db, ctx.repo.repo.id, &path).await {
                let sha256 = hex::encode(sha2::Sha256::digest(&package));
                let sha512 = hex::encode(sha2::Sha512::digest(&package));
                if sha256.eq_ignore_ascii_case(&row.checksum_sha256) {
                    keep(&ctx.state.db, row.id, &sha256, &raw, &sha512).await;
                }
            }
        }
    }
    created()
}

/// Stores `bytes` at `path` as an artifact row of `ctx.repo` (replacing a
/// row at the same path, live or deleted).
async fn store_file(
    ctx: &Ctx<'_>,
    user_id: Uuid,
    path: &str,
    name: &str,
    version: Option<&str>,
    bytes: Bytes,
    content_type: &str,
) -> Result<Uuid, Response> {
    let file = StoredFile {
        path,
        name,
        version,
        content_type,
    };
    store_bytes(ctx.state, ctx.repo, "nuget", user_id, &file, bytes).await
}

/// Where and as what [`store_bytes`] stores a file.
pub(super) struct StoredFile<'a> {
    pub path: &'a str,
    pub name: &'a str,
    pub version: Option<&'a str>,
    pub content_type: &'a str,
}

/// Stores `bytes` as an artifact row of `resolved` under the storage keys of
/// `native_format` (replacing a row at the same path, live or deleted).
pub(super) async fn store_bytes(
    state: &SharedState,
    resolved: &Resolved,
    native_format: &str,
    user_id: Uuid,
    file: &StoredFile<'_>,
    bytes: Bytes,
) -> Result<Uuid, Response> {
    let StoredFile {
        path,
        name,
        version,
        content_type,
    } = *file;
    let repo = &resolved.repo;
    let key = crate::storage::StorageKeyScheme::from_env().write_key(
        &repo.storage_backend,
        native_format,
        repo.id,
        path,
    );
    let storage = state
        .storage_for_repo(&repo.storage_location())
        .map_err(|e| NexusError::from(e).into_response())?;
    let sha256 = hex::encode(sha2::Sha256::digest(&bytes));
    let size = bytes.len() as i64;
    storage
        .put(&key, bytes)
        .await
        .map_err(|e| NexusError::from(e).into_response())?;
    let id: Uuid = arsenal_store::query_scalar(
        "INSERT INTO artifacts (repository_id, path, name, version, size_bytes, \
             checksum_sha256, content_type, storage_key, uploaded_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT (repository_id, path) DO UPDATE SET \
             name = EXCLUDED.name, version = EXCLUDED.version, size_bytes = EXCLUDED.size_bytes, \
             checksum_sha256 = EXCLUDED.checksum_sha256, content_type = EXCLUDED.content_type, \
             storage_key = EXCLUDED.storage_key, uploaded_by = EXCLUDED.uploaded_by, \
             is_deleted = false, deleted_at = NULL, created_at = NOW(), updated_at = NOW() \
         RETURNING id",
    )
    .bind(repo.id)
    .bind(path)
    .bind(name)
    .bind(version)
    .bind(size)
    .bind(&sha256)
    .bind(content_type)
    .bind(&key)
    .bind(user_id)
    .fetch_one(&state.db)
    .await
    .map_err(db_error)?;
    crate::services::quarantine_service::apply_upload_hold_hosted(&state.db, repo.id, id).await;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_are_parsed() {
        assert_eq!(parse_read("/"), Some(Read::ServiceDocument));
        assert_eq!(parse_read("/$metadata"), Some(Read::Metadata));
        assert_eq!(parse_read("/symbols/index.json"), Some(Read::SymbolsIndex));
        assert_eq!(
            parse_read("/v3/content/Ep.Flat/index.json"),
            Some(Read::Versions("ep.flat".into()))
        );
        assert_eq!(
            parse_read("/v3/content/0/ep.flat/1.0.0/ep.flat.1.0.0.nupkg"),
            Some(Read::ContentFile(
                "ep.flat".into(),
                "1.0.0".into(),
                "ep.flat.1.0.0.nupkg".into()
            ))
        );
        assert_eq!(
            parse_read("/v3/registration/3/ep.grp/index.json"),
            Some(Read::Registration(
                Some("3".into()),
                "ep.grp/index.json".into()
            ))
        );
        assert_eq!(
            parse_read("/v3/registration/ep.reg/page/1.0.0/2.0.0.json"),
            Some(Read::Registration(
                None,
                "ep.reg/page/1.0.0/2.0.0.json".into()
            ))
        );
        assert_eq!(
            parse_read("/v3/catalog/ep.reg.1.0.0.json"),
            Some(Read::Catalog("ep.reg.1.0.0".into()))
        );
        assert_eq!(parse_read("/v3/query/beta"), Some(Read::Search));
        assert_eq!(
            parse_read("/FindPackagesById()/$count"),
            Some(Read::FindById { count: true })
        );
        assert_eq!(
            parse_read("/Search()"),
            Some(Read::SearchV2 { count: false })
        );
        assert_eq!(parse_read("/Packages()/$count"), Some(Read::Deprecated));
        assert_eq!(
            parse_read("/Packages(Id='Ep.O',Version='1.5.0')"),
            Some(Read::Entry("Ep.O".into(), "1.5.0".into()))
        );
        assert_eq!(
            parse_read("/Packages(Id='Ep.O',Version='1.5.0')/$value"),
            Some(Read::Package("ep.o".into(), "1.5.0".into()))
        );
        assert_eq!(
            parse_read("/package-versions/Ep.Odata"),
            Some(Read::PackageVersions("ep.odata".into()))
        );
        assert_eq!(
            parse_read("/Ep.Sym/1.0.0"),
            Some(Read::Package("ep.sym".into(), "1.0.0".into()))
        );
        assert_eq!(
            parse_read("/Ep.Sym/1.0.0/s.snupkg"),
            Some(Read::SymbolFile(
                "ep.sym".into(),
                "1.0.0".into(),
                SymbolKind::Snupkg
            ))
        );
        assert_eq!(
            parse_read("/Ep.L/1.0.0/Ep.L.1.0.0.symbols.nupkg"),
            Some(Read::SymbolFile(
                "ep.l".into(),
                "1.0.0".into(),
                SymbolKind::Legacy
            ))
        );
        assert_eq!(parse_read("/Ep.L/1.0.0/Ep.L.1.0.0.nupkg"), None);
        assert_eq!(parse_read("/api/v2/package"), None);
        assert!(matches!(
            parse_read("/symbols/a.pdb/00112233445566778899aabbccddeeff1/a.pdb"),
            Some(Read::Pdb(_))
        ));
        assert_eq!(parse_read("/symbols/other"), None);
    }

    #[test]
    fn package_paths_are_recognised() {
        assert!(is_package_path("ep.a/1.0.0/ep.a.1.0.0.nupkg"));
        assert!(is_package_path("/ep.a/1.0.0-RC/ep.a.1.0.0-rc.nupkg"));
        assert!(!is_package_path("ep.a/1.0.0/ep.a.1.0.0.symbols.nupkg"));
        assert!(!is_package_path("ep.a/1.0.0/ep.a.1.0.0.snupkg"));
        assert!(!is_package_path(
            "v3/flatcontainer/ep.a/1.0.0/ep.a.1.0.0.nupkg"
        ));
        assert_eq!(
            symbol_package_path("ep.a", "1.0.0-RC", SymbolKind::Legacy),
            "ep.a/1.0.0-rc/ep.a.1.0.0-rc.symbols.nupkg"
        );
    }

    #[test]
    fn registration_bases_follow_the_request() {
        let rb = "http://h/repository/g";
        assert_eq!(
            registration_urls(rb, Some("4"), true).registration,
            "http://h/repository/g/v3/registration/4/"
        );
        assert_eq!(
            registration_urls(rb, None, true).registration,
            "http://h/repository/g/v3/registration/0/"
        );
        assert_eq!(
            registration_urls(rb, None, false).registration,
            "http://h/repository/g/v3/registration/"
        );
    }

    #[test]
    fn an_unknown_registration_path_names_itself() {
        let found = HashMap::new();
        let urls = registration_urls("http://h/repository/r", None, false);
        let resp = registration(&found, "ep.reg/page/1.0.0/2.0.0.json", &urls, false);
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let resp = registration(&found, "ep.reg/index.json", &urls, false);
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_package_part_comes_from_the_form_or_the_body() {
        let raw = Bytes::from_static(b"PK..");
        assert_eq!(
            package_part("application/octet-stream", raw.clone()).await,
            Some((None, raw.clone()))
        );
        let form = "--b\r\nContent-Disposition: form-data; name=\"package\"; filename=\"x.symbols.nupkg\"\r\nContent-Type: application/octet-stream\r\n\r\nPK..\r\n--b--\r\n";
        assert_eq!(
            package_part("multipart/form-data; boundary=b", Bytes::from(form)).await,
            Some((Some("x.symbols.nupkg".into()), raw))
        );
    }
}
