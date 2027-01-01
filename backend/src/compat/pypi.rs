//! PyPI repositories in the Artifactory URL space.
//!
//! Artifactory sets `pypi.*` properties on every distribution it indexes
//! (REQ-PYPI-006, REQ-PYPI-010) and lets an admin re-upload an existing file
//! (REQ-PYPI-009). The fork records the same facts in its `pypi` artifact
//! metadata; these helpers derive the properties from it (or, for a file
//! deployed with a plain `PUT` that has no metadata, from its
//! `<name>/<version>/<file>` path) and mark uploads that arrived through the
//! Artifactory API.

use std::collections::BTreeMap;

use arsenal_store::StorePool;
use axum::body::{to_bytes, Body};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use uuid::Uuid;

use super::error::ArtifactoryError;

use crate::api::middleware::auth::AuthExtension;
use crate::formats::pypi::PypiHandler;
use crate::services::artifact_service::{EntityTagCondition, WritePrecondition};

/// Whether a `repository_format` key serves the PyPI wire format.
pub fn is_pypi(format: &str) -> bool {
    format == "pypi"
}

/// Request extension set by the compat dispatcher on a PyPI upload that
/// arrived under `/artifactory/api/pypi/<key>`. The native upload handler
/// then follows Artifactory's overwrite rule ([`may_overwrite`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArtifactoryUpload;

/// Whether an upload may replace an existing file: Artifactory lets a caller
/// with delete/overwrite rights (an admin here) re-upload a distribution,
/// while the native PyPI API refuses every duplicate with `409`.
///
/// `user` is the principal the native auth middleware resolved for the
/// upload, and its repository restriction binds ahead of admin
/// (`can_access_repo`), as on the native write (finding 7 of the
/// 2026-11-23 review). An overwrite replaces a file, so the credential must
/// also carry the `delete:artifacts` scope (item 16 of the 2026-11-24b
/// review), as on the compat content path.
pub fn may_overwrite(via_artifactory: bool, user: &AuthExtension, repo_id: Uuid) -> bool {
    via_artifactory
        && user.is_admin
        && super::auth::token_allows(user, "delete:artifacts", Some(repo_id))
}

/// The write precondition of an allowed re-upload ([`may_overwrite`]) over a
/// live file: `If-Match: *`, which lifts the artifact service's
/// live-overwrite refusal while its release-immutability backstop (no swap
/// to different bytes) still applies.
pub fn overwrite_precondition() -> WritePrecondition {
    WritePrecondition {
        if_match: Some(EntityTagCondition::Any),
        if_none_match: None,
    }
}

/// Add the derived `pypi.*` properties of a distribution to `props`, unless
/// the item already carries an explicit value for the key. `metadata` is the
/// fork's stored `pypi` metadata of the artifact, when there is one.
pub fn add_derived_properties(
    path: &str,
    metadata: Option<&Value>,
    props: &mut BTreeMap<String, Vec<String>>,
) {
    for (key, value) in derived_properties(path, metadata) {
        props.entry(key.to_string()).or_insert_with(|| vec![value]);
    }
}

/// The `pypi.*` properties of a distribution, from its stored metadata or,
/// failing that, its `<name>/<version>/<file>` path.
fn derived_properties(path: &str, metadata: Option<&Value>) -> Vec<(&'static str, String)> {
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let from_path = match segments.as_slice() {
        [.., name, version, file] if is_distribution(file) => {
            Some((name.to_string(), version.to_string()))
        }
        _ => None,
    };
    let meta = metadata.filter(|m| m.is_object());
    let name = text(meta.and_then(|m| m.get("name")))
        .or_else(|| text(meta.and_then(|m| m.pointer("/pkg_info/name"))))
        .or_else(|| from_path.as_ref().map(|(n, _)| n.clone()));
    let version = text(meta.and_then(|m| m.get("version")))
        .or_else(|| from_path.as_ref().map(|(_, v)| v.clone()));
    let (Some(name), Some(version)) = (name, version) else {
        return Vec::new();
    };
    let normalized = text(meta.and_then(|m| m.get("normalized_name")))
        .unwrap_or_else(|| PypiHandler::normalize_name(&name));
    let mut out = vec![
        ("pypi.name", name),
        ("pypi.version", version),
        ("pypi.normalized.name", normalized),
    ];
    if let Some(s) = text(meta.and_then(|m| m.pointer("/pkg_info/summary"))) {
        out.push(("pypi.summary", s));
    }
    if let Some(rp) = text(meta.and_then(|m| m.pointer("/pkg_info/requires_python"))) {
        out.push(("pypi.requires.python", rp));
    }
    out
}

/// Whether a file name is a Python distribution (wheel, sdist or egg).
fn is_distribution(file: &str) -> bool {
    let lower = file.to_ascii_lowercase();
    [".whl", ".tar.gz", ".zip", ".egg", ".tar.bz2", ".tgz"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Largest simple-index page the dispatcher rewrites in memory.
const INDEX_PAGE_CAP: usize = 64 * 1024 * 1024;

/// What a read under `/artifactory/api/pypi/<key>/<rest>` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiRead<'a> {
    /// A simple-index page (root or project). `dir` holds the segments of
    /// the page's directory below the API base, which relative hrefs on the
    /// page resolve against (`simple/p/` → `["simple", "p"]`, `simple/p` →
    /// `["simple"]`).
    Index { dir: Vec<&'a str> },
    /// A distribution file, by file name: `<name>/<ver>/<file>` (the
    /// Artifactory layout) or `simple/<name>/<file>` (the native one).
    File(&'a str),
    /// The JSON API: `pypi/<project>/json` or `pypi/<project>/<ver>/json`.
    Json,
}

/// Classify the path below the API base of a PyPI read. `None` for anything
/// else (the upload root).
pub fn classify_read(rest: &str) -> Option<ApiRead<'_>> {
    let segments: Vec<&str> = rest.split('/').collect();
    match segments.as_slice() {
        ["pypi", project, "json"] | ["pypi", project, _, "json"] if !project.is_empty() => {
            Some(ApiRead::Json)
        }
        ["simple"] | ["simple", _] | ["simple", _, ""] => Some(ApiRead::Index {
            dir: segments[..segments.len() - 1].to_vec(),
        }),
        ["simple", project, file] if !project.is_empty() => Some(ApiRead::File(file)),
        [name, version, file]
            if !matches!(*name, "simple" | "pypi") && ![*name, *version, *file].contains(&"") =>
        {
            Some(ApiRead::File(file))
        }
        _ => None,
    }
}

/// The version part of a distribution file name: the second `-` field of a
/// wheel or egg, the last of an sdist.
fn version_of(file: &str) -> Option<&str> {
    let version = if let Some(stem) = file
        .strip_suffix(".whl")
        .or_else(|| file.strip_suffix(".egg"))
    {
        stem.split('-').nth(1)
    } else {
        [".tar.gz", ".tar.bz2", ".tgz", ".zip"]
            .iter()
            .find_map(|ext| file.strip_suffix(ext))
            .and_then(|stem| stem.rsplit_once('-'))
            .map(|(_, v)| v)
    };
    version.filter(|v| !v.is_empty())
}

/// The PEP 503 project name a distribution file name belongs to: the first
/// `-` field of a wheel or egg, the stem before the version of an sdist.
fn project_of(file: &str) -> Option<String> {
    let name = if let Some(stem) = file
        .strip_suffix(".whl")
        .or_else(|| file.strip_suffix(".egg"))
    {
        stem.split('-').next()
    } else {
        [".tar.gz", ".tar.bz2", ".tgz", ".zip"]
            .iter()
            .find_map(|ext| file.strip_suffix(ext))
            .and_then(|stem| stem.rsplit_once('-'))
            .map(|(n, _)| n)
    };
    name.filter(|n| !n.is_empty())
        .map(crate::api::handlers::pypi::normalize_pep503)
}

/// Where the fork's PyPI proxy caches a remote's distribution `file`:
/// below the project page it was linked from, `simple/<project>/<file>`.
fn cache_path_of(file: &str) -> Option<String> {
    project_of(file).map(|p| format!("simple/{p}/{file}"))
}

/// The remotes a read of `key` may be served from: `key` itself when it is a
/// remote, else a virtual's remote members in resolution order.
async fn remote_keys(db: &StorePool, key: &str) -> Vec<String> {
    arsenal_store::query_scalar::<_, String>(
        r#"SELECT r.key FROM repositories r
           LEFT JOIN virtual_repo_members m ON m.member_repo_id = r.id
           LEFT JOIN repositories v ON v.id = m.virtual_repo_id
           WHERE r.repo_type::text = 'remote' AND (r.key = $1 OR v.key = $1)
           ORDER BY (r.key = $1) DESC, m.priority NULLS FIRST"#,
    )
    .bind(key)
    .fetch_all(db)
    .await
    .unwrap_or_default()
}

/// REQ-PYPI-031: a download a remote served from its cache carries the
/// cached body's `X-Checksum-Sha256` (from the cache sidecar). Anything that
/// already has the header, or is not a file read, passes through.
pub async fn add_cache_checksum(
    db: &StorePool,
    proxy: Option<&crate::services::proxy_service::ProxyService>,
    method: &Method,
    key: &str,
    rest: &str,
    mut response: Response,
) -> Response {
    let Some(proxy) = proxy else {
        return response;
    };
    if !matches!(*method, Method::GET | Method::HEAD)
        || !response.status().is_success()
        || response.headers().contains_key("x-checksum-sha256")
    {
        return response;
    }
    let Some(ApiRead::File(file)) = classify_read(rest) else {
        return response;
    };
    let Some(path) = cache_path_of(file) else {
        return response;
    };
    for remote in remote_keys(db, key).await {
        if let Some(e) = proxy
            .load_cached_entries(&remote, std::slice::from_ref(&path))
            .await
            .pop()
        {
            set_checksum_headers(response.headers_mut(), (e.checksum_sha256, None, None));
            break;
        }
    }
    response
}

/// An href the native index built (`/pypi/<key>/...`), relative to the page
/// whose directory is `dir` (REQ-PYPI-011, REQ-PYPI-013). A file link takes
/// Artifactory's `<name>/<ver>/<file>` layout, so a project page links
/// `../../<name>/<ver>/<file>#sha256=...`. `None` for any other href.
fn relative_href(href: &str, key: &str, dir: &[&str]) -> Option<String> {
    let native = href.strip_prefix(&format!("/pypi/{key}/"))?;
    let (path, fragment) = match native.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (native, None),
    };
    let target = match path.split('/').collect::<Vec<_>>().as_slice() {
        ["simple", name, file] if !file.is_empty() => match version_of(file) {
            Some(v) => format!("{name}/{v}/{file}"),
            None => path.to_string(),
        },
        _ => path.to_string(),
    };
    let segments: Vec<&str> = target.split('/').collect();
    let target_dir = &segments[..segments.len() - 1];
    let common = dir
        .iter()
        .zip(target_dir)
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = "../".repeat(dir.len() - common);
    out.push_str(&segments[common..].join("/"));
    if out.is_empty() {
        out.push_str("./");
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
}

/// Rewrite every native href on a simple-index page relative to the page,
/// so it stays in the Artifactory URL space. Other hrefs pass unchanged.
pub fn rewrite_index_html(html: &str, key: &str, dir: &[&str]) -> String {
    const ATTR: &str = "href=\"";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find(ATTR) {
        let value_start = start + ATTR.len();
        let Some(len) = rest[value_start..].find('"') else {
            break;
        };
        let value = &rest[value_start..value_start + len];
        out.push_str(&rest[..value_start]);
        match relative_href(value, key, dir) {
            Some(rel) => out.push_str(&rel),
            None => out.push_str(value),
        }
        rest = &rest[value_start + len..];
    }
    out.push_str(rest);
    out
}

/// The checksums of a stored distribution (sha256, sha1, md5).
type Checksums = (String, Option<String>, Option<String>);

/// Look a distribution up by file name in the repository `key` names or,
/// for a virtual, in its members (the virtual's own copy first).
async fn file_checksums(db: &StorePool, key: &str, file: &str) -> Option<Checksums> {
    arsenal_store::query_as::<_, Checksums>(
        r#"SELECT a.checksum_sha256, a.checksum_sha1, a.checksum_md5
           FROM artifacts a
           JOIN repositories r ON r.id = a.repository_id
           WHERE NOT a.is_deleted
             AND a.path LIKE '%/' || $2 ESCAPE '\'
             AND (r.key = $1 OR r.id IN (
                   SELECT m.member_repo_id FROM virtual_repo_members m
                   JOIN repositories v ON v.id = m.virtual_repo_id
                   WHERE v.key = $1))
           ORDER BY (r.key = $1) DESC
           LIMIT 1"#,
    )
    .bind(key)
    .bind(crate::api::handlers::escape_filename_for_like(file))
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// The stored md5 of each of `files`, by file name, in the repository `key`
/// names or its members (the virtual's own copy first).
async fn file_md5s(db: &StorePool, key: &str, files: &[String]) -> BTreeMap<String, String> {
    if files.is_empty() {
        return BTreeMap::new();
    }
    arsenal_store::query_as::<_, (String, String)>(
        r#"SELECT DISTINCT ON (registry_match(a.path,'[^/]+$')) registry_match(a.path,'[^/]+$'), a.checksum_md5
           FROM artifacts a
           JOIN repositories r ON r.id = a.repository_id
           WHERE NOT a.is_deleted
             AND a.checksum_md5 IS NOT NULL
             AND registry_match(a.path,'[^/]+$') = ANY($2)
             AND (r.key = $1 OR r.id IN (
                   SELECT m.member_repo_id FROM virtual_repo_members m
                   JOIN repositories v ON v.id = m.virtual_repo_id
                   WHERE v.key = $1))
           ORDER BY registry_match(a.path,'[^/]+$'), (r.key = $1) DESC"#,
    )
    .bind(key)
    .bind(files)
    .fetch_all(db)
    .await
    .map(|rows| rows.into_iter().collect())
    .unwrap_or_default()
}

/// Every file entry of a legacy JSON document: `urls[]` and each
/// `releases.<ver>[]`.
fn json_file_entries(doc: &mut Value) -> Vec<&mut Value> {
    let mut out = Vec::new();
    let Some(obj) = doc.as_object_mut() else {
        return out;
    };
    for (field, value) in obj.iter_mut() {
        match (field.as_str(), value) {
            ("urls", Value::Array(files)) => out.extend(files.iter_mut()),
            ("releases", Value::Object(releases)) => {
                for files in releases.values_mut() {
                    if let Value::Array(files) = files {
                        out.extend(files.iter_mut());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Add `digests.md5` to every file entry that lacks it and whose file name
/// `md5s` knows (REQ-PYPI-025). Returns whether anything changed.
pub fn add_md5_digests(doc: &mut Value, md5s: &BTreeMap<String, String>) -> bool {
    let mut changed = false;
    for entry in json_file_entries(doc) {
        let Some(md5) = entry
            .get("filename")
            .and_then(Value::as_str)
            .and_then(|f| md5s.get(f))
            .cloned()
        else {
            continue;
        };
        let Some(entry) = entry.as_object_mut() else {
            continue;
        };
        let digests = entry
            .entry("digests")
            .or_insert_with(|| Value::Object(Default::default()));
        if let Some(d) = digests.as_object_mut() {
            if !d.contains_key("md5") {
                d.insert("md5".into(), Value::String(md5));
                changed = true;
            }
        }
    }
    changed
}

/// The file names a legacy JSON document lists.
fn json_file_names(doc: &mut Value) -> Vec<String> {
    let mut names: Vec<String> = json_file_entries(doc)
        .into_iter()
        .filter_map(|e| {
            e.get("filename")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Add Artifactory's `X-Checksum-*` headers a download carries
/// (REQ-PYPI-016), keeping any the native response already set.
fn set_checksum_headers(headers: &mut HeaderMap, (sha256, sha1, md5): Checksums) {
    for (name, value) in [
        ("x-checksum-sha256", Some(sha256)),
        ("x-checksum-sha1", sha1),
        ("x-checksum-md5", md5),
    ] {
        let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
            continue;
        };
        if headers.contains_key(name) {
            continue;
        }
        if let Ok(v) = HeaderValue::from_str(value.trim()) {
            headers.insert(header::HeaderName::from_static(name), v);
        }
    }
}

/// Finish a successful PyPI read the native routes answered: an HTML index
/// page gets relative hrefs, a file download its checksum headers. Anything
/// else passes through unchanged.
pub async fn finish_read(
    db: &StorePool,
    method: &Method,
    key: &str,
    rest: &str,
    response: Response,
) -> Response {
    if !matches!(*method, Method::GET | Method::HEAD) || !response.status().is_success() {
        return response;
    }
    match classify_read(rest) {
        Some(ApiRead::File(file)) => {
            let mut response = response;
            if let Some(sums) = file_checksums(db, key, file).await {
                set_checksum_headers(response.headers_mut(), sums);
            }
            response
        }
        Some(ApiRead::Json)
            if *method == Method::GET
                && response.status() == StatusCode::OK
                && is_json(response.headers()) =>
        {
            let (mut parts, body) = response.into_parts();
            // The JSON document is metadata the native handler built in
            // memory; the read stays bounded by `INDEX_PAGE_CAP`.
            // STREAMING-EXEMPT: JSON metadata page, capped at INDEX_PAGE_CAP
            #[allow(clippy::disallowed_methods)]
            let Ok(bytes) = to_bytes(body, INDEX_PAGE_CAP).await
            else {
                return ArtifactoryError::new(
                    StatusCode::BAD_GATEWAY,
                    "PyPI JSON document could not be read",
                )
                .into_response();
            };
            let Ok(mut doc) = serde_json::from_slice::<Value>(&bytes) else {
                return Response::from_parts(parts, Body::from(bytes));
            };
            let names = json_file_names(&mut doc);
            let md5s = file_md5s(db, key, &names).await;
            if !add_md5_digests(&mut doc, &md5s) {
                return Response::from_parts(parts, Body::from(bytes));
            }
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::ETAG);
            Response::from_parts(parts, Body::from(doc.to_string()))
        }
        Some(ApiRead::Index { dir })
            if *method == Method::GET
                && response.status() == StatusCode::OK
                && is_html(response.headers()) =>
        {
            let (mut parts, body) = response.into_parts();
            // An index page is metadata the native handler itself rendered
            // in memory; the read stays bounded by `INDEX_PAGE_CAP`.
            // STREAMING-EXEMPT: HTML index page, capped at INDEX_PAGE_CAP
            #[allow(clippy::disallowed_methods)]
            let Ok(bytes) = to_bytes(body, INDEX_PAGE_CAP).await
            else {
                return ArtifactoryError::new(
                    StatusCode::BAD_GATEWAY,
                    "Simple index page could not be read",
                )
                .into_response();
            };
            let html = String::from_utf8_lossy(&bytes);
            let body = rewrite_index_html(&html, key, &dir);
            parts.headers.remove(header::CONTENT_LENGTH);
            Response::from_parts(parts, Body::from(body))
        }
        _ => response,
    }
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("application/json"))
}

fn is_html(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/html"))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_overwrite_needs_the_delete_scope_and_the_repository() {
        use crate::models::access_scope::AccessScope;
        let repo = Uuid::new_v4();
        let admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        };
        assert!(may_overwrite(true, &admin, repo));
        assert!(!may_overwrite(false, &admin, repo));
        let write_only = AuthExtension {
            scopes: Some(vec!["write:artifacts".into()]),
            ..admin.clone()
        };
        assert!(!may_overwrite(true, &write_only, repo));
        let with_delete = AuthExtension {
            scopes: Some(vec!["write:artifacts".into(), "delete:artifacts".into()]),
            ..admin.clone()
        };
        assert!(may_overwrite(true, &with_delete, repo));
        let elsewhere = AuthExtension {
            allowed_repo_ids: AccessScope::Restricted(vec![Uuid::new_v4()]),
            ..admin.clone()
        };
        assert!(!may_overwrite(true, &elsewhere, repo));
        let user = AuthExtension {
            is_admin: false,
            ..admin
        };
        assert!(!may_overwrite(true, &user, repo));
    }

    fn props(path: &str, meta: Option<Value>) -> BTreeMap<String, Vec<String>> {
        let mut p = BTreeMap::new();
        add_derived_properties(path, meta.as_ref(), &mut p);
        p
    }

    #[test]
    fn metadata_supplies_every_property() {
        let meta = json!({
            "name": "My_Pkg",
            "normalized_name": "my-pkg",
            "version": "1.2.3",
            "pkg_info": {"summary": "a thing", "requires_python": ">=3.7"},
        });
        let p = props("my-pkg/1.2.3/My_Pkg-1.2.3-py3-none-any.whl", Some(meta));
        assert_eq!(p["pypi.name"], vec!["My_Pkg"]);
        assert_eq!(p["pypi.version"], vec!["1.2.3"]);
        assert_eq!(p["pypi.normalized.name"], vec!["my-pkg"]);
        assert_eq!(p["pypi.summary"], vec!["a thing"]);
        assert_eq!(p["pypi.requires.python"], vec![">=3.7"]);
    }

    #[test]
    fn plain_put_falls_back_to_the_path() {
        let p = props("Foo.Bar/2.0.0/foo_bar-2.0.0-py3-none-any.whl", None);
        assert_eq!(p["pypi.name"], vec!["Foo.Bar"]);
        assert_eq!(p["pypi.version"], vec!["2.0.0"]);
        assert_eq!(p["pypi.normalized.name"], vec!["foo-bar"]);
        assert!(!p.contains_key("pypi.summary"));
        assert!(!p.contains_key("pypi.requires.python"));
        // Blank metadata values do not hide the path.
        let p = props(
            "a/1.0/a-1.0.tar.gz",
            Some(json!({"name": " ", "pkg_info": {"summary": ""}})),
        );
        assert_eq!(p["pypi.name"], vec!["a"]);
        assert!(!p.contains_key("pypi.summary"));
    }

    #[test]
    fn non_distributions_get_nothing_and_explicit_values_win() {
        assert!(props("a/1.0/README.txt", None).is_empty());
        assert!(props("a.whl", None).is_empty());
        assert!(
            props("not-an-object/1/x.whl", Some(json!("str")))["pypi.name"] == ["not-an-object"]
        );
        let mut p = BTreeMap::new();
        p.insert("pypi.name".to_string(), vec!["explicit".to_string()]);
        add_derived_properties("a/1.0/a-1.0.whl", None, &mut p);
        assert_eq!(p["pypi.name"], vec!["explicit"]);
        assert_eq!(p["pypi.version"], vec!["1.0"]);
    }

    #[test]
    fn only_admins_overwrite_and_only_through_artifactory() {
        use crate::models::access_scope::AccessScope;
        let repo = Uuid::new_v4();
        let who = |is_admin, allowed_repo_ids| AuthExtension {
            is_admin,
            allowed_repo_ids,
            ..Default::default()
        };
        let admin = who(true, AccessScope::Admin);
        assert!(may_overwrite(true, &admin, repo));
        assert!(!may_overwrite(true, &who(false, AccessScope::Admin), repo));
        assert!(!may_overwrite(false, &admin, repo));
        // A repository-restricted admin token: only inside its list.
        let own = who(true, AccessScope::Restricted(vec![repo]));
        assert!(may_overwrite(true, &own, repo));
        let other = who(true, AccessScope::Restricted(vec![Uuid::new_v4()]));
        assert!(!may_overwrite(true, &other, repo));
        assert!(is_pypi("pypi") && !is_pypi("npm"));
    }

    #[test]
    fn overwrite_replaces_any_live_file() {
        let p = overwrite_precondition();
        assert!(p.replaces_current());
        assert!(p.holds(Some("abc")));
        assert!(!p.holds(None));
    }

    #[test]
    fn reads_are_classified_into_pages_and_files() {
        assert_eq!(
            classify_read("simple"),
            Some(ApiRead::Index { dir: vec![] })
        );
        assert_eq!(
            classify_read("simple/"),
            Some(ApiRead::Index {
                dir: vec!["simple"]
            })
        );
        assert_eq!(
            classify_read("simple/p"),
            Some(ApiRead::Index {
                dir: vec!["simple"]
            })
        );
        assert_eq!(
            classify_read("simple/p/"),
            Some(ApiRead::Index {
                dir: vec!["simple", "p"]
            })
        );
        assert_eq!(
            classify_read("simple/p/p-1.0.tar.gz"),
            Some(ApiRead::File("p-1.0.tar.gz"))
        );
        assert_eq!(
            classify_read("p/1.0/p-1.0-py3-none-any.whl"),
            Some(ApiRead::File("p-1.0-py3-none-any.whl"))
        );
        assert_eq!(classify_read("pypi/p/json"), Some(ApiRead::Json));
        assert_eq!(classify_read("pypi/p/1.0/json"), Some(ApiRead::Json));
        assert_eq!(classify_read("pypi//json"), None);
        assert_eq!(classify_read(""), None);
        assert_eq!(classify_read("p/1.0/"), None);
        assert_eq!(classify_read("simple//x"), None);
    }

    #[test]
    fn json_entries_get_the_stored_md5() {
        let mut doc = json!({
            "info": {"version": "1.1"},
            "urls": [
                {"filename": "p-1.1.tar.gz", "digests": {"sha256": "aa"}},
                {"filename": "p-1.1-py3-none-any.whl", "digests": {"sha256": "bb", "md5": "keep"}},
                {"filename": "unknown.zip"}
            ],
            "releases": {"1.0": [{"filename": "p-1.0.tar.gz"}]}
        });
        assert_eq!(
            json_file_names(&mut doc),
            vec![
                "p-1.0.tar.gz",
                "p-1.1-py3-none-any.whl",
                "p-1.1.tar.gz",
                "unknown.zip"
            ]
        );
        let md5s: BTreeMap<String, String> = [
            ("p-1.1.tar.gz", "m11"),
            ("p-1.1-py3-none-any.whl", "other"),
            ("p-1.0.tar.gz", "m10"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        assert!(add_md5_digests(&mut doc, &md5s));
        assert_eq!(doc.pointer("/urls/0/digests/md5"), Some(&json!("m11")));
        assert_eq!(doc.pointer("/urls/0/digests/sha256"), Some(&json!("aa")));
        assert_eq!(doc.pointer("/urls/1/digests/md5"), Some(&json!("keep")));
        assert_eq!(doc.pointer("/urls/2/digests"), None);
        assert_eq!(
            doc.pointer("/releases/1.0/0/digests/md5"),
            Some(&json!("m10"))
        );
        assert!(!add_md5_digests(&mut doc, &md5s));
        assert!(!add_md5_digests(&mut json!([1]), &md5s));
    }

    #[test]
    fn json_content_type_is_recognised() {
        let mut h = HeaderMap::new();
        assert!(!is_json(&h));
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        assert!(is_json(&h));
    }

    #[test]
    fn cache_paths_come_from_file_names() {
        assert_eq!(
            cache_path_of("six-1.16.0-py2.py3-none-any.whl").as_deref(),
            Some("simple/six/six-1.16.0-py2.py3-none-any.whl")
        );
        assert_eq!(
            cache_path_of("Foo_Bar-2.0.tar.gz").as_deref(),
            Some("simple/foo-bar/Foo_Bar-2.0.tar.gz")
        );
        assert_eq!(cache_path_of("noversion.tar.gz"), None);
        assert_eq!(cache_path_of("readme.txt"), None);
    }

    #[test]
    fn versions_come_from_file_names() {
        assert_eq!(version_of("a_b-1.2.3-py3-none-any.whl"), Some("1.2.3"));
        assert_eq!(version_of("a_b-1.2.3.tar.gz"), Some("1.2.3"));
        assert_eq!(version_of("a-b-2.0.zip"), Some("2.0"));
        assert_eq!(version_of("a-0.1-py3.9.egg"), Some("0.1"));
        assert_eq!(version_of("a.whl"), None);
        assert_eq!(version_of("README"), None);
        assert_eq!(version_of("a-.tar.gz"), None);
    }

    #[test]
    fn root_page_links_project_names_relatively() {
        let html = r#"<a href="/pypi/k/simple/my-pkg/">my-pkg</a><a href="https://x/y">y</a>"#;
        assert_eq!(
            rewrite_index_html(html, "k", &["simple"]),
            r#"<a href="my-pkg/">my-pkg</a><a href="https://x/y">y</a>"#
        );
        // `/simple` without the slash resolves against the API base.
        assert_eq!(
            rewrite_index_html(html, "k", &[]),
            r#"<a href="simple/my-pkg/">my-pkg</a><a href="https://x/y">y</a>"#
        );
        // Another repository's links are left alone.
        assert_eq!(rewrite_index_html(html, "other", &["simple"]), html);
    }

    #[test]
    fn project_page_links_files_in_the_artifactory_layout() {
        let html = concat!(
            r#"<a href="/pypi/k/simple/p/p-1.0-py3-none-any.whl#sha256=ab" "#,
            r#"data-requires-python="&gt;=3.7">p-1.0-py3-none-any.whl</a>"#,
            r#"<a href="/pypi/k/simple/p/odd#sha256=cd">odd</a>"#,
            r#"<a href="broken"#
        );
        let out = rewrite_index_html(html, "k", &["simple", "p"]);
        assert!(out.contains(r#"href="../../p/1.0/p-1.0-py3-none-any.whl#sha256=ab""#));
        assert!(out.contains(r#"data-requires-python="&gt;=3.7""#));
        // No version in the name: the native file route, still relative.
        assert!(out.contains(r#"href="odd#sha256=cd""#));
        assert!(out.ends_with(r#"<a href="broken"#));
        // A page fetched under another spelling links the same files.
        let alt = rewrite_index_html(html, "k", &["simple", "P"]);
        assert!(alt.contains(r#"href="../../p/1.0/p-1.0-py3-none-any.whl#sha256=ab""#));
        assert!(alt.contains(r#"href="../p/odd#sha256=cd""#));
        // The page itself, and a link one level up.
        assert_eq!(
            relative_href("/pypi/k/simple/p/", "k", &["simple", "p"]).as_deref(),
            Some("./")
        );
        assert_eq!(
            relative_href("/pypi/k/simple/", "k", &["simple", "p"]).as_deref(),
            Some("../")
        );
    }

    #[test]
    fn checksum_headers_fill_only_what_is_missing() {
        let mut h = HeaderMap::new();
        h.insert("x-checksum-sha256", HeaderValue::from_static("native"));
        set_checksum_headers(&mut h, ("ours".into(), Some("s1".into()), Some(" ".into())));
        assert_eq!(h["x-checksum-sha256"], "native");
        assert_eq!(h["x-checksum-sha1"], "s1");
        assert!(!h.contains_key("x-checksum-md5"));
    }

    #[test]
    fn only_html_pages_are_html() {
        let mut h = HeaderMap::new();
        assert!(!is_html(&h));
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        assert!(is_html(&h));
    }

    #[tokio::test]
    async fn failed_and_non_read_responses_pass_through() {
        // No database is touched for these: the pool is never connected.
        let db = StorePool::connect_lazy("http://127.0.0.1:1").unwrap();
        let resp = finish_read(
            &db,
            &Method::POST,
            "k",
            "simple/",
            StatusCode::OK.into_response(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = finish_read(
            &db,
            &Method::GET,
            "k",
            "simple/",
            StatusCode::NOT_FOUND.into_response(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let page = Response::builder()
            .header(header::CONTENT_TYPE, "text/html")
            .header(header::CONTENT_LENGTH, "40")
            .body(Body::from(r#"<a href="/pypi/k/simple/a/">a</a>"#))
            .unwrap();
        let resp = finish_read(&db, &Method::GET, "k", "simple/", page).await;
        assert!(!resp.headers().contains_key(header::CONTENT_LENGTH));
        #[allow(clippy::disallowed_methods)]
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], br#"<a href="a/">a</a>"#);
    }
}
