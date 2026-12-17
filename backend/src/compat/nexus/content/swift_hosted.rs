//! Swift package registries under `/repository/<r>/` as Nexus serves them
//! (N7.3, REQ-NEXUS-FMT-B-017..019, 058..060).
//!
//! Every swift path is answered here; the native `/swift` mount is not used.
//!
//! - `PUT <s>/<n>/<v>` (hosted) with the multipart part `source-archive`
//!   stores the zip at `<s>/<n>/<v>.zip` and its root `Package.swift` at
//!   `<s>/<n>/<v>/Package.swift` (write policy applies), `201` with
//!   `Content-Version: 1` and the archive echoed. Scope and name are matched
//!   case-insensitively and kept lower-case.
//! - `GET <s>/<n>` → `{releases:{<v>:{url:"/<s>/<n>/<v>"}}}`,
//!   `GET <s>/<n>/<v>` → the release metadata (`checksum` = sha256 of the
//!   zip), `GET .../<v>/Package.swift` (`text/x-swift`) and `.../<v>.zip`
//!   (an attachment). Misses are `404` problem JSON.
//! - `DELETE` of the manifest, the archive or the release (both) → `204`,
//!   nothing there → `404`.
//! - A proxy passes the upstream release list through, fetched afresh on
//!   every request (no cache, no negative cache): any upstream failure or
//!   miss is a `502`. Release metadata, manifests and archives are not served
//!   through a proxy (`404`), as on the oracle.
//! - A group merges its members' release lists in member order and serves
//!   metadata, manifests and archives from the first member that has them.
//! - HEAD is `405` on every route; proxies and groups have no publish route
//!   (`404`, refused by the dispatcher).

use std::collections::BTreeMap;

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::nuget_hosted::{store_bytes, StoredFile};

const JSON: &str = "application/json";
const PROBLEM: &str = "application/problem+json";
const ZIP: &str = "application/zip";
const SWIFT: &str = "text/x-swift";
/// What a proxy asks its upstream for.
const ACCEPT: &str = "application/vnd.swift.registry.v1+json";
/// The largest source archive a publish reads.
const MAX_ARCHIVE: usize = 100 << 20;
/// How deep groups of groups are followed.
const MAX_DEPTH: usize = 8;

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
}

/// A package: lower-case scope and name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub scope: String,
    pub name: String,
}

impl Package {
    /// The artifact name of the package: `<scope>.<name>`.
    pub fn id(&self) -> String {
        format!("{}.{}", self.scope, self.name)
    }

    /// The stored path of a release's archive.
    pub fn archive_path(&self, version: &str) -> String {
        format!("{}/{}/{version}.zip", self.scope, self.name)
    }

    /// The stored path of a release's manifest.
    pub fn manifest_path(&self, version: &str) -> String {
        format!("{}/{}/{version}/Package.swift", self.scope, self.name)
    }

    /// The release URL, relative to the server root.
    pub fn release_url(&self, version: &str) -> String {
        format!("/{}/{}/{version}", self.scope, self.name)
    }
}

/// A swift path below the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwiftPath {
    /// `<s>/<n>`: the release list.
    List(Package),
    /// `<s>/<n>/<v>`: the release metadata (publish, release delete).
    Release(Package, String),
    /// `<s>/<n>/<v>/Package.swift`.
    Manifest(Package, String),
    /// `<s>/<n>/<v>.zip`.
    Archive(Package, String),
}

fn scope_ok(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn version_ok(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// Parses `path` (decoded, leading `/`).
pub fn parse(path: &str) -> Option<SwiftPath> {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let pkg = |s: &str, n: &str| {
        (scope_ok(s) && name_ok(n)).then(|| Package {
            scope: s.to_ascii_lowercase(),
            name: n.to_ascii_lowercase(),
        })
    };
    match segs.as_slice() {
        [s, n] => Some(SwiftPath::List(pkg(s, n)?)),
        [s, n, v] => {
            let p = pkg(s, n)?;
            match v.strip_suffix(".zip") {
                Some(v) if version_ok(v) => Some(SwiftPath::Archive(p, v.to_string())),
                Some(_) => None,
                None => version_ok(v).then(|| SwiftPath::Release(p, v.to_string())),
            }
        }
        [s, n, v, "Package.swift"] if version_ok(v) => {
            Some(SwiftPath::Manifest(pkg(s, n)?, v.to_string()))
        }
        _ => None,
    }
}

/// The release list document of `versions`.
pub fn releases_doc(pkg: &Package, versions: &[String]) -> Value {
    let releases: Map<String, Value> = versions
        .iter()
        .map(|v| (v.clone(), json!({"url": pkg.release_url(v)})))
        .collect();
    json!({ "releases": releases })
}

/// The release metadata document.
pub fn release_doc(pkg: &Package, version: &str, sha256: &str) -> Value {
    json!({
        "id": pkg.id(),
        "version": version,
        "resources": [{"type": ZIP, "checksum": sha256, "name": "source-archive"}],
    })
}

/// The `404` problem document of a package (`version` `None`) or a release.
pub fn not_found_doc(pkg: &Package, version: Option<&str>) -> Value {
    let (scope, name) = (&pkg.scope, &pkg.name);
    match version {
        Some(v) => json!({
            "details": {"scope": scope, "name": name, "version": v},
            "error": "NOT_FOUND",
            "message": format!("Package '{scope}/{name}' version '{v}' not found"),
        }),
        None => json!({
            "details": {"scope": scope, "name": name},
            "error": "NOT_FOUND",
            "message": format!("Package '{scope}/{name}' not found"),
        }),
    }
}

/// Merges member release lists in member order (a version once).
pub fn merge_versions(members: Vec<Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for list in members {
        for v in list {
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// The versions of an upstream release list document.
pub fn versions_of(doc: &Value) -> Vec<String> {
    doc.get("releases")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

// ---------------------------------------------------------------- answers ----

fn with_version(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert("Content-Version", HeaderValue::from_static("1"));
    resp
}

fn bytes_answer(status: StatusCode, body: Bytes, ct: &'static str) -> Response {
    let len = body.len();
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    with_version(resp)
}

fn json_answer(status: StatusCode, doc: &Value, ct: &'static str) -> Response {
    bytes_answer(status, Bytes::from(doc.to_string()), ct)
}

fn missing(pkg: &Package, version: Option<&str>) -> Response {
    json_answer(StatusCode::NOT_FOUND, &not_found_doc(pkg, version), PROBLEM)
}

fn problem(status: StatusCode, error: &str, message: &str) -> Response {
    json_answer(
        status,
        &json!({"error": error, "message": message}),
        PROBLEM,
    )
}

fn empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    with_version(resp)
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// Answers every swift request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Response {
    if *method == Method::HEAD {
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
        return resp;
    }
    let Some(route) = parse(path) else {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    };
    let hosted = ctx.repo.kind == NexusType::Hosted;
    match (method.clone(), route) {
        (Method::GET, SwiftPath::List(pkg)) => {
            if ctx.repo.kind == NexusType::Proxy {
                return proxy_list(ctx.state, ctx.repo, &pkg).await;
            }
            match versions(ctx.state, ctx.repo, &pkg, 0).await {
                Ok(list) if !list.is_empty() => {
                    json_answer(StatusCode::OK, &releases_doc(&pkg, &list), JSON)
                }
                Ok(_) => missing(&pkg, None),
                Err(resp) => resp,
            }
        }
        (Method::GET, SwiftPath::Release(pkg, v)) => {
            let path = pkg.archive_path(&v);
            match find_row(ctx.state, ctx.repo, &path, 0).await {
                Ok(Some((_, row))) => json_answer(
                    StatusCode::OK,
                    &release_doc(&pkg, &v, &row.checksum_sha256),
                    JSON,
                ),
                Ok(None) => missing(&pkg, Some(&v)),
                Err(resp) => resp,
            }
        }
        (Method::GET, SwiftPath::Manifest(pkg, v)) => {
            serve(ctx.state, ctx.repo, &pkg, &v, &pkg.manifest_path(&v), None).await
        }
        (Method::GET, SwiftPath::Archive(pkg, v)) => {
            let disposition = format!("attachment; filename=\"{v}.zip\"");
            serve(
                ctx.state,
                ctx.repo,
                &pkg,
                &v,
                &pkg.archive_path(&v),
                Some(&disposition),
            )
            .await
        }
        (Method::PUT, SwiftPath::Release(pkg, v)) if hosted => {
            publish(ctx, &pkg, &v, request).await
        }
        (Method::DELETE, SwiftPath::Release(pkg, v)) if hosted => {
            delete(ctx, &[pkg.archive_path(&v), pkg.manifest_path(&v)]).await
        }
        (Method::DELETE, SwiftPath::Manifest(pkg, v)) if hosted => {
            delete(ctx, &[pkg.manifest_path(&v)]).await
        }
        (Method::DELETE, SwiftPath::Archive(pkg, v)) if hosted => {
            delete(ctx, &[pkg.archive_path(&v)]).await
        }
        _ => NexusError::html(StatusCode::NOT_FOUND).into_response(),
    }
}

// ---------------------------------------------------------------- publish ----

/// The `source-archive` part of a multipart form.
async fn source_archive(content_type: &str, body: Bytes) -> Option<Bytes> {
    let boundary = multer::parse_boundary(content_type).ok()?;
    let stream = futures::stream::once(async move { Ok::<_, std::io::Error>(body) });
    let mut mp = multer::Multipart::new(stream, boundary);
    loop {
        let field = mp.next_field().await.ok()??;
        if field.name() == Some("source-archive") {
            return field.bytes().await.ok();
        }
    }
}

fn user_of(principal: &NexusPrincipal) -> Option<NexusUser> {
    principal.user().cloned().map(NexusUser)
}

async fn publish(ctx: &Ctx<'_>, pkg: &Package, version: &str, request: Request) -> Response {
    let Some(user) = user_of(ctx.principal) else {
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
    let Some(archive) = source_archive(&content_type, body).await else {
        return problem(
            StatusCode::BAD_REQUEST,
            "BAD_REQUEST",
            "Missing source-archive in request",
        );
    };
    let path = pkg.archive_path(version);
    let existed = match row(&ctx.state.db, ctx.repo.repo.id, &path).await {
        Ok(r) => r.is_some(),
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "swift",
        &ctx.repo.repo.key,
        &path,
        existed,
    ) {
        return refusal;
    }
    let manifest =
        crate::api::handlers::swift::extract_manifest_from_zip(&archive).map(Bytes::from);
    let id = pkg.id();
    let stored = StoredFile {
        path: &path,
        name: &id,
        version: Some(version),
        content_type: ZIP,
    };
    let user_id = user.0.user_id;
    if let Err(resp) = store_bytes(
        ctx.state,
        ctx.repo,
        "swift",
        user_id,
        &stored,
        archive.clone(),
    )
    .await
    {
        return resp;
    }
    let manifest_path = pkg.manifest_path(version);
    match manifest {
        Some(m) => {
            let stored = StoredFile {
                path: &manifest_path,
                name: &id,
                version: Some(version),
                content_type: SWIFT,
            };
            if let Err(resp) = store_bytes(ctx.state, ctx.repo, "swift", user_id, &stored, m).await
            {
                return resp;
            }
        }
        None => {
            // A re-publish without a manifest drops the earlier one.
            if let Ok(Some(old)) = row(&ctx.state.db, ctx.repo.repo.id, &manifest_path).await {
                let _ = super::assets::delete_rows(ctx.state, ctx.repo, &user, &[old.id]).await;
            }
        }
    }
    bytes_answer(StatusCode::CREATED, archive, ZIP)
}

async fn delete(ctx: &Ctx<'_>, paths: &[String]) -> Response {
    let Some(user) = user_of(ctx.principal) else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let mut ids: Vec<Uuid> = Vec::new();
    for p in paths {
        match row(&ctx.state.db, ctx.repo.repo.id, p).await {
            Ok(Some(r)) => ids.push(r.id),
            Ok(None) => {}
            Err(e) => return db_error(e),
        }
    }
    if ids.is_empty() {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    }
    if let Err(resp) = super::assets::delete_rows(ctx.state, ctx.repo, &user, &ids).await {
        return resp;
    }
    empty(StatusCode::NO_CONTENT)
}

// ----------------------------------------------------------------- hosted ----

#[derive(arsenal_store::FromRow)]
struct Row {
    id: Uuid,
    checksum_sha256: String,
    size_bytes: i64,
    storage_key: String,
}

async fn row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<Row>> {
    arsenal_store::query_as(
        "SELECT id, checksum_sha256, size_bytes, storage_key FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_optional(db)
    .await
}

/// The released versions of `pkg` on the hosted repository, oldest first.
async fn hosted_versions(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    pkg: &Package,
) -> arsenal_store::Result<Vec<String>> {
    let rows: Vec<(Option<String>,)> = arsenal_store::query_as(
        "SELECT version FROM artifacts \
         WHERE repository_id = $1 AND name = $2 AND is_deleted = false AND path LIKE '%.zip' \
         ORDER BY created_at ASC",
    )
    .bind(repository_id)
    .bind(pkg.id())
    .fetch_all(db)
    .await?;
    let mut seen = BTreeMap::new();
    Ok(rows
        .into_iter()
        .filter_map(|(v,)| v)
        .filter(|v| seen.insert(v.clone(), ()).is_none())
        .collect())
}

/// The versions of `pkg` on a hosted or group repository.
fn versions<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    pkg: &'a Package,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Vec<String>, Response>> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_versions(&state.db, repo.repo.id, pkg)
                .await
                .map_err(db_error),
            NexusType::Proxy => Ok(proxy_doc(state, repo, pkg)
                .await
                .ok()
                .map(|(_, doc)| versions_of(&doc))
                .unwrap_or_default()),
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(Vec::new());
                }
                let mut per_member = Vec::new();
                for m in repo.members() {
                    let member = match handlers::find(state, m).await {
                        Ok(Some(r)) if r.format == "swift" && r.online() => r,
                        _ => continue,
                    };
                    if let Ok(list) = versions(state, &member, pkg, depth + 1).await {
                        per_member.push(list);
                    }
                }
                Ok(merge_versions(per_member))
            }
        }
    })
}

/// The storage of the hosted repository holding `path` and its row: the repository itself,
/// or the first member of a group that has it. Proxies hold nothing.
fn find_row<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    path: &'a str,
    depth: usize,
) -> futures::future::BoxFuture<'a, Result<Option<(crate::storage::StorageLocation, Row)>, Response>>
{
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => Ok(row(&state.db, repo.repo.id, path)
                .await
                .map_err(db_error)?
                .map(|r| (repo.repo.storage_location(), r))),
            NexusType::Proxy => Ok(None),
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for m in repo.members() {
                    let member = match handlers::find(state, m).await {
                        Ok(Some(r)) if r.format == "swift" && r.online() => r,
                        _ => continue,
                    };
                    if let Ok(Some(found)) = find_row(state, &member, path, depth + 1).await {
                        return Ok(Some(found));
                    }
                }
                Ok(None)
            }
        }
    })
}

async fn serve(
    state: &SharedState,
    repo: &Resolved,
    pkg: &Package,
    version: &str,
    path: &str,
    disposition: Option<&str>,
) -> Response {
    let (location, row) = match find_row(state, repo, path, 0).await {
        Ok(Some(found)) => found,
        Ok(None) => return missing(pkg, Some(version)),
        Err(resp) => return resp,
    };
    let storage = match state.storage_for_repo(&location) {
        Ok(s) => s,
        Err(e) => return NexusError::from(e).into_response(),
    };
    let stream = match storage.get_stream(&row.storage_key).await {
        Ok(s) => s,
        Err(e) => return NexusError::from(e).into_response(),
    };
    let mut resp = Response::new(Body::from_stream(stream));
    let h = resp.headers_mut();
    let ct = if disposition.is_some() { ZIP } else { SWIFT };
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    if let Some(d) = disposition.and_then(|d| HeaderValue::from_str(d).ok()) {
        h.insert(header::CONTENT_DISPOSITION, d);
    }
    with_version(resp)
}

// ------------------------------------------------------------------ proxy ----

/// The upstream release list of `pkg`, fetched afresh (raw bytes and the
/// parsed document); `Err` on any failure, miss or unparsable answer.
async fn proxy_doc(
    state: &SharedState,
    repo: &Resolved,
    pkg: &Package,
) -> Result<(Bytes, Value), ()> {
    let proxy = state.proxy_service.as_deref().ok_or(())?;
    let path = format!("{}/{}", pkg.scope, pkg.name);
    let bytes = proxy
        .fetch_upstream_direct_with_accept(&repo.repo, &path, Some(ACCEPT))
        .await
        .map_err(|_| ())?;
    let doc: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    doc.get("releases").filter(|r| r.is_object()).ok_or(())?;
    Ok((bytes, doc))
}

async fn proxy_list(state: &SharedState, repo: &Resolved, pkg: &Package) -> Response {
    match proxy_doc(state, repo, pkg).await {
        Ok((bytes, _)) => bytes_answer(StatusCode::OK, bytes, JSON),
        Err(()) => NexusError::html(super::proxy::upstream_failure_status("swift")).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(s: &str, n: &str) -> Package {
        Package {
            scope: s.into(),
            name: n.into(),
        }
    }

    #[test]
    fn paths_are_parsed_lower_case() {
        assert_eq!(
            parse("/EpScope/FbLib"),
            Some(SwiftPath::List(pkg("epscope", "fblib")))
        );
        assert_eq!(
            parse("/EpScope/FbLib/1.0.0"),
            Some(SwiftPath::Release(pkg("epscope", "fblib"), "1.0.0".into()))
        );
        assert_eq!(
            parse("/a/b/1.0.0.zip"),
            Some(SwiftPath::Archive(pkg("a", "b"), "1.0.0".into()))
        );
        assert_eq!(
            parse("/a/b/1.0.0/Package.swift"),
            Some(SwiftPath::Manifest(pkg("a", "b"), "1.0.0".into()))
        );
        assert_eq!(parse("/a"), None);
        assert_eq!(parse("/a/b/../x"), None);
        assert_eq!(parse("/a/b/.zip"), None);
        assert_eq!(parse("/a/b/1.0/other.txt"), None);
        assert_eq!(parse("/a.b/c"), None);
    }

    #[test]
    fn stored_paths_and_urls() {
        let p = pkg("s", "n");
        assert_eq!(p.id(), "s.n");
        assert_eq!(p.archive_path("1.0.0"), "s/n/1.0.0.zip");
        assert_eq!(p.manifest_path("1.0.0"), "s/n/1.0.0/Package.swift");
        assert_eq!(p.release_url("1.0.0"), "/s/n/1.0.0");
    }

    #[test]
    fn documents_are_the_nexus_ones() {
        let p = pkg("epscope", "fblib");
        assert_eq!(
            releases_doc(&p, &["1.0.0".into(), "1.1.0".into()]),
            json!({"releases": {"1.0.0": {"url": "/epscope/fblib/1.0.0"},
                                "1.1.0": {"url": "/epscope/fblib/1.1.0"}}})
        );
        assert_eq!(
            release_doc(&p, "1.0.0", "abc"),
            json!({"id": "epscope.fblib", "version": "1.0.0",
                   "resources": [{"type": "application/zip", "checksum": "abc", "name": "source-archive"}]})
        );
        assert_eq!(
            not_found_doc(&p, Some("9.9.9")),
            json!({"details": {"scope": "epscope", "name": "fblib", "version": "9.9.9"},
                   "error": "NOT_FOUND",
                   "message": "Package 'epscope/fblib' version '9.9.9' not found"})
        );
        assert_eq!(
            not_found_doc(&p, None)["message"],
            "Package 'epscope/fblib' not found"
        );
    }

    #[test]
    fn members_merge_in_order() {
        let merged = merge_versions(vec![
            vec!["2".into(), "1".into()],
            vec!["1".into(), "3".into()],
        ]);
        assert_eq!(merged, ["2", "1", "3"]);
        assert_eq!(
            versions_of(&json!({"releases": {"1.0.0": {}, "2.0.0": {}}})).len(),
            2
        );
        assert!(versions_of(&json!({})).is_empty());
    }

    #[tokio::test]
    async fn the_source_archive_part_is_read() {
        let body = "--XX\r\nContent-Disposition: form-data; name=\"other\"\r\n\r\nno\r\n\
                    --XX\r\nContent-Disposition: form-data; name=\"source-archive\"; filename=\"a.zip\"\r\n\
                    Content-Type: application/zip\r\n\r\nZIPDATA\r\n--XX--\r\n";
        let got = source_archive("multipart/form-data; boundary=XX", Bytes::from(body)).await;
        assert_eq!(got.as_deref(), Some(&b"ZIPDATA"[..]));
        assert!(source_archive("text/plain", Bytes::from(body))
            .await
            .is_none());
    }
}
