//! Build scans (plan task 5.4; REQ-XRAY-DATA-023, 024, 025, 060).
//!
//! A build is not scanned on its own: its content is the set of scanned
//! artifacts its build-info references by checksum (module artifacts and
//! dependencies alike), each scanned by the native scanners when it was
//! deployed to an indexed repository. The build's scan state, issues,
//! licences and violations are therefore derived on every read from those
//! artifacts, as the artifact routes derive theirs; no table is added.
//!
//! This module holds the pure parts and the queries; the routes live in
//! [`crate::compat::xray::builds`].

use std::collections::{BTreeMap, BTreeSet};

use arsenal_store::StorePool;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::compat::scan::findings::severity_rank;
use crate::compat::scan::graph::{Comp, Outcome, StoredHit};
use crate::compat::scan::state::Status;
use crate::compat::scan::view::{ComponentView, IssueView};
use crate::compat::xray::summary::Located;

/// The `info` of a build scan no fail-build rule covers (the original's
/// text, curly quotes included; the CLI matches on it).
pub const NO_FAIL_BUILD: &str = "No Xray \u{201c}Fail build in case of a violation\u{201d} policy rule has been defined on this build. The Xray scan will run in parallel to the deployment of the build and will not obstruct the build. To review the Xray scan results, see the Xray Violations tab in the UI.";

/// The latest run of one build number.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct BuildRun {
    pub name: String,
    pub number: String,
    pub started: DateTime<Utc>,
    pub body: Value,
}

impl BuildRun {
    /// `<name>:<number>`.
    pub fn short_id(&self) -> String {
        short_id(&self.name, &self.number)
    }
}

/// `<name>:<number>`, the build's component id without its scheme.
pub fn short_id(name: &str, number: &str) -> String {
    format!("{name}:{number}")
}

/// `build://<name>:<number>`.
pub fn component_id(name: &str, number: &str) -> String {
    format!("build://{}", short_id(name, number))
}

/// `default/builds/<name>`.
pub fn wire_path(name: &str) -> String {
    format!("default/builds/{name}")
}

/// The sha256 of a build-info body (the build's own checksum).
pub fn body_sha256(body: &Value) -> String {
    hex::encode(Sha256::digest(body.to_string().as_bytes()))
}

/// The distinct sha256 checksums a build-info references: every module's
/// artifacts and dependencies, lowercased, in first-seen order.
pub fn checksums(body: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let modules = body.get("modules").and_then(Value::as_array);
    for m in modules.into_iter().flatten() {
        for key in ["artifacts", "dependencies"] {
            for e in m.get(key).and_then(Value::as_array).into_iter().flatten() {
                let Some(s) = e.get("sha256").and_then(Value::as_str) else {
                    continue;
                };
                let s = s.trim().to_ascii_lowercase();
                if s.len() == 64 && !out.contains(&s) {
                    out.push(s);
                }
            }
        }
    }
    out
}

/// The scan status of a build from the SCA status of its artifacts: `DONE`
/// once every one is final (a build without scanned content is done at
/// once), `FAILED` when all of them failed, else `SCANNING` when any has
/// started and `PENDING` when none has.
pub fn combined(statuses: &[Status]) -> Status {
    if statuses.iter().all(|s| s.is_final()) {
        if !statuses.is_empty() && statuses.iter().all(|s| *s == Status::Failed) {
            return Status::Failed;
        }
        return Status::Done;
    }
    if statuses
        .iter()
        .any(|s| matches!(s, Status::Scanning | Status::Done | Status::Failed))
    {
        Status::Scanning
    } else {
        Status::Pending
    }
}

/// Whether a watch's resources cover build `name`: an `all-builds` entry
/// or a `build` entry naming it.
pub fn covers_build(resources: &Value, name: &str) -> bool {
    resources.as_array().is_some_and(|list| {
        list.iter()
            .any(|r| match r.get("type").and_then(Value::as_str) {
                Some("all-builds") => true,
                Some("build") => r.get("name").and_then(Value::as_str) == Some(name),
                _ => false,
            })
    })
}

/// The graph name of an artifact's root component: its short id with the
/// file's extension (`lodash:4.17.15.tgz`).
pub fn component_name(short_id: &str, artifact_path: &str) -> String {
    let file = artifact_path.rsplit('/').next().unwrap_or(artifact_path);
    match file.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => format!("{short_id}.{ext}"),
        _ => short_id.to_string(),
    }
}

/// The issues of several artifacts as one list: an issue seen on several
/// artifacts keeps the union of its components and fixed versions and the
/// highest severity. Ordered by issue id.
pub fn merge_issues(lists: impl IntoIterator<Item = Vec<IssueView>>) -> Vec<IssueView> {
    let mut by_id: BTreeMap<String, IssueView> = BTreeMap::new();
    for issue in lists.into_iter().flatten() {
        match by_id.get_mut(&issue.issue_id) {
            None => {
                by_id.insert(issue.issue_id.clone(), issue);
            }
            Some(v) => {
                if severity_rank(&issue.severity) > severity_rank(&v.severity) {
                    v.severity = issue.severity.clone();
                }
                for c in issue.components {
                    if !v.components.contains(&c) {
                        v.components.push(c);
                    }
                }
                for f in issue.fixed_versions {
                    if !v.fixed_versions.contains(&f) {
                        v.fixed_versions.push(f);
                    }
                }
                v.components.sort();
                v.fixed_versions.sort();
            }
        }
    }
    by_id.into_values().collect()
}

/// The components of several artifacts as one list, each once (the first
/// seen wins), none of them the build's root.
pub fn merge_components(lists: impl IntoIterator<Item = Vec<ComponentView>>) -> Vec<ComponentView> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for c in lists.into_iter().flatten() {
        if seen.insert(c.component_id.clone()) {
            out.push(ComponentView {
                is_root: false,
                path: None,
                ..c
            });
        }
    }
    out
}

/// The build's content in the graph scan's shape, so the graph renderers
/// ([`crate::compat::scan::graph::vulnerability_doc`] and the violation
/// shaper) serve build scans too. Every component's impact path starts at
/// the build.
pub fn outcome(root: &str, components: &[ComponentView], issues: &[IssueView]) -> Outcome {
    let comps = components
        .iter()
        .map(|c| Comp {
            id: c.component_id.clone(),
            paths: vec![vec![root.to_string(), c.component_id.clone()]],
            licenses: c.licenses.clone(),
        })
        .collect();
    let hits = issues
        .iter()
        .flat_map(|i| {
            i.components.iter().map(|c| StoredHit {
                issue_id: i.issue_id.clone(),
                component: c.clone(),
                severity: i.severity.clone(),
                fixed_versions: i.fixed_versions.clone(),
            })
        })
        .collect();
    Outcome {
        components: comps,
        hits,
        package_type: None,
    }
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

/// The latest run of build `name` number `number`.
pub async fn load(
    db: &StorePool,
    name: &str,
    number: &str,
) -> arsenal_store::Result<Option<BuildRun>> {
    arsenal_store::query_as(
        "SELECT name, number, started, body FROM compat_build_info \
         WHERE name = $1 AND number = $2 ORDER BY started DESC, created_at DESC LIMIT 1",
    )
    .bind(name)
    .bind(number)
    .fetch_optional(db)
    .await
}

/// The live artifacts of indexed repositories a build references, one per
/// checksum (the first repository key wins), in checksum order.
pub async fn members(db: &StorePool, sums: &[String]) -> arsenal_store::Result<Vec<Located>> {
    if sums.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<Located> = arsenal_store::query_as(
        "SELECT DISTINCT ON (a.checksum_sha256) a.id, r.key AS repo_key, a.path, \
         a.checksum_sha256::text AS sha256, r.format::text AS format \
         FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE a.is_deleted = false AND a.checksum_sha256::text = ANY($1) \
           AND COALESCE((c.config->>'xrayIndex')::boolean, false) \
         ORDER BY a.checksum_sha256, r.key, a.path",
    )
    .bind(sums)
    .fetch_all(db)
    .await?;
    let mut out: Vec<Located> = Vec::with_capacity(rows.len());
    for s in sums {
        if let Some(l) = rows.iter().find(|l| l.sha256.eq_ignore_ascii_case(s)) {
            out.push(l.clone());
        }
    }
    Ok(out)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn issue(id: &str, comp: &str, sev: &str, fixed: &[&str]) -> IssueView {
        IssueView {
            issue_id: id.into(),
            issue_key: "CVE-2020-8203".into(),
            aliases: vec![],
            provider: "OSV".into(),
            issue_type: "security".into(),
            severity: sev.into(),
            summary: "s".into(),
            description: "d".into(),
            cvss_v2_vector: None,
            cvss_v2_score: None,
            cvss_v3_vector: None,
            cvss_v3_score: None,
            cvss_v4_vector: None,
            cwe: vec![],
            published: None,
            created_at: Utc::now(),
            components: vec![comp.into()],
            fixed_versions: fixed.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn comp(id: &str, root: bool) -> ComponentView {
        ComponentView {
            component_id: id.into(),
            short_id: id.split_once("://").map_or(id, |(_, s)| s).into(),
            pkg_type: "Npm".into(),
            licenses: vec!["MIT".into()],
            is_root: root,
            path: None,
        }
    }

    #[test]
    fn ids_and_paths() {
        assert_eq!(short_id("b", "1"), "b:1");
        assert_eq!(component_id("b", "1"), "build://b:1");
        assert_eq!(wire_path("b"), "default/builds/b");
        let s = body_sha256(&json!({"name":"b"}));
        assert_eq!(s.len(), 64);
        assert_eq!(s, body_sha256(&json!({"name":"b"})));
    }

    #[test]
    fn checksums_cover_artifacts_and_dependencies_once() {
        let a = "A".repeat(64);
        let b = "b".repeat(64);
        let body = json!({"modules":[
            {"artifacts":[{"sha256": a}, {"sha1":"x"}], "dependencies":[{"sha256": a.to_lowercase()}]},
            {"dependencies":[{"sha256": b}, {"sha256":"short"}]},
        ]});
        assert_eq!(checksums(&body), vec![a.to_lowercase(), b]);
        assert!(checksums(&json!({})).is_empty());
    }

    #[test]
    fn combined_status() {
        use Status::*;
        assert_eq!(combined(&[]), Done);
        assert_eq!(combined(&[Done, NotSupported]), Done);
        assert_eq!(combined(&[Failed, Failed]), Failed);
        assert_eq!(combined(&[Failed, Done]), Done);
        assert_eq!(combined(&[Pending, Done]), Scanning);
        assert_eq!(combined(&[Pending, NotScanned]), Pending);
    }

    #[test]
    fn build_coverage() {
        assert!(covers_build(&json!([{"type":"all-builds"}]), "x"));
        assert!(covers_build(
            &json!([{"type":"repository","name":"x"},{"type":"build","name":"x"}]),
            "x"
        ));
        assert!(!covers_build(&json!([{"type":"build","name":"y"}]), "x"));
        assert!(!covers_build(&json!({}), "x"));
    }

    #[test]
    fn component_names_take_the_file_extension() {
        assert_eq!(
            component_name("lodash:4.17.15", "lodash/-/lodash-4.17.15.tgz"),
            "lodash:4.17.15.tgz"
        );
        assert_eq!(component_name("x:1", "dir/noext"), "x:1");
        assert_eq!(component_name("x:1", ".hidden"), "x:1");
    }

    #[test]
    fn issues_and_components_merge_over_artifacts() {
        let merged = merge_issues(vec![
            vec![issue("XRAY-2", "npm://a:1", "Low", &["2"])],
            vec![
                issue("XRAY-2", "npm://b:1", "High", &["1", "2"]),
                issue("XRAY-1", "npm://a:1", "Medium", &[]),
            ],
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].issue_id, "XRAY-1");
        assert_eq!(merged[1].severity, "High");
        assert_eq!(merged[1].components, vec!["npm://a:1", "npm://b:1"]);
        assert_eq!(merged[1].fixed_versions, vec!["1", "2"]);

        let comps = merge_components(vec![
            vec![comp("npm://a:1", true)],
            vec![comp("npm://a:1", true), comp("npm://b:1", false)],
        ]);
        assert_eq!(comps.len(), 2);
        assert!(comps.iter().all(|c| !c.is_root));
    }

    #[test]
    fn outcome_paths_start_at_the_build() {
        let o = outcome(
            "build://b:1",
            &[comp("npm://a:1", false)],
            &[issue("XRAY-1", "npm://a:1", "High", &["2"])],
        );
        assert_eq!(
            o.components[0].paths,
            vec![vec!["build://b:1", "npm://a:1"]]
        );
        assert_eq!(o.components[0].licenses, vec!["MIT"]);
        assert_eq!(o.hits.len(), 1);
        assert_eq!(o.hits[0].fixed_versions, vec!["2"]);
    }
}
