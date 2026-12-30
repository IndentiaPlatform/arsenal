//! What the readers of one artifact's findings see (plan task 3.2 onwards):
//! its issues with the components they hit, and its components with their
//! licences, read from the registry [`crate::compat::scan::findings`] fills.

use std::collections::BTreeMap;

use arsenal_store::StorePool;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::compat::scan::findings::severity_rank;
use crate::compat::xray::licenses;

/// One issue of an artifact, folded over the components it hits.
#[derive(Debug, Clone, PartialEq)]
pub struct IssueView {
    pub issue_id: String,
    pub issue_key: String,
    pub aliases: Vec<String>,
    pub provider: String,
    pub issue_type: String,
    /// The highest severity among the hit components.
    pub severity: String,
    pub summary: String,
    pub description: String,
    pub cvss_v2_vector: Option<String>,
    pub cvss_v2_score: Option<f64>,
    pub cvss_v3_vector: Option<String>,
    pub cvss_v3_score: Option<f64>,
    pub cvss_v4_vector: Option<String>,
    pub cwe: Vec<String>,
    pub published: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// The hit components (scheme-qualified ids), sorted.
    pub components: Vec<String>,
    /// The fixed versions over all hit components, sorted and unique.
    pub fixed_versions: Vec<String>,
}

impl IssueView {
    /// The CVE ids of the issue: its key when it is one, then its aliases.
    pub fn cves(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for id in std::iter::once(&self.issue_key).chain(&self.aliases) {
            if id.starts_with("CVE-") && !out.contains(id) {
                out.push(id.clone());
            }
        }
        out
    }
}

/// One component of an artifact with its licences.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct ComponentView {
    pub component_id: String,
    pub short_id: String,
    pub pkg_type: String,
    pub licenses: Vec<String>,
    pub is_root: bool,
    /// The path below the artifact of a component found inside an archive
    /// (plan task 8.1); `None` for every other component.
    #[store(default)]
    pub path: Option<String>,
}

/// A finding row joined with its issue.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct FindingRow {
    pub issue_id: String,
    pub issue_key: String,
    pub aliases: Vec<String>,
    pub provider: String,
    pub issue_type: String,
    pub finding_severity: String,
    pub summary: String,
    pub description: String,
    pub cvss_v2_vector: Option<String>,
    pub cvss_v2_score: Option<f64>,
    pub cvss_v3_vector: Option<String>,
    pub cvss_v3_score: Option<f64>,
    pub cvss_v4_vector: Option<String>,
    pub cwe: Vec<String>,
    pub published: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub component_id: String,
    pub fixed_versions: Vec<String>,
}

/// Fold finding rows into one [`IssueView`] per issue, ordered by issue id.
pub fn fold(rows: Vec<FindingRow>) -> Vec<IssueView> {
    let mut by_id: BTreeMap<String, IssueView> = BTreeMap::new();
    for r in rows {
        let v = by_id
            .entry(r.issue_id.clone())
            .or_insert_with(|| IssueView {
                issue_id: r.issue_id.clone(),
                issue_key: r.issue_key.clone(),
                aliases: r.aliases.clone(),
                provider: r.provider.clone(),
                issue_type: r.issue_type.clone(),
                severity: r.finding_severity.clone(),
                summary: r.summary.clone(),
                description: r.description.clone(),
                cvss_v2_vector: r.cvss_v2_vector.clone(),
                cvss_v2_score: r.cvss_v2_score,
                cvss_v3_vector: r.cvss_v3_vector.clone(),
                cvss_v3_score: r.cvss_v3_score,
                cvss_v4_vector: r.cvss_v4_vector.clone(),
                cwe: r.cwe.clone(),
                published: r.published,
                created_at: r.created_at,
                components: Vec::new(),
                fixed_versions: Vec::new(),
            });
        if severity_rank(&r.finding_severity) > severity_rank(&v.severity) {
            v.severity = r.finding_severity.clone();
        }
        if !v.components.contains(&r.component_id) {
            v.components.push(r.component_id);
        }
        for f in r.fixed_versions {
            if !v.fixed_versions.contains(&f) {
                v.fixed_versions.push(f);
            }
        }
    }
    by_id
        .into_values()
        .map(|mut v| {
            v.components.sort();
            v.fixed_versions.sort();
            v
        })
        .collect()
}

/// The issues of `artifact_id`.
pub async fn issues(db: &StorePool, artifact_id: Uuid) -> arsenal_store::Result<Vec<IssueView>> {
    let rows: Vec<FindingRow> = arsenal_store::query_as(
        "SELECT i.issue_id, i.issue_key, i.aliases, i.provider, i.issue_type, \
         f.severity AS finding_severity, i.summary, i.description, i.cvss_v2_vector, \
         i.cvss_v2_score, i.cvss_v3_vector, i.cvss_v3_score, i.cvss_v4_vector, i.cwe, \
         i.published, i.created_at, f.component_id, f.fixed_versions \
         FROM compat_xr_findings f JOIN compat_xr_issues i ON i.issue_id = f.issue_id \
         WHERE f.artifact_id = $1",
    )
    .bind(artifact_id)
    .fetch_all(db)
    .await?;
    Ok(fold(rows))
}

/// The components of `artifact_id`, the root first.
/// Licences assigned through `licenses/assign[Bulk]` are applied.
pub async fn components(
    db: &StorePool,
    artifact_id: Uuid,
) -> arsenal_store::Result<Vec<ComponentView>> {
    let mut out: Vec<ComponentView> = arsenal_store::query_as(
        "SELECT component_id, short_id, pkg_type, licenses, is_root, path FROM compat_xr_components \
         WHERE artifact_id = $1 ORDER BY is_root DESC, component_id",
    )
    .bind(artifact_id)
    .fetch_all(db)
    .await?;
    let ids: Vec<String> = out.iter().map(|c| c.component_id.clone()).collect();
    let ov = licenses::overrides(db, &ids).await?;
    licenses::apply_overrides(&mut out, &ov);
    Ok(out)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn row(issue: &str, comp: &str, sev: &str, fixed: &[&str]) -> FindingRow {
        FindingRow {
            issue_id: issue.into(),
            issue_key: "CVE-2020-8203".into(),
            aliases: vec!["GHSA-p6mc-m468-83gw".into(), "CVE-2020-8203".into()],
            provider: "OSV".into(),
            issue_type: "security".into(),
            finding_severity: sev.into(),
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
            component_id: comp.into(),
            fixed_versions: fixed.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn fold_merges_components_and_takes_the_highest_severity() {
        let v = fold(vec![
            row("XRAY-2", "npm://b:1", "Medium", &["2.0"]),
            row("XRAY-1", "npm://a:1", "Low", &[]),
            row("XRAY-2", "npm://a:1", "High", &["1.5", "2.0"]),
        ]);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].issue_id, "XRAY-1");
        assert_eq!(v[1].severity, "High");
        assert_eq!(v[1].components, vec!["npm://a:1", "npm://b:1"]);
        assert_eq!(v[1].fixed_versions, vec!["1.5", "2.0"]);
    }

    #[test]
    fn cves_list_the_key_then_cve_aliases_once() {
        let v = fold(vec![row("XRAY-1", "npm://a:1", "High", &[])]);
        assert_eq!(v[0].cves(), vec!["CVE-2020-8203"]);
        let mut r = row("XRAY-3", "npm://a:1", "High", &[]);
        r.issue_key = "NSWG-ECO-516".into();
        r.aliases = vec![];
        assert!(fold(vec![r])[0].cves().is_empty());
    }
}
