//! NuGet under `/repository/<r>/` (N3.6): the Nexus URL layout over the
//! native NuGet handler.
//!
//! - The service index lives at `<r>/index.json` (native: `v3/index.json`).
//!   A hosted or group repository names exactly Nexus's resources
//!   ([`own_index`]): `PackageBaseAddress/3.0.0` = `<r>/v3/content/`, search
//!   under `<r>/v3/query/{0,beta,rc}`, registrations under
//!   `<r>/v3/registration/` (a group numbers them `0/`..`5/`), and on a
//!   hosted repository the publish resources at `<r>`. Their reads are
//!   answered by [`super::nuget_hosted`]; what follows is the proxy side.
//! - A V3 proxy rewrites its upstream's index instead: the read resources
//!   point at itself (`PackageBaseAddress` = `<r>/v3/content/0`, the
//!   `SearchQueryService*` entries `<r>/v3/query/0`, `/1`, ... and the
//!   `RegistrationsBaseUrl*` entries `<r>/v3/registration/0`, `/1`, ...
//!   numbered in index order), each with `@nxrmRemote` = the upstream `@id`
//!   without a trailing `/`; every other entry (publish, autocomplete, ...)
//!   is the upstream's as is.
//! - `v3/content/[<n>/]...` is the native flat container, `v3/query/<n>` the
//!   native search, `v3/registration/<n>/...` the native registrations; the
//!   JSON they answer names native URLs, rewritten to the Nexus ones.
//! - A push is a multipart `PUT <r>/`, answered `201` without a body.

use axum::{
    body::Body,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;
use crate::compat::nexus::CONTENT_PREFIX;

use super::assets::AssetRow;

/// The largest JSON document (index, registration, search) rewritten in memory.
const MAX_DOCUMENT: usize = 64 << 20;

/// What a NuGet request under `/repository/<r>/` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// `GET <r>/index.json`.
    Index,
    /// A JSON read whose native URLs are rewritten (registration, search).
    Document(String),
    /// Anything else, at this native path (still percent-encoded).
    Native(String),
    /// `PUT <r>/`: a package push.
    Push,
}

/// The route of `method` on `raw_path` (below the repository, leading `/`,
/// still percent-encoded).
pub fn route(method: &Method, raw_path: &str) -> Route {
    let read = matches!(*method, Method::GET | Method::HEAD);
    if *method == Method::PUT && raw_path == "/" {
        return Route::Push;
    }
    if read && raw_path == "/index.json" {
        return Route::Index;
    }
    if let Some(rest) = raw_path.strip_prefix("/v3/content/") {
        return Route::Native(format!("/v3/flatcontainer/{}", strip_ordinal(rest)));
    }
    if let Some(rest) = raw_path.strip_prefix("/v3/query/") {
        let ordinal_only = rest.split('/').next().is_some_and(is_ordinal);
        if read && ordinal_only {
            return Route::Document("/v3/search".to_string());
        }
    }
    if let Some(rest) = raw_path.strip_prefix("/v3/registration/") {
        if read {
            return Route::Document(format!("/v3/registration/{}", strip_ordinal(rest)));
        }
    }
    if let Some((id, version)) = read.then(|| package_coordinates(raw_path)).flatten() {
        return Route::Native(format!(
            "/v3/flatcontainer/{id}/{version}/{id}.{version}.nupkg"
        ));
    }
    Route::Native(raw_path.to_string())
}

/// `(<lower-id>, <lower-version>)` of the Nexus package asset path
/// `/<id>/<version>`; `None` for any other path.
pub fn package_coordinates(raw_path: &str) -> Option<(String, String)> {
    let (id, version) = raw_path.strip_prefix('/')?.split_once('/')?;
    let reserved = matches!(id, "v2" | "v3" | "api" | "symbols");
    if reserved || id.is_empty() || version.is_empty() || version.contains('/') {
        return None;
    }
    if version == "index.json" || !version.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    Some((id.to_lowercase(), version.to_lowercase()))
}

/// The Nexus path (`<lower-id>/<version>`, no leading `/`) of a native
/// package asset: hosted `<id>/<v>/<id>.<v>.nupkg` or the proxy cache's
/// `v3/flatcontainer/<id>/<v>/<file>.nupkg`. Other paths stay as they are.
pub fn asset_path(native: &str) -> String {
    let bare = native.trim_start_matches('/');
    let inner = bare.strip_prefix("v3/flatcontainer/").unwrap_or(bare);
    match inner.split('/').collect::<Vec<_>>().as_slice() {
        [id, v, file]
            if file.to_ascii_lowercase().ends_with(".nupkg")
                && !file.to_ascii_lowercase().ends_with(".symbols.nupkg") =>
        {
            format!("{}/{}", id.to_lowercase(), v.to_lowercase())
        }
        _ => bare.to_string(),
    }
}

/// The asset rows of a nuget repository in Nexus form: packages at
/// `<lower-id>/<version>`, their component named by the `.nuspec` id the
/// push recorded (the native name is lowercased), the version from the path
/// for a proxy-cached package.
pub(crate) async fn asset_rows(
    db: &arsenal_store::StorePool,
    mut rows: Vec<AssetRow>,
) -> Vec<AssetRow> {
    let ids: Vec<uuid::Uuid> = rows.iter().map(|r| r.id).collect();
    let declared: std::collections::HashMap<uuid::Uuid, String> =
        arsenal_store::query_as::<_, (uuid::Uuid, String)>(
            "SELECT artifact_id, metadata->>'id' FROM artifact_metadata \
          WHERE artifact_id = ANY($1) AND metadata->>'id' IS NOT NULL",
        )
        .bind(&ids)
        .fetch_all(db)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    for row in &mut rows {
        apply_asset_form(row, declared.get(&row.id).map(String::as_str));
    }
    rows.sort_by(|a, b| a.path.cmp(&b.path).then(a.id.cmp(&b.id)));
    rows
}

/// `row` in Nexus form, `declared` the `.nuspec` id when known.
pub fn apply_asset_form(row: &mut AssetRow, declared: Option<&str>) {
    let path = asset_path(&row.path);
    if path == row.path.trim_start_matches('/') {
        return;
    }
    if let Some((id, version)) = path.split_once('/') {
        row.name = declared
            .filter(|d| d.eq_ignore_ascii_case(id))
            .unwrap_or(id)
            .to_string();
        if row.version.as_deref().is_none_or(str::is_empty) {
            row.version = Some(version.to_string());
        }
    }
    row.path = path;
}

fn is_ordinal(seg: &str) -> bool {
    !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit())
}

/// `rest` (below `v3/content/` or `v3/registration/`) without the resource
/// ordinal a proxy's index puts in front (`0/<id>/index.json`). A flat
/// container path has two segments (`<id>/index.json`) or three
/// (`<id>/<v>/<file>`); a registration path two (`<id>/index.json`) or more
/// (pages). With a leading ordinal it has one more, so an ordinal followed
/// by `<id>/index.json` or `<id>/<v>/<file>` is dropped.
pub fn strip_ordinal(rest: &str) -> &str {
    match rest.split_once('/') {
        Some((first, tail)) if is_ordinal(first) && tail.contains('/') => {
            let segs = tail.split('/').count();
            if segs >= 3 || tail.ends_with("/index.json") {
                tail
            } else {
                rest
            }
        }
        _ => rest,
    }
}

/// `<base>/repository/<r>` (no trailing `/`).
pub fn repo_base(base: &str, repo: &str) -> String {
    format!("{}{CONTENT_PREFIX}/{repo}", base.trim_end_matches('/'))
}

/// The Nexus service index of a hosted (`group` false) or group repository
/// at `rb` (`<base>/repository/<r>`): exactly Nexus's resources, in its
/// order. A group numbers its registration bases and takes no push.
pub fn own_index(rb: &str, group: bool) -> Value {
    let entry = |id: String, ty: &str| json!({"@id": id, "@type": ty});
    let mut resources = vec![
        entry(format!("{rb}/v3/content/"), "PackageBaseAddress/3.0.0"),
        entry(format!("{rb}/v3/query/0"), "SearchQueryService"),
        entry(
            format!("{rb}/v3/query/beta"),
            "SearchQueryService/3.0.0-beta",
        ),
        entry(format!("{rb}/v3/query/rc"), "SearchQueryService/3.0.0-rc"),
    ];
    if group {
        for (n, ty) in [
            "RegistrationsBaseUrl",
            "RegistrationsBaseUrl/3.0.0-beta",
            "RegistrationsBaseUrl/3.0.0-rc",
            "RegistrationsBaseUrl/3.4.0",
            "RegistrationsBaseUrl/3.6.0",
            "RegistrationsBaseUrl/Versioned",
        ]
        .into_iter()
        .enumerate()
        {
            resources.push(entry(format!("{rb}/v3/registration/{n}/"), ty));
        }
        resources.push(entry(rb.to_string(), "LegacyGallery/2.0.0"));
    } else {
        for ty in [
            "RegistrationsBaseUrl",
            "RegistrationsBaseUrl/3.4.0",
            "RegistrationsBaseUrl/3.6.0",
            "RegistrationsBaseUrl/Versioned",
        ] {
            resources.push(entry(format!("{rb}/v3/registration/"), ty));
        }
        for ty in [
            "PackagePublish/2.0.0",
            "LegacyGallery/2.0.0",
            "SymbolPackagePublish/4.9.0",
        ] {
            resources.push(entry(rb.to_string(), ty));
        }
    }
    json!({"version": "3.0.0", "resources": resources})
}

/// A proxy's service index at `rb` from its upstream's `upstream` index.
pub fn proxy_index(upstream: &Value, rb: &str) -> Value {
    let mut out = match upstream {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    if !out.contains_key("version") {
        out.insert("version".into(), json!("3.0.0"));
    }
    let (mut query, mut reg) = (0usize, 0usize);
    let resources: Vec<Value> = upstream
        .get("resources")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|r| {
            let ty = r.get("@type").and_then(Value::as_str).unwrap_or("");
            let id = r.get("@id").and_then(Value::as_str).unwrap_or("");
            let local = if ty.starts_with("PackageBaseAddress") {
                format!("{rb}/v3/content/0")
            } else if ty.starts_with("SearchQueryService") {
                query += 1;
                format!("{rb}/v3/query/{}", query - 1)
            } else if ty.starts_with("RegistrationsBaseUrl") {
                reg += 1;
                format!("{rb}/v3/registration/{}", reg - 1)
            } else {
                return r.clone();
            };
            let mut m = r.as_object().cloned().unwrap_or_default();
            m.insert("@id".into(), json!(local));
            m.insert("@nxrmRemote".into(), json!(id.trim_end_matches('/')));
            Value::Object(m)
        })
        .collect();
    out.insert("resources".into(), Value::Array(resources));
    Value::Object(out)
}

/// `doc` (a JSON document the native handler wrote) with its native URLs of
/// repository `repo` below `base` moved to the Nexus ones.
pub fn rewrite_native_urls(doc: &str, base: &str, repo: &str) -> String {
    let base = base.trim_end_matches('/');
    let native = format!("{base}/nuget/{repo}");
    let rb = repo_base(base, repo);
    doc.replace(
        &format!("{native}/v3/flatcontainer/"),
        &format!("{rb}/v3/content/"),
    )
    .replace(
        &format!("{native}/v3/registration/"),
        &format!("{rb}/v3/registration/0/"),
    )
    .replace(&format!("{native}/v3/search"), &format!("{rb}/v3/query/0"))
}

/// A JSON answer.
fn json_response(doc: &Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        doc.to_string(),
    )
        .into_response()
}

/// The service index of `repo`, as seen at `base`.
pub(crate) async fn index(
    state: &SharedState,
    repo: &Resolved,
    base: &str,
    method: &Method,
) -> Response {
    let rb = repo_base(base, &repo.repo.key);
    let doc = if repo.kind == NexusType::Proxy {
        match upstream_index(state, repo).await {
            Ok(up) => proxy_index(&up, &rb),
            Err(resp) => return resp,
        }
    } else {
        own_index(&rb, repo.kind == NexusType::Group)
    };
    let resp = json_response(&doc);
    if *method == Method::HEAD {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

/// The upstream service index of the proxy `repo` (through the native
/// proxy cache, under the native handler's own cache key).
async fn upstream_index(state: &SharedState, repo: &Resolved) -> Result<Value, Response> {
    let failure = || super::dispatch::upstream_failure("nuget", &Method::GET);
    let (Some(upstream), Some(proxy)) = (
        repo.repo.upstream_url.as_deref(),
        state.proxy_service.as_ref(),
    ) else {
        return Err(failure());
    };
    let trimmed = upstream.trim_end_matches('/');
    let index_url = if trimmed.ends_with("index.json") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/index.json")
    };
    let (body, _) = crate::api::handlers::proxy_helpers::proxy_fetch_capped_with_cache_key(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        &index_url,
        "v3/index.json",
        crate::api::handlers::proxy_helpers::DEFAULT_METADATA_MAX_BYTES,
    )
    .await
    .map_err(|resp| {
        if resp.status() == StatusCode::NOT_FOUND {
            NexusError::html(StatusCode::NOT_FOUND).into_response()
        } else {
            failure()
        }
    })?;
    serde_json::from_slice(&body).map_err(|_| failure())
}

/// The native JSON `response` with its native URLs rewritten.
pub async fn rewrite_response(response: Response, base: &str, repo: &str) -> Response {
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("json"));
    if response.status() != StatusCode::OK
        || !is_json
        || response.headers().contains_key(header::CONTENT_ENCODING)
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a NuGet JSON service document the native handler built, capped at
    // MAX_DOCUMENT (64 MiB) (#1608)
    let bytes = match axum::body::to_bytes(body, MAX_DOCUMENT).await {
        Ok(b) => b,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let body = match std::str::from_utf8(&bytes) {
        Ok(text) => {
            let out = rewrite_native_urls(text, base, repo);
            parts.headers.remove(header::CONTENT_LENGTH);
            if let Ok(len) = HeaderValue::from_str(&out.len().to_string()) {
                parts.headers.insert(header::CONTENT_LENGTH, len);
            }
            Body::from(out)
        }
        Err(_) => Body::from(bytes),
    };
    Response::from_parts(parts, body)
}

/// Nexus's answer to a push the native handler took.
pub fn pushed(response: Response) -> Response {
    if response.status().is_success() {
        StatusCode::CREATED.into_response()
    } else {
        response
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nexus_paths_map_onto_the_native_routes() {
        let get = Method::GET;
        assert_eq!(route(&get, "/index.json"), Route::Index);
        assert_eq!(route(&Method::PUT, "/"), Route::Push);
        assert_eq!(
            route(&get, "/v3/content/a.b/index.json"),
            Route::Native("/v3/flatcontainer/a.b/index.json".into())
        );
        assert_eq!(
            route(&get, "/v3/content/0/a.b/index.json"),
            Route::Native("/v3/flatcontainer/a.b/index.json".into())
        );
        assert_eq!(
            route(&get, "/v3/content/a.b/1.0.0/a.b.1.0.0.nupkg"),
            Route::Native("/v3/flatcontainer/a.b/1.0.0/a.b.1.0.0.nupkg".into())
        );
        assert_eq!(
            route(&get, "/v3/content/0/a.b/1.0.0/a.b.1.0.0.nupkg"),
            Route::Native("/v3/flatcontainer/a.b/1.0.0/a.b.1.0.0.nupkg".into())
        );
        // A package whose id is a number keeps its id.
        assert_eq!(
            route(&get, "/v3/content/7/index.json"),
            Route::Native("/v3/flatcontainer/7/index.json".into())
        );
        assert_eq!(
            route(&get, "/v3/query/0"),
            Route::Document("/v3/search".into())
        );
        assert_eq!(
            route(&get, "/v3/registration/1/a.b/index.json"),
            Route::Document("/v3/registration/a.b/index.json".into())
        );
        assert_eq!(
            route(&get, "/v3/registration/a.b/index.json"),
            Route::Document("/v3/registration/a.b/index.json".into())
        );
        assert_eq!(route(&get, "/v2/"), Route::Native("/v2/".into()));
    }

    #[test]
    fn packages_show_at_lower_id_and_version() {
        assert_eq!(asset_path("A.B/1.0.0/a.b.1.0.0.nupkg"), "a.b/1.0.0");
        assert_eq!(
            asset_path("/v3/flatcontainer/a.b/1.2.0/a.b.1.2.0.nupkg"),
            "a.b/1.2.0"
        );
        assert_eq!(asset_path("/v3/index.json"), "v3/index.json");
        let mut row = crate::compat::nexus::content::assets::tests::row(
            "v3/flatcontainer/a.b/1.2.0/a.b.1.2.0.nupkg",
        );
        row.version = None;
        apply_asset_form(&mut row, Some("A.B"));
        assert_eq!(row.path, "a.b/1.2.0");
        assert_eq!(row.name, "A.B");
        assert_eq!(row.version.as_deref(), Some("1.2.0"));
        let mut other = crate::compat::nexus::content::assets::tests::row("v3/index.json");
        let before = other.name.clone();
        apply_asset_form(&mut other, None);
        assert_eq!(other.name, before);
    }

    #[test]
    fn the_asset_path_serves_the_package() {
        assert_eq!(
            route(&Method::GET, "/A.B/1.0.0"),
            Route::Native("/v3/flatcontainer/a.b/1.0.0/a.b.1.0.0.nupkg".into())
        );
        assert_eq!(package_coordinates("/v3/index.json"), None);
        assert_eq!(package_coordinates("/a/index.json"), None);
        assert_eq!(package_coordinates("/a/b/c"), None);
    }

    #[test]
    fn a_hosted_index_names_the_nexus_layout() {
        let doc = own_index("http://h/repository/n", false);
        assert_eq!(doc["version"], "3.0.0");
        let pairs: Vec<(String, String)> = doc["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["@type"].as_str().unwrap().into(),
                    r["@id"].as_str().unwrap().into(),
                )
            })
            .collect();
        let b = "http://h/repository/n";
        assert_eq!(
            pairs[0],
            (
                "PackageBaseAddress/3.0.0".into(),
                format!("{b}/v3/content/")
            )
        );
        assert_eq!(
            pairs[4],
            (
                "RegistrationsBaseUrl".into(),
                format!("{b}/v3/registration/")
            )
        );
        assert_eq!(pairs[8], ("PackagePublish/2.0.0".into(), b.to_string()));
        assert_eq!(
            pairs[10],
            ("SymbolPackagePublish/4.9.0".into(), b.to_string())
        );
        assert_eq!(pairs.len(), 11);
    }

    #[test]
    fn a_group_index_numbers_its_registrations() {
        let doc = own_index("http://h/repository/g", true);
        let r = doc["resources"].as_array().unwrap();
        assert_eq!(r.len(), 11);
        assert_eq!(r[4]["@id"], "http://h/repository/g/v3/registration/0/");
        assert_eq!(r[9]["@type"], "RegistrationsBaseUrl/Versioned");
        assert_eq!(r[9]["@id"], "http://h/repository/g/v3/registration/5/");
        assert_eq!(r[10]["@type"], "LegacyGallery/2.0.0");
        assert!(r.iter().all(|e| e["@type"] != "PackagePublish/2.0.0"));
    }

    #[test]
    fn a_proxy_index_numbers_its_read_resources() {
        let up = json!({"version": "3.0.0", "resources": [
            {"@id": "http://u/q", "@type": "SearchQueryService"},
            {"@id": "http://u/reg/", "@type": "RegistrationsBaseUrl"},
            {"@id": "http://u/q2", "@type": "SearchQueryService/3.0.0-rc"},
            {"@id": "http://u/flat/", "@type": "PackageBaseAddress/3.0.0"},
            {"@id": "http://u/", "@type": "PackagePublish/2.0.0"},
            {"@id": "http://u/sym", "@type": "SymbolPackagePublish/4.9.0"}
        ]});
        let doc = proxy_index(&up, "http://h/repository/p");
        let r = doc["resources"].as_array().unwrap();
        assert_eq!(r[0]["@id"], "http://h/repository/p/v3/query/0");
        assert_eq!(r[0]["@nxrmRemote"], "http://u/q");
        assert_eq!(r[1]["@id"], "http://h/repository/p/v3/registration/0");
        assert_eq!(r[1]["@nxrmRemote"], "http://u/reg");
        assert_eq!(r[2]["@id"], "http://h/repository/p/v3/query/1");
        assert_eq!(r[3]["@id"], "http://h/repository/p/v3/content/0");
        assert_eq!(r[3]["@nxrmRemote"], "http://u/flat");
        assert_eq!(r[4], up["resources"][4]);
        assert_eq!(r[5], up["resources"][5]);
        assert!(r[4].get("@nxrmRemote").is_none());
    }

    #[test]
    fn native_urls_move_to_the_repository_mount() {
        let doc = r#"{"a":"http://h/nuget/n/v3/flatcontainer/x/1.0.0/x.1.0.0.nupkg","b":"http://h/nuget/n/v3/registration/x/index.json","c":"http://h/nuget/n/v3/search?q=x","d":"http://h/nuget/other/v3/search"}"#;
        let out = rewrite_native_urls(doc, "http://h/", "n");
        assert!(out.contains("http://h/repository/n/v3/content/x/1.0.0/x.1.0.0.nupkg"));
        assert!(out.contains("http://h/repository/n/v3/registration/0/x/index.json"));
        assert!(out.contains("http://h/repository/n/v3/query/0?q=x"));
        assert!(out.contains("http://h/nuget/other/v3/search"));
    }

    #[test]
    fn a_push_answers_201_without_a_body() {
        assert_eq!(
            pushed(StatusCode::OK.into_response()).status(),
            StatusCode::CREATED
        );
        assert_eq!(
            pushed(StatusCode::UNAUTHORIZED.into_response()).status(),
            StatusCode::UNAUTHORIZED
        );
    }
}
