//! Component searches (plan task 3.3; REQ-SCAN-025, 026, REQ-XRAY-DATA-021).
//!
//! - `POST /xray/api/v1/component/searchCvesByComponents` lists the CVEs of
//!   each component id (`npm://lodash:4.17.15`): from the issue registry when
//!   a scan has seen the component, else from an OSV query. A component
//!   neither knows answers an inline `error`, never an HTTP error.
//! - `POST /xray/api/v1/component/searchByCves` lists the component versions
//!   the registry has seen hit by each CVE, including components whose
//!   artifacts have since been deleted (`compat_xr_component_issues`).
//! - `GET /xray/api/v1/component/<name>` describes a package by name from its
//!   upstream registry (npm, PyPI).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::scan::findings::{self, Feeds};
use crate::compat::xray::summary::{internal, pkg_type_wire, strings};
use crate::compat::xray::wire::{parse_object, BodyError};

/// The inline error of a component no source knows.
pub const NO_COMPONENT: &str = "Failed to get component";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/xray/api/v1/component/searchCvesByComponents",
            post(search_cves_by_components),
        )
        .route("/xray/api/v1/component/searchByCves", post(search_by_cves))
        .route("/xray/api/v1/component/{name}", get(component_by_name))
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// `(scheme, name, version)` of a component id (`gav://g:a:v` → name `g:a`).
pub fn split_component(id: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = id.split_once("://")?;
    let (name, version) = rest.rsplit_once(':')?;
    if scheme.is_empty() || name.is_empty() || version.is_empty() {
        return None;
    }
    Some((scheme, name, version))
}

/// The repository package type of a component-id scheme.
pub fn scheme_format(scheme: &str) -> &str {
    match scheme {
        "gav" => "maven",
        "gem" => "rubygems",
        "deb" => "debian",
        "huggingfaceml" => "huggingface",
        other => other,
    }
}

/// Whether `s` reads `CVE-<year>-<number>`.
pub fn is_cve(s: &str) -> bool {
    let mut parts = s.split('-');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some("CVE"), Some(y), Some(n), None)
            if y.len() == 4
                && y.bytes().all(|b| b.is_ascii_digit())
                && n.len() >= 4
                && n.bytes().all(|b| b.is_ascii_digit())
    )
}

/// The CVE ids among `ids`, sorted and unique.
pub fn cves_of<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = ids
        .into_iter()
        .filter(|s| is_cve(s))
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// One `searchCvesByComponents` entry: the CVEs, or the inline error.
pub fn cves_entry(component: &str, cves: Option<Vec<String>>) -> Value {
    match cves {
        Some(c) => json!({ "component": component, "cves": c }),
        None => json!({ "component": component, "error": NO_COMPONENT, "cves": [] }),
    }
}

/// The public page of a package version (empty when no registry is known).
pub fn package_link(format: &str, name: &str, version: &str) -> String {
    match format {
        "npm" => format!("https://www.npmjs.com/package/{name}/v/{version}"),
        "pypi" => format!("https://pypi.org/project/{name}/{version}/"),
        "maven" => match name.split_once(':') {
            Some((g, a)) => format!("https://central.sonatype.com/artifact/{g}/{a}/{version}"),
            None => String::new(),
        },
        _ => String::new(),
    }
}

/// One `components[]` entry of `searchByCves`.
pub fn cve_component(id: &str) -> Option<Value> {
    let (scheme, name, version) = split_component(id)?;
    let format = scheme_format(scheme);
    Some(json!({
        "name": name,
        "package_type": pkg_type_wire(format),
        "version": version,
        "link": package_link(format, name, version),
    }))
}

/// The CVEs an OSV `/v1/query` answer lists, or `None` when it lists no
/// advisory at all (the component is unknown to the feed).
pub fn osv_query_cves(body: &Value) -> Option<Vec<String>> {
    let vulns = body.get("vulns").and_then(Value::as_array)?;
    if vulns.is_empty() {
        return None;
    }
    let ids = vulns.iter().flat_map(|v| {
        let id = v.get("id").and_then(Value::as_str);
        let aliases = v
            .get("aliases")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str);
        id.into_iter().chain(aliases)
    });
    Some(cves_of(ids))
}

/// The component document of a package name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PackageMeta {
    pub description: String,
    pub website_url: String,
    pub vcs_url: String,
    pub created: String,
    pub modified: String,
}

fn str_at<'a>(v: &'a Value, path: &[&str]) -> &'a str {
    let mut cur = v;
    for k in path {
        match cur.get(*k) {
            Some(n) => cur = n,
            None => return "",
        }
    }
    cur.as_str().unwrap_or("")
}

/// `git+https://x.git` → `https://x.git`.
fn clean_vcs(url: &str) -> String {
    url.strip_prefix("git+").unwrap_or(url).to_string()
}

/// What an npm packument says about its package.
pub fn npm_meta(doc: &Value) -> PackageMeta {
    let vcs = match doc.get("repository") {
        Some(Value::String(s)) => s.as_str(),
        Some(r) => str_at(r, &["url"]),
        None => "",
    };
    PackageMeta {
        description: str_at(doc, &["description"]).into(),
        website_url: str_at(doc, &["homepage"]).into(),
        vcs_url: clean_vcs(vcs),
        created: str_at(doc, &["time", "created"]).into(),
        modified: str_at(doc, &["time", "modified"]).into(),
    }
}

/// What a PyPI JSON document says about its project: the times are the
/// first and last upload over all releases.
pub fn pypi_meta(doc: &Value) -> PackageMeta {
    let info = doc.get("info").cloned().unwrap_or(Value::Null);
    let urls = info.get("project_urls").cloned().unwrap_or(Value::Null);
    let pick = |keys: &[&str]| {
        keys.iter()
            .map(|k| str_at(&urls, &[k]))
            .find(|s| !s.is_empty())
            .unwrap_or("")
            .to_string()
    };
    let mut website = str_at(&info, &["home_page"]).to_string();
    if website.is_empty() {
        website = pick(&["Homepage", "homepage", "Home"]);
    }
    let mut times: Vec<&str> = doc
        .get("releases")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(Value::as_array)
        .flatten()
        .map(|f| str_at(f, &["upload_time_iso_8601"]))
        .filter(|s| !s.is_empty())
        .collect();
    times.sort_unstable();
    PackageMeta {
        description: str_at(&info, &["summary"]).into(),
        website_url: website,
        vcs_url: pick(&["Source", "Source Code", "Repository", "Code", "GitHub"]),
        created: times.first().copied().unwrap_or("").into(),
        modified: times.last().copied().unwrap_or("").into(),
    }
}

/// The registry page of a package (the `sources[]` entry).
pub fn source_of(format: &str, name: &str) -> Value {
    match format {
        "npm" => json!({"name": "npm", "url": format!("https://www.npmjs.com/package/{name}")}),
        "pypi" => json!({"name": "PyPI", "url": format!("https://pypi.org/project/{name}/")}),
        "maven" => json!({"name": "Maven Central", "url": format!(
            "https://central.sonatype.com/artifact/{}",
            name.replace(':', "/")
        )}),
        other => json!({"name": other, "url": ""}),
    }
}

/// The `GET component/<name>` answer.
pub fn component_doc(name: &str, format: &str, meta: &PackageMeta) -> Value {
    json!({
        "component": name,
        "package_type": pkg_type_wire(format),
        "name": name,
        "description": meta.description,
        "website_url": meta.website_url,
        "vcs_url": meta.vcs_url,
        "created": meta.created,
        "modified": meta.modified,
        "sources": [source_of(format, name)],
    })
}

/// The package types of the registry's components named `name`
/// (`short_id` rows `<name>:<version>`).
pub fn formats_named(name: &str, rows: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (short, ty) in rows {
        let ok = short
            .strip_prefix(name)
            .and_then(|r| r.strip_prefix(':'))
            .is_some_and(|v| !v.is_empty() && !v.contains(':'));
        if ok && !out.contains(ty) {
            out.push(ty.clone());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Upstream
// ---------------------------------------------------------------------------

fn upstream(var: &str, default: &str) -> String {
    std::env::var(var)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
        .trim_end_matches('/')
        .to_string()
}

async fn get_json(feeds: &Feeds, url: String) -> Option<Value> {
    let r = feeds.http.get(url).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json::<Value>().await.ok()
}

/// The upstream metadata of package `name` of type `format`, if found.
async fn package_meta(feeds: &Feeds, format: &str, name: &str) -> Option<PackageMeta> {
    match format {
        "npm" => {
            let base = upstream("COMPAT_XR_NPM_REGISTRY", "https://registry.npmjs.org");
            let enc = name.replace('/', "%2F");
            get_json(feeds, format!("{base}/{enc}"))
                .await
                .map(|d| npm_meta(&d))
        }
        "pypi" => {
            let base = upstream("COMPAT_XR_PYPI_URL", "https://pypi.org");
            get_json(feeds, format!("{base}/pypi/{name}/json"))
                .await
                .map(|d| pypi_meta(&d))
        }
        _ => None,
    }
}

/// The CVEs OSV lists for a component it knows.
async fn osv_cves(feeds: &Feeds, scheme: &str, name: &str, version: &str) -> Option<Vec<String>> {
    let eco = findings::osv_ecosystem(scheme_format(scheme))?;
    if feeds.osv.is_empty() {
        return None;
    }
    let q = json!({"version": version, "package": {"name": name, "ecosystem": eco}});
    let r = feeds
        .http
        .post(format!("{}/v1/query", feeds.osv))
        .json(&q)
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    osv_query_cves(&r.json::<Value>().await.ok()?)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// The CVEs of a component the registry has seen, `None` when unseen.
async fn known_cves(state: &SharedState, id: &str) -> Result<Option<Vec<String>>, XrayError> {
    let seen: bool = arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_xr_components WHERE component_id = $1) \
         OR EXISTS (SELECT 1 FROM compat_xr_findings WHERE component_id = $1)",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(internal)?;
    if !seen {
        return Ok(None);
    }
    let rows: Vec<(String, Vec<String>)> = arsenal_store::query_as(
        "SELECT DISTINCT i.issue_key, i.aliases FROM compat_xr_findings f \
         JOIN compat_xr_issues i ON i.issue_id = f.issue_id WHERE f.component_id = $1",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await
    .map_err(internal)?;
    let ids = rows
        .iter()
        .flat_map(|(k, a)| std::iter::once(k.as_str()).chain(a.iter().map(String::as_str)));
    Ok(Some(cves_of(ids)))
}

async fn search_cves_by_components(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    body: Bytes,
) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Json)?;
        let mut out = Vec::new();
        for id in strings(&body, "components_id") {
            let mut cves = known_cves(&state, &id).await?;
            if cves.is_none() {
                if let Some((scheme, name, version)) = split_component(&id) {
                    cves = osv_cves(findings::shared_feeds(), scheme, name, version).await;
                }
            }
            out.push(cves_entry(&id, cves));
        }
        Ok::<_, XrayError>(Json(Value::Array(out)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn search_by_cves(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    body: Bytes,
) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Json)?;
        let cves = strings(&body, "cves");
        if let Some(bad) = cves.iter().find(|c| !is_cve(c)) {
            return Err(XrayError::new(
                StatusCode::BAD_REQUEST,
                format!("Invalid CVE id: {bad}"),
            ));
        }
        let mut out = Vec::new();
        for cve in cves {
            let ids: Vec<String> = arsenal_store::query_scalar(
                "SELECT DISTINCT c.component_id FROM ( \
                   SELECT component_id, issue_id FROM compat_xr_findings \
                   UNION ALL SELECT component_id, issue_id FROM compat_xr_component_issues \
                 ) c JOIN compat_xr_issues i ON i.issue_id = c.issue_id \
                 WHERE i.issue_key = $1 OR $1 = ANY(i.aliases) ORDER BY 1",
            )
            .bind(&cve)
            .fetch_all(&state.db)
            .await
            .map_err(internal)?;
            let comps: Vec<Value> = ids.iter().filter_map(|i| cve_component(i)).collect();
            out.push(json!({ "cve_details": cve, "components": comps }));
        }
        Ok(Json(Value::Array(out)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn component_by_name(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    Path(name): Path<String>,
) -> Response {
    let run = async {
        let rows: Vec<(String, String)> = arsenal_store::query_as(
            "SELECT DISTINCT short_id, pkg_type FROM compat_xr_components \
             WHERE left(short_id, length($1) + 1) = $1 || ':' LIMIT 200",
        )
        .bind(&name)
        .fetch_all(&state.db)
        .await
        .map_err(internal)?;
        let known = formats_named(&name, &rows);
        let feeds = findings::shared_feeds();
        let candidates: Vec<String> = if known.is_empty() {
            vec!["npm".into(), "pypi".into()]
        } else {
            known.clone()
        };
        for format in &candidates {
            if let Some(meta) = package_meta(feeds, format, &name).await {
                return Ok(Json(component_doc(&name, format, &meta)).into_response());
            }
        }
        match known.first() {
            Some(format) => {
                Ok(Json(component_doc(&name, format, &PackageMeta::default())).into_response())
            }
            None => Err(XrayError::new(
                StatusCode::NOT_FOUND,
                format!("component name {name} not found"),
            )),
        }
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_ids_split_at_the_last_colon() {
        assert_eq!(
            split_component("npm://lodash:4.17.15"),
            Some(("npm", "lodash", "4.17.15"))
        );
        assert_eq!(
            split_component("gav://org.a:b:1.0"),
            Some(("gav", "org.a:b", "1.0"))
        );
        assert_eq!(split_component("npm://@s/x:1"), Some(("npm", "@s/x", "1")));
        assert_eq!(split_component("lodash:4.17.15"), None);
        assert_eq!(split_component("npm://lodash"), None);
        assert_eq!(split_component("npm://lodash:"), None);
    }

    #[test]
    fn cve_ids_are_checked() {
        assert!(is_cve("CVE-2020-8203"));
        assert!(is_cve("CVE-2021-1234567"));
        assert!(!is_cve("CVE-20-8203"));
        assert!(!is_cve("CVE-2020-12"));
        assert!(!is_cve("GHSA-p6mc-m468-83gw"));
        assert!(!is_cve("CVE-2020-8203-x"));
        assert_eq!(
            cves_of(["GHSA-x", "CVE-2020-8203", "CVE-2019-10744", "CVE-2020-8203"]),
            vec!["CVE-2019-10744", "CVE-2020-8203"]
        );
    }

    #[test]
    fn unknown_components_carry_an_inline_error() {
        assert_eq!(
            cves_entry("npm://x:1", None),
            json!({"component": "npm://x:1", "error": NO_COMPONENT, "cves": []})
        );
        assert_eq!(
            cves_entry("npm://lodash:4.17.15", Some(vec!["CVE-2020-8203".into()])),
            json!({"component": "npm://lodash:4.17.15", "cves": ["CVE-2020-8203"]})
        );
    }

    #[test]
    fn cve_components_name_the_version_and_type() {
        assert_eq!(
            cve_component("npm://lodash:4.17.15").unwrap(),
            json!({
                "name": "lodash",
                "package_type": "Npm",
                "version": "4.17.15",
                "link": "https://www.npmjs.com/package/lodash/v/4.17.15",
            })
        );
        let m = cve_component("gav://org.a:b:1.0").unwrap();
        assert_eq!(m["package_type"], "Maven");
        assert_eq!(
            m["link"],
            "https://central.sonatype.com/artifact/org.a/b/1.0"
        );
        assert_eq!(
            cve_component("pypi://urllib3:1.24.1").unwrap()["package_type"],
            "Pypi"
        );
        assert!(cve_component("nonsense").is_none());
    }

    #[test]
    fn osv_answers_give_cves_or_unknown() {
        let body = json!({"vulns": [
            {"id": "GHSA-p6mc-m468-83gw", "aliases": ["CVE-2020-8203"]},
            {"id": "CVE-2019-10744"},
        ]});
        assert_eq!(
            osv_query_cves(&body),
            Some(vec!["CVE-2019-10744".into(), "CVE-2020-8203".into()])
        );
        assert_eq!(osv_query_cves(&json!({})), None);
        assert_eq!(osv_query_cves(&json!({"vulns": []})), None);
        assert_eq!(
            osv_query_cves(&json!({"vulns": [{"id": "GHSA-x"}]})),
            Some(vec![])
        );
    }

    #[test]
    fn npm_packuments_describe_the_package() {
        let doc = json!({
            "name": "lodash",
            "description": "Lodash modular utilities.",
            "homepage": "https://lodash.com/",
            "repository": {"type": "git", "url": "git+https://github.com/lodash/lodash.git"},
            "time": {"created": "2012-04-23T16:37:11.912Z", "modified": "2024-01-01T00:00:00.000Z"},
        });
        let m = npm_meta(&doc);
        assert_eq!(m.vcs_url, "https://github.com/lodash/lodash.git");
        assert_eq!(m.created, "2012-04-23T16:37:11.912Z");
        let d = component_doc("lodash", "npm", &m);
        assert_eq!(d["component"], "lodash");
        assert_eq!(d["package_type"], "Npm");
        assert_eq!(d["website_url"], "https://lodash.com/");
        assert_eq!(
            d["sources"],
            json!([{"name": "npm", "url": "https://www.npmjs.com/package/lodash"}])
        );
        assert_eq!(
            npm_meta(&json!({"repository": "github:a/b"})).vcs_url,
            "github:a/b"
        );
        assert_eq!(npm_meta(&json!({})), PackageMeta::default());
    }

    #[test]
    fn pypi_documents_describe_the_project() {
        let doc = json!({
            "info": {"summary": "HTTP", "home_page": "",
                     "project_urls": {"Homepage": "https://u.io", "Source": "https://github.com/u/u"}},
            "releases": {
                "1.0": [{"upload_time_iso_8601": "2019-01-02T00:00:00Z"}],
                "0.1": [{"upload_time_iso_8601": "2010-05-06T00:00:00Z"}],
                "2.0": [],
            },
        });
        let m = pypi_meta(&doc);
        assert_eq!(m.description, "HTTP");
        assert_eq!(m.website_url, "https://u.io");
        assert_eq!(m.vcs_url, "https://github.com/u/u");
        assert_eq!(m.created, "2010-05-06T00:00:00Z");
        assert_eq!(m.modified, "2019-01-02T00:00:00Z");
        assert_eq!(source_of("pypi", "u")["name"], "PyPI");
        assert_eq!(
            source_of("maven", "g:a")["url"],
            "https://central.sonatype.com/artifact/g/a"
        );
        assert_eq!(source_of("go", "x")["url"], "");
    }

    #[test]
    fn names_match_whole_components_only() {
        let rows = vec![
            ("lodash:4.17.15".to_string(), "npm".to_string()),
            ("lodash:4.17.21".to_string(), "npm".to_string()),
            ("lodash.merge:4.6.0".to_string(), "npm".to_string()),
            ("org.a:b:1".to_string(), "maven".to_string()),
        ];
        assert_eq!(formats_named("lodash", &rows), vec!["npm"]);
        assert_eq!(formats_named("org.a:b", &rows), vec!["maven"]);
        assert!(formats_named("org.a", &rows).is_empty());
        assert_eq!(scheme_format("gav"), "maven");
        assert_eq!(scheme_format("npm"), "npm");
    }
}
