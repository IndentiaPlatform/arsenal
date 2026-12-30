//! Artifact summaries (plan task 3.2; REQ-SCAN-020, 021, 022,
//! REQ-XRAY-DATA-020, 074).
//!
//! `POST /xray/api/v1/summary/artifact` and its `v2` twin take
//! `{"paths":["default/<repo>/<path>"...]}` and/or `{"checksums":["<sha256>"...]}`
//! and answer `{"artifacts":[{"general","issues","licenses","operational_risks"}]}`.
//! A path or checksum that names no scanned artifact the caller can read is
//! left out and listed in `errors[]`; a body that is not a JSON object gives
//! `415 Failed to parse json.`.
//!
//! Issues not read from the advisory feeds yet are enriched before they are
//! shown (bounded by [`ENRICH_BUDGET`]), so a fresh scan already shows its
//! CVSS scores and CWEs.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::SecondsFormat;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::{readable_repos_named, CompatUser};
use crate::compat::error::XrayError;
use crate::compat::scan::cache;
use crate::compat::scan::inventory::image;
use crate::compat::scan::view::{self, ComponentView, IssueView};
use crate::compat::scan::{cvss, findings, state};
use crate::compat::xray::binmgr::BIN_MGR_ID;
use crate::compat::xray::scan_status::split_repo_path;
use crate::compat::xray::wire::{parse_object, BodyError};

/// The `errors[]` text of an unknown, unreadable or unscanned artifact.
pub const NOT_INDEXED: &str = "Artifact doesn't exist or not indexed/cached in Xray";

/// How long a summary waits for the advisory feeds.
pub const ENRICH_BUDGET: Duration = Duration::from_secs(15);

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/summary/artifact", post(summary))
        .route("/xray/api/v2/summary/artifact", post(summary))
}

pub(crate) fn internal(e: impl std::fmt::Display) -> XrayError {
    tracing::warn!(error = %e, "compat xray summary failed");
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

// ---------------------------------------------------------------------------
// Pure shapers
// ---------------------------------------------------------------------------

/// The strings of array field `key` (non-strings and blanks skipped).
pub fn strings(body: &Map<String, Value>, key: &str) -> Vec<String> {
    body.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// `<repo>`/`<path>` of a summary path, with or without the leading
/// `default/` binary-manager id.
pub fn split_summary_path(p: &str) -> Option<(&str, &str)> {
    let p = p.trim_start_matches('/');
    let rest = p
        .strip_prefix(BIN_MGR_ID)
        .and_then(|r| r.strip_prefix('/'))
        .unwrap_or(p);
    split_repo_path(rest)
}

/// The capitalised package type Xray shows (`npm` → `Npm`).
pub fn pkg_type_wire(format: &str) -> String {
    match format.to_ascii_lowercase().as_str() {
        "npm" | "yarn" | "pnpm" | "bower" => "Npm".into(),
        "maven" | "gradle" | "sbt" => "Maven".into(),
        "pypi" | "poetry" => "Pypi".into(),
        "docker" | "oci" | "podman" => "Docker".into(),
        "huggingface" | "mlmodel" => "Model".into(),
        "" | "generic" => "Generic".into(),
        other => {
            let mut c = other.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect(),
                None => "Generic".into(),
            }
        }
    }
}

/// The package type of an artifact: its repository's, unless its root
/// component says otherwise (a model file in a generic repository is a
/// `Model`, plan task 8.2).
pub fn artifact_pkg_type(format: &str, components: &[ComponentView]) -> String {
    match components.iter().find(|c| c.is_root) {
        Some(c) if c.pkg_type == crate::compat::scan::inventory::model::PKG_TYPE => {
            pkg_type_wire(&c.pkg_type)
        }
        _ => pkg_type_wire(format),
    }
}

/// The full name of a licence key: a few well-known names, else the
/// catalogue's (task 3.4), else the key.
pub fn license_full_name(key: &str) -> String {
    match key {
        "MIT" => "The MIT License",
        "Apache-2.0" => "The Apache Software License, Version 2.0",
        "Apache-1.1" => "The Apache Software License, Version 1.1",
        "ISC" => "ISC License",
        "BSD-2-Clause" => "BSD 2-Clause \"Simplified\" License",
        "BSD-3-Clause" => "BSD 3-Clause \"New\" or \"Revised\" License",
        "0BSD" => "BSD Zero Clause License",
        "MPL-1.1" => "Mozilla Public License 1.1",
        "MPL-2.0" => "Mozilla Public License 2.0",
        "EPL-1.0" => "Eclipse Public License 1.0",
        "EPL-2.0" => "Eclipse Public License 2.0",
        "LGPL-2.1" => "GNU Lesser General Public License v2.1",
        "LGPL-3.0" => "GNU Lesser General Public License v3.0",
        "GPL-2.0" => "GNU General Public License v2.0",
        "GPL-3.0" => "GNU General Public License v3.0",
        "AGPL-3.0" => "GNU Affero General Public License v3.0",
        "CC0-1.0" => "Creative Commons Zero v1.0 Universal",
        "Unlicense" => "The Unlicense",
        "PSF-2.0" => "Python Software Foundation License 2.0",
        findings::UNKNOWN_LICENSE => "Unknown license",
        other => crate::compat::xray::licenses::full_name(other).unwrap_or(other),
    }
    .to_string()
}

/// The `more_info_url` list of a licence key (none for `Unknown`).
pub fn license_urls(key: &str) -> Vec<String> {
    if key == findings::UNKNOWN_LICENSE {
        return Vec::new();
    }
    vec![
        format!("https://spdx.org/licenses/{key}.html"),
        format!("https://opensource.org/licenses/{key}"),
    ]
}

/// The `licenses[]` of an artifact: one entry per licence key with the
/// components carrying it.
pub fn licenses_doc(components: &[ComponentView]) -> Vec<Value> {
    let mut by_key: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for c in components {
        for l in &c.licenses {
            let list = by_key.entry(l.as_str()).or_default();
            if !list.contains(&c.component_id.as_str()) {
                list.push(&c.component_id);
            }
        }
    }
    by_key
        .into_iter()
        .map(|(key, comps)| {
            json!({
                "name": key,
                "full_name": license_full_name(key),
                "more_info_url": license_urls(key),
                "components": comps,
            })
        })
        .collect()
}

/// The `cves[]` entries of an issue.
pub fn cves_doc(issue: &IssueView) -> Vec<Value> {
    issue
        .cves()
        .into_iter()
        .map(|cve| {
            let mut m = Map::new();
            m.insert("cve".into(), json!(cve));
            m.insert("cwe".into(), json!(issue.cwe));
            if let Some(v) = &issue.cvss_v2_vector {
                let v = cvss::v2_vector(v);
                m.insert("cvss_v2".into(), json!(cvss::wire(issue.cvss_v2_score, &v)));
            }
            if let Some(v) = &issue.cvss_v3_vector {
                m.insert("cvss_v3".into(), json!(cvss::wire(issue.cvss_v3_score, v)));
            }
            if let Some(v) = &issue.cvss_v4_vector {
                m.insert("cvss_v4".into(), json!(v));
            }
            Value::Object(m)
        })
        .collect()
}

/// The impact paths of an issue: the artifact itself for its root
/// component, `<artifact>/<component>` for a dependency, and
/// `<artifact>/<path in the archive>` for a package inside an archive.
pub fn impact_paths(
    issue: &IssueView,
    artifact_path: &str,
    components: &[ComponentView],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // A layer of an image sits beside its manifest file, in the tag folder.
    let folder = artifact_path
        .rsplit_once('/')
        .map_or(artifact_path, |(d, _)| d);
    for id in &issue.components {
        let p = match components.iter().find(|c| &c.component_id == id) {
            Some(c) if !c.is_root => match c.path.as_deref() {
                Some(p) if image::physical_path(&c.pkg_type, p).is_some() => {
                    format!("{folder}/{p}")
                }
                p => format!("{artifact_path}/{}", p.unwrap_or(&c.short_id)),
            },
            _ => artifact_path.to_string(),
        };
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if out.is_empty() {
        out.push(artifact_path.to_string());
    }
    out
}

/// The `component_physical_paths` of an issue: the files in an image's
/// layers its components were read from (empty outside images).
pub fn physical_paths(issue: &IssueView, components: &[ComponentView]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in components
        .iter()
        .filter(|c| issue.components.contains(&c.component_id))
    {
        if let Some(p) = c
            .path
            .as_deref()
            .and_then(|p| image::physical_path(&c.pkg_type, p))
        {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// One `issues[]` entry.
pub fn issue_doc(issue: &IssueView, artifact_path: &str, components: &[ComponentView]) -> Value {
    let created = issue
        .published
        .unwrap_or(issue.created_at)
        .to_rfc3339_opts(SecondsFormat::Secs, true);
    let summary = if issue.summary.is_empty() {
        issue.issue_key.clone()
    } else {
        issue.summary.clone()
    };
    let mut doc = json!({
        "issue_id": issue.issue_id,
        "summary": summary,
        "description": issue.description,
        "issue_type": issue.issue_type,
        "severity": issue.severity,
        "provider": issue.provider,
        "cves": cves_doc(issue),
        "created": created,
        "impact_path": impact_paths(issue, artifact_path, components),
    });
    let physical = physical_paths(issue, components);
    if !physical.is_empty() {
        doc["component_physical_paths"] = json!(physical);
    }
    doc
}

/// The `general` block.
pub fn general_doc(
    artifact_path: &str,
    format: &str,
    sha256: &str,
    components: &[ComponentView],
) -> Value {
    let name = artifact_path.rsplit('/').next().unwrap_or(artifact_path);
    let component_id = components
        .iter()
        .find(|c| c.is_root)
        .map(|c| c.short_id.clone())
        .unwrap_or_default();
    json!({
        "name": name,
        "component_id": component_id,
        "pkg_type": artifact_pkg_type(format, components),
        "path": artifact_path,
        "sha256": sha256,
    })
}

/// One `artifacts[]` entry.
pub fn artifact_doc(
    artifact_path: &str,
    format: &str,
    sha256: &str,
    issues: &[IssueView],
    components: &[ComponentView],
) -> Value {
    json!({
        "general": general_doc(artifact_path, format, sha256, components),
        "issues": issues.iter().map(|i| issue_doc(i, artifact_path, components)).collect::<Vec<_>>(),
        "licenses": licenses_doc(components),
        "operational_risks": [],
    })
}

/// One `errors[]` entry.
pub fn error_doc(identifier: &str) -> Value {
    json!({ "identifier": identifier, "error": NOT_INDEXED })
}

/// The whole answer: `errors` only when there are any.
pub fn summary_doc(artifacts: Vec<Value>, errors: Vec<Value>) -> Value {
    let mut m = Map::new();
    m.insert("artifacts".into(), Value::Array(artifacts));
    if !errors.is_empty() {
        m.insert("errors".into(), Value::Array(errors));
    }
    Value::Object(m)
}

// ---------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------

/// The artifact row a summary reads.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct Located {
    pub id: Uuid,
    pub repo_key: String,
    pub path: String,
    pub sha256: String,
    pub format: String,
}

impl Located {
    /// `default/<repo>/<path>`.
    pub fn wire_path(&self) -> String {
        format!("{BIN_MGR_ID}/{}", self.repo_path())
    }

    /// `<repo>/<path>`, a container image manifest under its Xray name
    /// (`<image>/<tag>/manifest.json`).
    pub fn repo_path(&self) -> String {
        format!("{}/{}", self.repo_key, image::wire_path(&self.path, None))
    }
}

macro_rules! locate_sql {
    ($tail:literal) => {
        concat!(
            "SELECT a.id, r.key AS repo_key, a.path, \
             COALESCE(a.checksum_sha256::text, '') AS sha256, r.format::text AS format \
             FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
             WHERE a.is_deleted = false ",
            $tail
        )
    };
}

/// Whether the caller can read `a` and its SCA scan is done; its findings
/// are derived when it is.
pub async fn scanned(
    state: &SharedState,
    auth: &AuthExtension,
    a: &Located,
) -> Result<bool, XrayError> {
    let readable = readable_repos_named(state, Some(auth), std::slice::from_ref(&a.repo_key))
        .await
        .map_err(internal)?;
    if readable.is_empty() {
        return Ok(false);
    }
    let Ok(target) = state::resolve(&state.db, &a.repo_key, &a.path)
        .await
        .map_err(internal)?
    else {
        return Ok(false);
    };
    let runs = state::latest_runs(&state.db, &[target.artifact_id])
        .await
        .map_err(internal)?
        .remove(&target.artifact_id)
        .unwrap_or_default();
    if state::sca(&runs) != state::Status::Done {
        return Ok(false);
    }
    findings::ensure(&state.db, Some(&state.storage_registry), a.id)
        .await
        .map_err(internal)?;
    Ok(true)
}

/// The issues of an artifact, enriched from the advisory feeds first
/// (bounded by [`ENRICH_BUDGET`]).
pub async fn enriched_issues(state: &SharedState, id: Uuid) -> Result<Vec<IssueView>, XrayError> {
    let mut issues = view::issues(&state.db, id).await.map_err(internal)?;
    let ids: Vec<String> = issues.iter().map(|i| i.issue_id.clone()).collect();
    let enrich = findings::enrich_issues(&state.db, findings::shared_feeds(), &ids, 2);
    match tokio::time::timeout(ENRICH_BUDGET, enrich).await {
        Ok(Ok(())) => issues = view::issues(&state.db, id).await.map_err(internal)?,
        Ok(Err(e)) => tracing::warn!(error = %e, "compat xray summary enrichment failed"),
        Err(_) => issues = view::issues(&state.db, id).await.map_err(internal)?,
    }
    Ok(issues)
}

/// The summary entry of a located artifact, or `None` when the caller
/// cannot read it or its scan is not done.
async fn entry(
    state: &SharedState,
    auth: &AuthExtension,
    a: &Located,
) -> Result<Option<Value>, XrayError> {
    if !scanned(state, auth, a).await? {
        return Ok(None);
    }
    let issues = enriched_issues(state, a.id).await?;
    let components = view::components(&state.db, a.id).await.map_err(internal)?;
    let path = a.wire_path();
    Ok(Some(artifact_doc(
        &path,
        &a.format,
        &a.sha256,
        &issues,
        &components,
    )))
}

/// The artifact a summary path names (a `<remote>-cache` key reads the
/// remote's items).
pub async fn by_path(
    state: &SharedState,
    repo: &str,
    path: &str,
) -> Result<Option<Located>, XrayError> {
    let mut keys = vec![repo.to_string()];
    keys.extend(state::stored_key(repo).map(str::to_string));
    let found: Option<Located> = arsenal_store::query_as(locate_sql!(
        "AND r.key = ANY($1) AND a.path = ANY($2) \
             ORDER BY array_position($2, a.path::text) LIMIT 1"
    ))
    .bind(&keys)
    .bind(image::candidates(path))
    .fetch_optional(&state.db)
    .await
    .map_err(internal)?;
    Ok(found)
}

/// Every live artifact with checksum `sha256`.
async fn by_checksum(state: &SharedState, sha256: &str) -> Result<Vec<Located>, XrayError> {
    arsenal_store::query_as(locate_sql!(
        "AND a.checksum_sha256::text = $1 ORDER BY r.key, a.path LIMIT 100"
    ))
    .bind(sha256.to_ascii_lowercase())
    .fetch_all(&state.db)
    .await
    .map_err(internal)
}

/// The summary entry of an indexed remote's cached item (REQ-XRAY-DATA-095),
/// or `None` when there is none, the caller cannot read it or its scan is
/// not done.
async fn cached_entry(
    state: &SharedState,
    auth: &AuthExtension,
    repo: &str,
    path: &str,
) -> Result<Option<Value>, XrayError> {
    let Some(c) = cache::find(&state.db, repo, path).await.map_err(internal)? else {
        return Ok(None);
    };
    if readable_repos_named(state, Some(auth), std::slice::from_ref(&c.remote_key))
        .await
        .map_err(internal)?
        .is_empty()
    {
        return Ok(None);
    }
    let Some((issues, components)) = cache::findings(&state.db, &c).await.map_err(internal)? else {
        return Ok(None);
    };
    let wire = format!("{BIN_MGR_ID}/{repo}/{}", c.path);
    Ok(Some(artifact_doc(
        &wire,
        &c.format,
        &c.sha256,
        &issues,
        &components,
    )))
}

async fn summary(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    body: Bytes,
) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Json)?;
        let mut artifacts = Vec::new();
        let mut errors = Vec::new();
        for p in strings(&body, "paths") {
            let located = match split_summary_path(&p) {
                Some((repo, path)) => by_path(&state, repo, path).await?,
                None => None,
            };
            let doc = match (located, split_summary_path(&p)) {
                (Some(a), _) => entry(&state, &auth, &a).await?,
                (None, Some((repo, path))) => cached_entry(&state, &auth, repo, path).await?,
                (None, None) => None,
            };
            match doc {
                Some(d) => artifacts.push(d),
                None => errors.push(error_doc(&p)),
            }
        }
        for sha in strings(&body, "checksums") {
            let mut any = false;
            for a in by_checksum(&state, &sha).await? {
                if let Some(d) = entry(&state, &auth, &a).await? {
                    artifacts.push(d);
                    any = true;
                }
            }
            if !any {
                errors.push(error_doc(&sha));
            }
        }
        Ok::<_, XrayError>(Json(summary_doc(artifacts, errors)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn comp(id: &str, short: &str, licenses: &[&str], root: bool) -> ComponentView {
        ComponentView {
            component_id: id.into(),
            short_id: short.into(),
            pkg_type: "npm".into(),
            licenses: licenses.iter().map(|s| s.to_string()).collect(),
            is_root: root,
            path: None,
        }
    }

    fn issue(components: &[&str]) -> IssueView {
        IssueView {
            issue_id: "XRAY-100001".into(),
            issue_key: "CVE-2020-8203".into(),
            aliases: vec!["GHSA-p6mc-m468-83gw".into()],
            provider: "OSV".into(),
            issue_type: "security".into(),
            severity: "High".into(),
            summary: "Prototype pollution in lodash".into(),
            description: "desc".into(),
            cvss_v2_vector: Some("AV:N/AC:M/Au:N/C:N/I:P/A:P".into()),
            cvss_v2_score: Some(5.8),
            cvss_v3_vector: Some("CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:H/A:H".into()),
            cvss_v3_score: Some(7.4),
            cvss_v4_vector: None,
            cwe: vec!["CWE-770".into()],
            published: Some(Utc.with_ymd_and_hms(2020, 7, 15, 17, 15, 0).unwrap()),
            created_at: Utc::now(),
            components: components.iter().map(|s| s.to_string()).collect(),
            fixed_versions: vec!["4.17.19".into()],
        }
    }

    #[test]
    fn summary_paths_drop_the_binary_manager_id() {
        assert_eq!(
            split_summary_path("default/npm-local/lodash/-/lodash-4.17.15.tgz"),
            Some(("npm-local", "lodash/-/lodash-4.17.15.tgz"))
        );
        assert_eq!(
            split_summary_path("npm-local/a.tgz"),
            Some(("npm-local", "a.tgz"))
        );
        assert_eq!(split_summary_path("default/only"), None);
        assert_eq!(split_summary_path(""), None);
    }

    #[test]
    fn a_model_root_makes_a_model_artifact() {
        let sha = "ab".repeat(32);
        let mut root = comp(
            &format!("pickle:model.pkl:{sha}"),
            &format!("pickle:model.pkl:{sha}"),
            &["no-license"],
            true,
        );
        root.pkg_type = "mlmodel".into();
        let g = general_doc("default/r/m/model.pkl", "generic", &sha, &[root.clone()]);
        assert_eq!(g["pkg_type"], "Model");
        assert_eq!(g["component_id"], format!("pickle:model.pkl:{sha}"));
        let d = artifact_doc("default/r/m/model.pkl", "generic", &sha, &[], &[root]);
        assert_eq!(d["licenses"][0]["name"], "no-license");
        assert_eq!(
            artifact_pkg_type("generic", &[comp("generic://x", "x", &[], true)]),
            "Generic"
        );
        assert_eq!(artifact_pkg_type("npm", &[]), "Npm");
    }

    #[test]
    fn pkg_types_are_capitalised() {
        assert_eq!(pkg_type_wire("npm"), "Npm");
        assert_eq!(pkg_type_wire("maven"), "Maven");
        assert_eq!(pkg_type_wire("pypi"), "Pypi");
        assert_eq!(pkg_type_wire("generic"), "Generic");
        assert_eq!(pkg_type_wire("docker"), "Docker");
        assert_eq!(pkg_type_wire("huggingface"), "Model");
        assert_eq!(pkg_type_wire("cargo"), "Cargo");
    }

    #[test]
    fn issue_carries_every_data_074_field() {
        let comps = [comp(
            "npm://lodash:4.17.15",
            "lodash:4.17.15",
            &["MIT"],
            true,
        )];
        let d = issue_doc(&issue(&["npm://lodash:4.17.15"]), "default/r/p.tgz", &comps);
        for k in [
            "issue_id",
            "summary",
            "description",
            "issue_type",
            "severity",
            "provider",
            "cves",
            "created",
            "impact_path",
        ] {
            assert!(d.get(k).is_some(), "{k}");
        }
        assert_eq!(d["created"], "2020-07-15T17:15:00Z");
        assert_eq!(d["impact_path"], json!(["default/r/p.tgz"]));
        let cve = &d["cves"][0];
        assert_eq!(cve["cve"], "CVE-2020-8203");
        assert_eq!(cve["cwe"], json!(["CWE-770"]));
        assert_eq!(cve["cvss_v2"], "5.8/CVSS:2.0/AV:N/AC:M/Au:N/C:N/I:P/A:P");
        assert_eq!(
            cve["cvss_v3"],
            "7.4/CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:H/A:H"
        );
        assert!(cve.get("cvss_v4").is_none());
    }

    #[test]
    fn dependency_hits_extend_the_impact_path() {
        let comps = [
            comp("gav://g:a:1", "g:a:1", &["Apache-2.0"], true),
            comp("gav://x:y:2", "x:y:2", &["Unknown"], false),
        ];
        let i = issue(&["gav://g:a:1", "gav://x:y:2"]);
        assert_eq!(
            impact_paths(&i, "default/m/a.jar", &comps),
            vec!["default/m/a.jar", "default/m/a.jar/x:y:2"]
        );
        assert_eq!(
            impact_paths(&issue(&[]), "default/m/a.jar", &comps),
            vec!["default/m/a.jar"]
        );
    }

    #[test]
    fn image_packages_go_through_their_layer() {
        let mut busybox = comp(
            "alpine://3.10:busybox:1.30.1-r5",
            "3.10:busybox:1.30.1-r5",
            &["GPL-2.0"],
            false,
        );
        busybox.pkg_type = "alpine".into();
        busybox.path = Some("sha256__ab.tar.gz/3.10:busybox:1.30.1-r5".into());
        let comps = [
            comp("docker://alpine:3.10", "alpine:3.10", &["Unknown"], true),
            busybox,
        ];
        let i = issue(&["alpine://3.10:busybox:1.30.1-r5"]);
        assert_eq!(
            impact_paths(&i, "default/d/alpine/3.10/manifest.json", &comps),
            vec!["default/d/alpine/3.10/sha256__ab.tar.gz/3.10:busybox:1.30.1-r5"]
        );
        let d = issue_doc(&i, "default/d/alpine/3.10/manifest.json", &comps);
        assert_eq!(
            d["component_physical_paths"],
            json!(["sha256__ab.tar.gz/lib/apk/db/installed"])
        );
        let g = general_doc("default/d/alpine/3.10/manifest.json", "docker", "s", &comps);
        assert_eq!(g["component_id"], "alpine:3.10");
        assert_eq!(g["pkg_type"], "Docker");
        assert!(issue_doc(&issue(&["docker://alpine:3.10"]), "p", &comps)
            .get("component_physical_paths")
            .is_none());
    }

    #[test]
    fn packages_inside_an_archive_take_their_path_below_it() {
        let mut lodash = comp("npm://lodash:4.17.15", "lodash:4.17.15", &["MIT"], false);
        lodash.path = Some("lib/lodash-4.17.15.tgz".into());
        let comps = [
            comp(
                "generic://sha256:ab/b.zip",
                "sha256:ab/b.zip",
                &["Unknown"],
                true,
            ),
            lodash,
        ];
        assert_eq!(
            impact_paths(
                &issue(&["npm://lodash:4.17.15"]),
                "default/g/a/b.zip",
                &comps
            ),
            vec!["default/g/a/b.zip/lib/lodash-4.17.15.tgz"]
        );
    }

    #[test]
    fn licences_group_components_by_key() {
        let comps = [
            comp("npm://a:1", "a:1", &["MIT"], true),
            comp("npm://b:1", "b:1", &["MIT", "ISC"], false),
            comp("npm://c:1", "c:1", &["Unknown"], false),
        ];
        let l = licenses_doc(&comps);
        let names: Vec<&str> = l.iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["ISC", "MIT", "Unknown"]);
        assert_eq!(l[1]["full_name"], "The MIT License");
        assert_eq!(l[1]["components"], json!(["npm://a:1", "npm://b:1"]));
        assert_eq!(
            l[1]["more_info_url"][0],
            "https://spdx.org/licenses/MIT.html"
        );
        assert_eq!(l[2]["more_info_url"], json!([]));
    }

    #[test]
    fn artifact_doc_has_the_summary_shape() {
        let comps = [comp(
            "npm://lodash:4.17.15",
            "lodash:4.17.15",
            &["MIT"],
            true,
        )];
        let sha = "a".repeat(64);
        let d = artifact_doc(
            "default/r/lodash/-/lodash-4.17.15.tgz",
            "npm",
            &sha,
            &[issue(&["npm://lodash:4.17.15"])],
            &comps,
        );
        assert_eq!(
            d["general"],
            json!({
                "name": "lodash-4.17.15.tgz",
                "component_id": "lodash:4.17.15",
                "pkg_type": "Npm",
                "path": "default/r/lodash/-/lodash-4.17.15.tgz",
                "sha256": sha,
            })
        );
        assert_eq!(d["operational_risks"], json!([]));
        assert_eq!(d["issues"].as_array().unwrap().len(), 1);
        assert_eq!(d["licenses"][0]["name"], "MIT");
    }

    #[test]
    fn errors_only_when_some_identifier_failed() {
        assert_eq!(summary_doc(vec![], vec![]), json!({"artifacts": []}));
        let d = summary_doc(vec![], vec![error_doc("default/x/y.tgz")]);
        assert_eq!(d["errors"][0]["identifier"], "default/x/y.tgz");
        assert_eq!(d["errors"][0]["error"], NOT_INDEXED);
    }

    #[test]
    fn body_strings_skip_blanks_and_non_strings() {
        let body = parse_object(br#"{"paths":["a/b", "", 3, " c/d "]}"#, BodyError::Json).unwrap();
        assert_eq!(strings(&body, "paths"), vec!["a/b", "c/d"]);
        assert!(strings(&body, "checksums").is_empty());
        let e = parse_object(b"not json", BodyError::Json).unwrap_err();
        assert_eq!(e.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
}
