//! The SBOM store search (plan task 7.2; REQ-XRAY-DATA-097, 098, 099, 119,
//! 120, 129).
//!
//! - `GET /xray/api/v2/search/impactedResources` lists the scanned artifacts
//!   of indexed repositories that contain a package (`name` with optional
//!   `type`/`version`/`namespace`/`ecosystem`) or are hit by a vulnerability
//!   (`vulnerability=<CVE or XRAY id>`). Without a search parameter it answers
//!   the original's `400 missing search params; ...` text.
//! - `GET /xray/api/v2/search/pkgs`, `pkgVersions` and `counters/pkgs` (GET
//!   and POST) count the packages of one `type` over the same artifacts.
//! - `componentsByVulnerability` and `vulnerabilitiesByAgg` take an aggregate
//!   `type` (build, releaseBundle, releaseBundleV2, appVersion). No aggregate
//!   SBOM is kept, so a valid query answers the original's empty forms (`{}`
//!   and `[]`).
//! - `GET /xray/api/v2/saasbom[/services[/count]]`: the resource is selected
//!   with `resource=` (case-insensitive); no SaaS services are collected, so
//!   every valid query answers `{"services":[]}`.
//!
//! The SBOM service is always on here: REQ-XRAY-DATA-129's `403` switch is
//! not modelled, and the `sbom` entitlement gates nothing (as observed).
//! Everything reads `compat_xr_components`, `compat_xr_findings` and the
//! issue registry; nothing is written.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::{readable_repos_named, CompatUser};
use crate::compat::error::XrayError;
use crate::compat::scan::findings::{osv_ecosystem, pypi_name, scheme_of};
use crate::compat::xray::components::{scheme_format, split_component};
use crate::compat::xray::summary::internal;

/// The `400` of an impact search without any search parameter.
pub const MISSING_SEARCH: &str = "missing search params; use \"q\" with DSL query syntax, or one \
     of: vulnerability; name (+optional type/version/namespace/ecosystem); service_name \
     (+optional provider_name)";

/// The aggregate types of `vulnerabilitiesByAgg` and `componentsByVulnerability`.
pub const AGG_TYPES: [&str; 4] = ["build", "releaseBundle", "releaseBundleV2", "appVersion"];

/// The resource types of `saasbom`, as its `resource` parameter spells them.
pub const SAASBOM_TYPES: [&str; 5] = [
    "artifact",
    "build",
    "releasebundle",
    "releasebundlev2",
    "appversion",
];

type Params = HashMap<String, String>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/xray/api/v2/search/impactedResources",
            get(impacted_resources),
        )
        .route("/xray/api/v2/search/pkgs", get(pkgs))
        .route("/xray/api/v2/search/pkgVersions", get(pkg_versions))
        .route(
            "/xray/api/v2/search/counters/pkgs",
            get(pkg_counters).post(pkg_counters),
        )
        .route(
            "/xray/api/v2/search/componentsByVulnerability",
            get(components_by_vulnerability),
        )
        .route(
            "/xray/api/v2/search/vulnerabilitiesByAgg",
            get(vulnerabilities_by_agg),
        )
        .route("/xray/api/v2/saasbom", get(saasbom))
        .route("/xray/api/v2/saasbom/services", get(saasbom_services))
        .route("/xray/api/v2/saasbom/services/count", get(saasbom_services))
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// A non-empty, trimmed query parameter.
fn param<'a>(q: &'a Params, key: &str) -> Option<&'a str> {
    q.get(key).map(|s| s.trim()).filter(|s| !s.is_empty())
}

fn bad(message: impl Into<String>) -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, message)
}

/// The first of `names` the query lacks, as `missing param: <name>`.
pub fn require(q: &Params, names: &[&str]) -> Result<(), String> {
    match names.iter().find(|n| param(q, n).is_none()) {
        Some(n) => Err(format!("missing param: {n}")),
        None => Ok(()),
    }
}

/// An aggregate `type` (case-sensitive, as the original compares it).
pub fn agg_type(t: &str) -> Result<(), String> {
    if AGG_TYPES.contains(&t) {
        Ok(())
    } else {
        Err(format!(
            "invalid type: {t}. Valid types: {}",
            AGG_TYPES.join(", ")
        ))
    }
}

/// The `saasbom` resource selection: a known `resource` (any case) with
/// `repo`, `name` and `version`. `type` is not read.
pub fn saasbom_resource(q: &Params) -> Result<String, String> {
    let raw = q.get("resource").map(|s| s.trim()).unwrap_or("");
    let resource = raw.to_ascii_lowercase();
    if !SAASBOM_TYPES.contains(&resource.as_str()) {
        return Err(format!(
            "resource type '{raw}' not supported. Valid types: {}",
            SAASBOM_TYPES.join(", ")
        ));
    }
    if require(q, &["repo", "name", "version"]).is_err() {
        return Err(format!(
            "repo, name and version are required for {resource} resource type"
        ));
    }
    Ok(resource)
}

/// The Xray scheme of a package `type` (`maven` → `gav`); the scheme itself
/// is accepted too.
pub fn scheme_of_type(t: &str) -> String {
    let t = t.to_ascii_lowercase();
    match scheme_of(&t).0 {
        "generic" if t != "generic" => t,
        s => s.to_owned(),
    }
}

/// A package of the SBOM store, as the search answers name it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pkg {
    pub pkg_type: String,
    pub namespace: String,
    pub name: String,
    pub version: String,
}

impl Pkg {
    /// The package of a component id (`npm://@s/x:1`, `gav://g:a:v`).
    pub fn of(component_id: &str) -> Option<Pkg> {
        let (scheme, full, version) = split_component(component_id)?;
        let (namespace, name) = match scheme {
            "gav" => full.split_once(':').unwrap_or(("", full)),
            "npm" if full.starts_with('@') => full.split_once('/').unwrap_or(("", full)),
            _ => ("", full),
        };
        Some(Pkg {
            pkg_type: scheme_format(scheme).to_owned(),
            namespace: namespace.to_owned(),
            name: name.to_owned(),
            version: version.to_owned(),
        })
    }

    pub fn json(&self) -> Value {
        json!({
            "type": self.pkg_type,
            "name": self.name,
            "namespace": self.namespace,
            "version": self.version,
            "ecosystem": osv_ecosystem(&self.pkg_type).unwrap_or(&self.pkg_type),
        })
    }

    /// The same package without its version.
    pub fn unversioned(&self) -> Pkg {
        Pkg {
            version: String::new(),
            ..self.clone()
        }
    }
}

/// A package filter of the impact search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkgFilter {
    pub scheme: Option<String>,
    pub namespace: Option<String>,
    pub name: String,
    pub version: Option<String>,
    pub ecosystem: Option<String>,
}

impl PkgFilter {
    pub fn from_query(q: &Params) -> Option<PkgFilter> {
        Some(PkgFilter {
            scheme: param(q, "type").map(scheme_of_type),
            namespace: param(q, "namespace").map(str::to_owned),
            name: param(q, "name")?.to_owned(),
            version: param(q, "version").map(str::to_owned),
            ecosystem: param(q, "ecosystem").map(str::to_owned),
        })
    }

    /// Whether the component `id` is this package.
    pub fn matches(&self, id: &str) -> bool {
        let (Some((scheme, _, _)), Some(p)) = (split_component(id), Pkg::of(id)) else {
            return false;
        };
        let same_name = if scheme == "pypi" {
            pypi_name(&p.name) == pypi_name(&self.name)
        } else {
            p.name == self.name
        };
        same_name
            && self.scheme.as_deref().is_none_or(|s| s == scheme)
            && self.version.as_deref().is_none_or(|v| v == p.version)
            && self
                .namespace
                .as_deref()
                .is_none_or(|n| n.trim_start_matches('@') == p.namespace.trim_start_matches('@'))
            && self.ecosystem.as_deref().is_none_or(|e| {
                osv_ecosystem(&p.pkg_type).is_some_and(|x| x.eq_ignore_ascii_case(e))
                    || p.pkg_type.eq_ignore_ascii_case(e)
            })
    }
}

/// What an impact search looks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Search {
    Vulnerability(String),
    Package(PkgFilter),
    Service,
    Dsl,
}

impl Search {
    pub fn from_query(q: &Params) -> Result<Search, &'static str> {
        if let Some(v) = param(q, "vulnerability") {
            return Ok(Search::Vulnerability(v.to_owned()));
        }
        if let Some(f) = PkgFilter::from_query(q) {
            return Ok(Search::Package(f));
        }
        if param(q, "service_name").is_some() {
            return Ok(Search::Service);
        }
        if param(q, "q").is_some() {
            return Ok(Search::Dsl);
        }
        Err(MISSING_SEARCH)
    }

    pub fn result_type(&self) -> &'static str {
        match self {
            Search::Vulnerability(_) => "vulnerability",
            Search::Service => "service",
            Search::Package(_) | Search::Dsl => "package",
        }
    }
}

/// One artifact row behind the impact search.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct ImpactRow {
    pub repo: String,
    pub path: String,
    pub root_id: Option<String>,
    pub component_id: String,
    pub scan_date: Option<DateTime<Utc>>,
}

/// `(directory, file name)` of an artifact path, the directory as
/// `/dir/` (`/` at the repository root).
pub fn split_path(path: &str) -> (String, String) {
    let p = path.trim_matches('/');
    match p.rsplit_once('/') {
        Some((dir, file)) => (format!("/{dir}/"), file.to_owned()),
        None => ("/".to_owned(), p.to_owned()),
    }
}

/// The wire row of an impacted artifact.
pub fn impact_doc(r: &ImpactRow) -> Value {
    let (dir, file) = split_path(&r.path);
    let root = r.root_id.clone().unwrap_or_default();
    let pkg_json = |id: &str| Pkg::of(id).map(|p| p.json()).unwrap_or_else(|| json!({}));
    json!({
        "type": "Artifact",
        "name": file,
        "path": dir,
        "repo": r.repo,
        "artifact_name": file,
        "artifact_pkg_version": pkg_json(&root),
        "artifact_component_id": root,
        "scan_date": r.scan_date.map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true)),
        "impacted_pkg_version": pkg_json(&r.component_id),
        "impacted_component_id": r.component_id,
    })
}

/// The `pkgs`/`pkgVersions` answers over `(component id, artifact count,
/// has vulnerabilities)` rows: per package (`versioned` false, versions
/// folded) or per package version. Sorted by package.
pub fn group(rows: &[(String, i64, bool)], versioned: bool) -> Vec<(Pkg, i64, bool)> {
    let mut out: BTreeMap<Pkg, (i64, bool)> = BTreeMap::new();
    for (id, count, vulns) in rows {
        let Some(p) = Pkg::of(id) else { continue };
        let key = if versioned { p } else { p.unversioned() };
        let e = out.entry(key).or_default();
        e.0 += count;
        e.1 |= vulns;
    }
    out.into_iter().map(|(p, (c, v))| (p, c, v)).collect()
}

/// The `counters/pkgs` answer.
pub fn counters_doc(groups: &[(Pkg, i64, bool)]) -> Value {
    json!({
        "pkgs": groups.len(),
        "pkgs_with_vulns": groups.iter().filter(|g| g.2).count(),
    })
}

// ---------------------------------------------------------------------------
// Store reads
// ---------------------------------------------------------------------------

/// Components of live artifacts in indexed repositories, with the
/// artifact's root component and scan date.
macro_rules! impact_select {
    () => {
        "SELECT r.key AS repo, a.path, \
     (SELECT component_id FROM compat_xr_components \
       WHERE artifact_id = a.id AND is_root ORDER BY component_id LIMIT 1) AS root_id, \
     c.component_id, COALESCE(ca.findings_at, ca.scanned_at) AS scan_date \
     FROM compat_xr_components c \
     JOIN artifacts a ON a.id = c.artifact_id AND a.is_deleted = false \
     JOIN repositories r ON r.id = a.repository_id \
     JOIN compat_repo_config cfg ON cfg.repository_id = r.id \
      AND COALESCE((cfg.config->>'xrayIndex')::boolean, false) \
     LEFT JOIN compat_xr_artifacts ca ON ca.artifact_id = a.id "
    };
}

/// `s` with the LIKE wildcards escaped.
fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub async fn impacted(
    db: &arsenal_store::StorePool,
    search: &Search,
) -> arsenal_store::Result<Vec<ImpactRow>> {
    let mut rows: Vec<ImpactRow> = match search {
        Search::Vulnerability(id) => {
            arsenal_store::query_as(concat!(
                impact_select!(),
                " WHERE EXISTS (SELECT 1 FROM compat_xr_findings f \
                   JOIN compat_xr_issues i ON i.issue_id = f.issue_id \
                   WHERE f.artifact_id = a.id AND f.component_id = c.component_id \
                     AND (i.issue_id = $1 OR i.issue_key = $1 OR $1 = ANY(i.aliases))) \
                 ORDER BY r.key, a.path, c.component_id"
            ))
            .bind(id)
            .fetch_all(db)
            .await?
        }
        Search::Package(f) => {
            // A coarse LIKE on the name, made exact by `PkgFilter::matches`.
            let pattern = format!("%{}%", like_escape(&f.name.to_ascii_lowercase()));
            let rows: Vec<ImpactRow> = arsenal_store::query_as(concat!(
                impact_select!(),
                " WHERE lower(c.component_id) LIKE $1 \
                 ORDER BY r.key, a.path, c.component_id"
            ))
            .bind(pattern)
            .fetch_all(db)
            .await?;
            rows.into_iter()
                .filter(|r| f.matches(&r.component_id))
                .collect()
        }
        Search::Service | Search::Dsl => Vec::new(),
    };
    rows.dedup_by(|a, b| a.repo == b.repo && a.path == b.path && a.component_id == b.component_id);
    Ok(rows)
}

/// The keys among `keys` that `auth` may read.
pub async fn readable_keys(
    state: &SharedState,
    auth: &AuthExtension,
    keys: impl IntoIterator<Item = String>,
) -> Result<HashSet<String>, XrayError> {
    let keys: Vec<String> = keys
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(readable_repos_named(state, Some(auth), &keys)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|(_, k)| k)
        .collect())
}

/// `rows` without those of repositories `auth` may not read.
pub async fn readable_rows(
    state: &SharedState,
    auth: &AuthExtension,
    rows: Vec<ImpactRow>,
) -> Result<Vec<ImpactRow>, XrayError> {
    let readable = readable_keys(state, auth, rows.iter().map(|r| r.repo.clone())).await?;
    Ok(keep_readable(rows, &readable))
}

fn keep_readable(rows: Vec<ImpactRow>, readable: &HashSet<String>) -> Vec<ImpactRow> {
    rows.into_iter()
        .filter(|r| readable.contains(&r.repo))
        .collect()
}

/// The keys of the indexed repositories.
async fn indexed_keys(db: &arsenal_store::StorePool) -> arsenal_store::Result<Vec<String>> {
    arsenal_store::query_scalar(
        "SELECT r.key FROM repositories r \
         JOIN compat_repo_config cfg ON cfg.repository_id = r.id \
          AND COALESCE((cfg.config->>'xrayIndex')::boolean, false)",
    )
    .fetch_all(db)
    .await
}

/// `(component id, artifact count, has vulnerabilities)` for every component
/// of scheme `scheme` in a live artifact of an indexed repository among
/// `keys`.
async fn pkg_rows(
    db: &arsenal_store::StorePool,
    scheme: &str,
    keys: &[String],
) -> arsenal_store::Result<Vec<(String, i64, bool)>> {
    arsenal_store::query_as(
        "SELECT c.component_id, count(DISTINCT a.id), \
           bool_or(EXISTS (SELECT 1 FROM compat_xr_findings f \
             WHERE f.artifact_id = a.id AND f.component_id = c.component_id)) \
         FROM compat_xr_components c \
         JOIN artifacts a ON a.id = c.artifact_id AND a.is_deleted = false \
         JOIN repositories r ON r.id = a.repository_id AND r.key = ANY($2) \
         JOIN compat_repo_config cfg ON cfg.repository_id = a.repository_id \
          AND COALESCE((cfg.config->>'xrayIndex')::boolean, false) \
         WHERE left(c.component_id, length($1) + 3) = $1 || '://' \
         GROUP BY c.component_id ORDER BY c.component_id",
    )
    .bind(scheme)
    .bind(keys)
    .fetch_all(db)
    .await
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn impacted_resources(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    Query(q): Query<Params>,
) -> Response {
    let run = async {
        let search = Search::from_query(&q).map_err(bad)?;
        let rows = impacted(&state.db, &search).await.map_err(internal)?;
        let rows = readable_rows(&state, &auth, rows).await?;
        let result: Vec<Value> = rows.iter().map(impact_doc).collect();
        Ok::<_, XrayError>(Json(json!({
            "result": result,
            "last_key": "",
            "result_type": search.result_type(),
        })))
    };
    run.await.into_response()
}

/// The package groups of the query's `type`.
async fn typed_groups(
    state: &SharedState,
    auth: &AuthExtension,
    q: &Params,
    versioned: bool,
) -> Result<Vec<(Pkg, i64, bool)>, XrayError> {
    require(q, &["type"]).map_err(bad)?;
    let scheme = scheme_of_type(param(q, "type").unwrap_or_default());
    let indexed = indexed_keys(&state.db).await.map_err(internal)?;
    let keys: Vec<String> = readable_keys(state, auth, indexed)
        .await?
        .into_iter()
        .collect();
    let rows = pkg_rows(&state.db, &scheme, &keys)
        .await
        .map_err(internal)?;
    Ok(group(&rows, versioned))
}

async fn pkgs(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    Query(q): Query<Params>,
) -> Response {
    let run = async {
        let groups = typed_groups(&state, &auth, &q, false).await?;
        let result: Vec<Value> = groups
            .iter()
            .map(|(p, c, v)| json!({"Pkg": p.json(), "ArtifactCount": c, "HasVulnerabilities": v}))
            .collect();
        Ok::<_, XrayError>(Json(json!({ "result": result, "last_key": "" })))
    };
    run.await.into_response()
}

async fn pkg_versions(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    Query(q): Query<Params>,
) -> Response {
    let run = async {
        let groups = typed_groups(&state, &auth, &q, true).await?;
        let result: Vec<Value> = groups
            .iter()
            .map(|(p, c, v)| {
                json!({"PkgVersion": p.json(), "ArtifactCount": c, "HasVulnerabilities": v})
            })
            .collect();
        Ok::<_, XrayError>(Json(json!({ "result": result, "last_key": "" })))
    };
    run.await.into_response()
}

async fn pkg_counters(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    Query(q): Query<Params>,
) -> Response {
    let run = async {
        let groups = typed_groups(&state, &auth, &q, false).await?;
        Ok::<_, XrayError>(Json(counters_doc(&groups)))
    };
    run.await.into_response()
}

/// The aggregate checks shared by the two aggregate searches.
fn aggregate(q: &Params, required: &[&str]) -> Result<(), XrayError> {
    require(q, required).map_err(bad)?;
    agg_type(param(q, "type").unwrap_or_default()).map_err(bad)
}

async fn components_by_vulnerability(
    CompatUser(_auth): CompatUser,
    Query(q): Query<Params>,
) -> Response {
    match aggregate(&q, &["type", "name", "repo", "xray_id"]) {
        Ok(()) => Json(json!({})).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn vulnerabilities_by_agg(
    CompatUser(_auth): CompatUser,
    Query(q): Query<Params>,
) -> Response {
    match aggregate(&q, &["type", "name", "repo"]) {
        Ok(()) => Json(json!([])).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn saasbom(CompatUser(_auth): CompatUser, Query(q): Query<Params>) -> Response {
    match saasbom_resource(&q) {
        Ok(_) => Json(json!({ "services": [] })).into_response(),
        Err(e) => bad(e).into_response(),
    }
}

async fn saasbom_services(CompatUser(_auth): CompatUser) -> Json<Value> {
    Json(json!({ "services": [] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_repositories_are_left_out() {
        let row = |repo: &str| ImpactRow {
            repo: repo.into(),
            path: "p/-/p-1.tgz".into(),
            root_id: None,
            component_id: "npm://p:1".into(),
            scan_date: None,
        };
        let readable: HashSet<String> = ["a".to_string()].into();
        let kept = keep_readable(vec![row("a"), row("b"), row("a")], &readable);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(|r| r.repo == "a"));
        assert!(keep_readable(vec![row("b")], &HashSet::new()).is_empty());
    }

    fn q(pairs: &[(&str, &str)]) -> Params {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn impact_search_needs_a_search_parameter() {
        assert_eq!(Search::from_query(&q(&[])), Err(MISSING_SEARCH));
        assert_eq!(
            Search::from_query(&q(&[("type", "npm")])),
            Err(MISSING_SEARCH)
        );
        assert_eq!(
            Search::from_query(&q(&[("vulnerability", "CVE-2020-8203")])),
            Ok(Search::Vulnerability("CVE-2020-8203".into()))
        );
        let s = Search::from_query(&q(&[("name", "lodash"), ("type", "npm")])).unwrap();
        assert_eq!(s.result_type(), "package");
        assert_eq!(
            Search::from_query(&q(&[("service_name", "s")])),
            Ok(Search::Service)
        );
        assert!(MISSING_SEARCH.starts_with("missing search params; use \"q\""));
        assert!(MISSING_SEARCH.ends_with("service_name (+optional provider_name)"));
    }

    #[test]
    fn package_filters_match_exactly() {
        let f = PkgFilter::from_query(&q(&[
            ("name", "lodash"),
            ("type", "npm"),
            ("version", "4.17.15"),
        ]))
        .unwrap();
        assert!(f.matches("npm://lodash:4.17.15"));
        assert!(!f.matches("npm://lodash:4.17.21"));
        assert!(!f.matches("npm://lodash.merge:4.17.15"));
        assert!(!f.matches("pypi://lodash:4.17.15"));
        let any = PkgFilter::from_query(&q(&[("name", "lodash")])).unwrap();
        assert!(any.matches("npm://lodash:1.0.0"));
        let mvn = PkgFilter::from_query(&q(&[
            ("name", "commons-text"),
            ("namespace", "org.apache.commons"),
            ("type", "maven"),
        ]))
        .unwrap();
        assert!(mvn.matches("gav://org.apache.commons:commons-text:1.9"));
        assert!(!mvn.matches("gav://other:commons-text:1.9"));
        let py = PkgFilter::from_query(&q(&[("name", "Py_Yaml"), ("ecosystem", "PyPI")])).unwrap();
        assert!(py.matches("pypi://py-yaml:6.0"));
        assert!(!py.matches("npm://py-yaml:6.0"));
    }

    #[test]
    fn packages_split_namespaces() {
        let p = Pkg::of("npm://@scope/x:1.0.0").unwrap();
        assert_eq!((p.namespace.as_str(), p.name.as_str()), ("@scope", "x"));
        let p = Pkg::of("gav://g.h:a:2").unwrap();
        assert_eq!(p.pkg_type, "maven");
        assert_eq!(p.json()["ecosystem"], "Maven");
        assert_eq!(
            Pkg::of("npm://lodash:4.17.15").unwrap().json()["ecosystem"],
            "npm"
        );
        assert!(Pkg::of("nonsense").is_none());
    }

    #[test]
    fn impact_rows_have_the_original_shape() {
        let r = ImpactRow {
            repo: "r1".into(),
            path: "lodash/-/lodash-4.17.15.tgz".into(),
            root_id: Some("npm://lodash:4.17.15".into()),
            component_id: "npm://lodash:4.17.15".into(),
            scan_date: Some(Utc::now()),
        };
        let d = impact_doc(&r);
        assert_eq!(d["type"], "Artifact");
        assert_eq!(d["name"], "lodash-4.17.15.tgz");
        assert_eq!(d["path"], "/lodash/-/");
        assert_eq!(d["artifact_component_id"], "npm://lodash:4.17.15");
        assert_eq!(d["impacted_component_id"], "npm://lodash:4.17.15");
        assert_eq!(d["impacted_pkg_version"]["name"], "lodash");
        assert_eq!(d["impacted_pkg_version"]["version"], "4.17.15");
        assert_eq!(d["impacted_pkg_version"]["type"], "npm");
        assert_eq!(split_path("top.tgz"), ("/".into(), "top.tgz".into()));
    }

    #[test]
    fn packages_group_with_and_without_versions() {
        let rows = vec![
            ("npm://lodash:4.17.15".to_string(), 2, true),
            ("npm://lodash:4.17.21".to_string(), 1, false),
            ("npm://left-pad:1.0.0".to_string(), 1, false),
        ];
        let by_pkg = group(&rows, false);
        assert_eq!(by_pkg.len(), 2);
        let lodash = by_pkg.iter().find(|g| g.0.name == "lodash").unwrap();
        assert_eq!((lodash.1, lodash.2), (3, true));
        assert_eq!(group(&rows, true).len(), 3);
        assert_eq!(
            counters_doc(&by_pkg),
            json!({"pkgs": 2, "pkgs_with_vulns": 1})
        );
    }

    #[test]
    fn missing_params_are_named_in_order() {
        assert_eq!(
            require(&q(&[]), &["type", "name"]),
            Err("missing param: type".into())
        );
        assert_eq!(
            require(
                &q(&[("type", "build"), ("name", "n"), ("repo", "r")]),
                &["type", "name", "repo", "xray_id"]
            ),
            Err("missing param: xray_id".into())
        );
        assert!(require(&q(&[("type", "npm")]), &["type"]).is_ok());
    }

    #[test]
    fn aggregate_types_are_case_sensitive() {
        for t in AGG_TYPES {
            assert!(agg_type(t).is_ok());
        }
        assert_eq!(
            agg_type("Artifact").unwrap_err(),
            "invalid type: Artifact. Valid types: build, releaseBundle, releaseBundleV2, appVersion"
        );
        assert!(agg_type("npm")
            .unwrap_err()
            .starts_with("invalid type: npm."));
    }

    #[test]
    fn saasbom_selects_with_resource() {
        let coords = [("repo", "r"), ("name", "n"), ("version", "1")];
        for r in [
            "build",
            "Build",
            "ARTIFACT",
            "releasebundlev2",
            "appversion",
        ] {
            let mut p = q(&coords);
            p.insert("resource".into(), r.into());
            assert_eq!(saasbom_resource(&p).unwrap(), r.to_ascii_lowercase());
        }
        assert_eq!(
            saasbom_resource(&q(&[])).unwrap_err(),
            "resource type '' not supported. Valid types: artifact, build, releasebundle, \
             releasebundlev2, appversion"
        );
        let mut typed = q(&coords);
        typed.insert("type".into(), "Build".into());
        assert!(saasbom_resource(&typed)
            .unwrap_err()
            .starts_with("resource type '' not supported"));
        assert_eq!(
            saasbom_resource(&q(&[("resource", "build")])).unwrap_err(),
            "repo, name and version are required for build resource type"
        );
        assert!(saasbom_resource(&q(&[("resource", "appversion")]))
            .unwrap_err()
            .starts_with("repo, name and version are required for appversion"));
        let mut foo = q(&coords);
        foo.insert("resource".into(), "foo".into());
        assert!(saasbom_resource(&foo)
            .unwrap_err()
            .starts_with("resource type 'foo' not supported. Valid types: artifact"));
    }

    #[test]
    fn package_types_map_to_schemes() {
        assert_eq!(scheme_of_type("npm"), "npm");
        assert_eq!(scheme_of_type("Maven"), "gav");
        assert_eq!(scheme_of_type("gav"), "gav");
        assert_eq!(scheme_of_type("pypi"), "pypi");
        assert_eq!(scheme_of_type("generic"), "generic");
        assert_eq!(like_escape("a_b%"), "a\\_b\\%");
    }
}
