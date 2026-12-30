//! Policy evaluation (plan task 4.1): a pure function of one artifact's
//! issues, components and licences, one watch, its policies and the ignore
//! rules, giving the watch's violations on that artifact ([`evaluate`]).
//!
//! Rules of a policy are tried in priority order; per issue (security), per
//! licence (licence) or per component (operational risk) the first matching
//! rule of a policy wins. The worker stores the result in
//! `compat_xr_violations` (migration 1259) after every scan finish and after
//! watch or policy changes ([`touch`], [`pending_change`]).

use std::collections::{BTreeMap, HashMap};

use arsenal_store::StorePool;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::compat::scan::findings::severity_rank;
use crate::compat::scan::state;
use crate::compat::scan::view::{self, ComponentView, IssueView};
use crate::compat::xray::policy_model::Policy;

/// The licence id of a component without a known licence.
pub const UNKNOWN: &str = "Unknown";
/// Severity of a licence violation whose rule sets no `custom_severity`.
pub const LICENSE_SEVERITY: &str = "High";

/// The violation kinds, as stored and as policy types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Security,
    License,
    OperationalRisk,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Security => "security",
            Kind::License => "license",
            Kind::OperationalRisk => "operational_risk",
        }
    }

    pub fn of_policy(policy_type: &str) -> Option<Kind> {
        match policy_type {
            "security" => Some(Kind::Security),
            "license" => Some(Kind::License),
            "operational_risk" => Some(Kind::OperationalRisk),
            _ => None,
        }
    }
}

/// Operational-risk data of one component (`compat_xr_pkg_meta`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpRisk {
    /// `Low`, `Medium` or `High`.
    pub risk: Option<String>,
    pub is_eol: Option<bool>,
    /// Months since the component version was released.
    pub released_months: Option<f64>,
    pub newer_versions: Option<i64>,
    pub cadence_per_year: Option<f64>,
    pub commits: Option<i64>,
    pub committers: Option<i64>,
}

/// One ignore rule, its `ignore_filters` as stored (plan task 4.4).
#[derive(Debug, Clone, PartialEq)]
pub struct IgnoreRule {
    pub id: Uuid,
    pub filters: Value,
    pub expires_at: Option<DateTime<Utc>>,
}

/// The watch being evaluated.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchRef {
    pub id: Uuid,
    pub name: String,
    pub resources: Value,
}

/// The artifact being evaluated.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactRef {
    pub id: Uuid,
    /// The stored repository key.
    pub repo_key: String,
    /// The path inside the repository.
    pub path: String,
}

/// Everything [`evaluate`] reads.
pub struct Input<'a> {
    pub artifact: &'a ArtifactRef,
    pub issues: &'a [IssueView],
    pub components: &'a [ComponentView],
    pub op_risk: &'a HashMap<String, OpRisk>,
    pub watch: &'a WatchRef,
    pub policies: &'a [Policy],
    pub ignore_rules: &'a [IgnoreRule],
    pub now: DateTime<Utc>,
}

/// One violation of a watch's policy rule on an artifact.
#[derive(Debug, Clone, PartialEq)]
pub struct Violation {
    pub watch_id: Uuid,
    pub policy_id: Uuid,
    pub rule_name: String,
    pub kind: Kind,
    pub issue_id: String,
    pub components: Vec<String>,
    pub severity: String,
    pub is_blocking: bool,
    pub fail_build: bool,
    pub ignore_rule_id: Option<Uuid>,
}

/// A rule of a stored policy.
struct Rule<'a> {
    name: &'a str,
    priority: f64,
    criteria: &'a Map<String, Value>,
    actions: &'a Map<String, Value>,
}

fn rules(policy: &Policy) -> Vec<Rule<'_>> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    let empty = EMPTY.get_or_init(Map::new);
    let mut out: Vec<Rule<'_>> = policy
        .rules
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(i, r)| Rule {
            name: r.get("name").and_then(Value::as_str).unwrap_or_default(),
            priority: r
                .get("priority")
                .and_then(Value::as_f64)
                .unwrap_or((i + 1) as f64),
            criteria: r
                .get("criteria")
                .and_then(Value::as_object)
                .unwrap_or(empty),
            actions: r.get("actions").and_then(Value::as_object).unwrap_or(empty),
        })
        .collect();
    out.sort_by(|a, b| a.priority.total_cmp(&b.priority));
    out
}

fn custom_severity(actions: &Map<String, Value>) -> Option<String> {
    actions
        .get("custom_severity")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(capitalise)
}

fn capitalise(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut c = lower.chars();
    match c.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
        None => String::new(),
    }
}

fn is_blocking(actions: &Map<String, Value>) -> bool {
    actions
        .get("block_download")
        .and_then(|b| b.get("active"))
        .and_then(Value::as_bool)
        == Some(true)
}

fn fail_build(actions: &Map<String, Value>) -> bool {
    actions.get("fail_build").and_then(Value::as_bool) == Some(true)
}

fn strings(v: Option<&Value>) -> Vec<&str> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Whether a security rule's criteria match `issue`.
pub fn security_matches(criteria: &Map<String, Value>, issue: &IssueView) -> bool {
    if !issue.issue_type.eq_ignore_ascii_case("security") {
        return false;
    }
    let fix_only = criteria
        .get("fix_version_dependant")
        .and_then(Value::as_bool)
        == Some(true);
    if fix_only && issue.fixed_versions.is_empty() {
        return false;
    }
    if let Some(min) = criteria.get("min_severity").and_then(Value::as_str) {
        if min.eq_ignore_ascii_case("all severities") {
            return true;
        }
        let min = capitalise(min.trim());
        return severity_rank(&issue.severity) >= severity_rank(&min) && severity_rank(&min) > 0;
    }
    if let Some(range) = criteria.get("cvss_range") {
        let from = range.get("from").and_then(Value::as_f64).unwrap_or(0.0);
        let to = range.get("to").and_then(Value::as_f64).unwrap_or(10.0);
        return issue
            .cvss_v3_score
            .is_some_and(|s| s >= from - 1e-9 && s <= to + 1e-9);
    }
    if let Some(ids) = criteria.get("vulnerability_ids") {
        let ids = strings(Some(ids));
        let cves = issue.cves();
        return ids.iter().any(|id| {
            id.eq_ignore_ascii_case(&issue.issue_id)
                || id.eq_ignore_ascii_case(&issue.issue_key)
                || issue.aliases.iter().any(|a| a.eq_ignore_ascii_case(id))
                || cves.iter().any(|c| c.eq_ignore_ascii_case(id))
        });
    }
    // `malicious_package`, `exposures` and anything else match nothing.
    false
}

/// The licences of a component that violate a licence rule's criteria.
pub fn license_violations(criteria: &Map<String, Value>, licenses: &[String]) -> Vec<String> {
    let allow_unknown = criteria.get("allow_unknown").and_then(Value::as_bool) != Some(false);
    let known: Vec<&String> = licenses
        .iter()
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case(UNKNOWN))
        .collect();
    let mut out = Vec::new();
    if known.is_empty() {
        if !allow_unknown {
            out.push(UNKNOWN.to_string());
        }
        return out;
    }
    let has = |list: &[&str], l: &str| list.iter().any(|x| x.eq_ignore_ascii_case(l));
    if let Some(banned) = criteria.get("banned_licenses") {
        let banned = strings(Some(banned));
        out.extend(
            known
                .iter()
                .filter(|l| has(&banned, l))
                .map(|l| l.to_string()),
        );
    } else if let Some(allowed) = criteria.get("allowed_licenses") {
        let allowed = strings(Some(allowed));
        let permissive = criteria
            .get("multi_license_permissive")
            .and_then(Value::as_bool)
            == Some(true);
        let bad: Vec<String> = known
            .iter()
            .filter(|l| !has(&allowed, l))
            .map(|l| l.to_string())
            .collect();
        // Permissive: a multi-licensed component passes when one of its
        // licences is allowed.
        if !(permissive && bad.len() < known.len()) {
            out.extend(bad);
        }
    }
    out
}

fn risk_rank(r: &str) -> u8 {
    match r.to_ascii_lowercase().as_str() {
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        _ => 0,
    }
}

/// Whether an operational-risk rule's criteria match a component's data.
/// Absent data never matches.
pub fn op_risk_matches(criteria: &Map<String, Value>, risk: &OpRisk) -> bool {
    if let Some(min) = criteria.get("op_risk_min_risk").and_then(Value::as_str) {
        let min = risk_rank(min);
        return min > 0 && risk.risk.as_deref().is_some_and(|r| risk_rank(r) >= min);
    }
    let Some(custom) = criteria.get("op_risk_custom").and_then(Value::as_object) else {
        return false;
    };
    let num = |k: &str| custom.get(k).and_then(Value::as_f64);
    let mut checks: Vec<bool> = Vec::new();
    if custom.get("is_eol").and_then(Value::as_bool) == Some(true) {
        checks.push(risk.is_eol == Some(true));
    }
    if let Some(m) = num("release_date_greater_than_months") {
        checks.push(risk.released_months.is_some_and(|r| r > m));
    }
    if let Some(n) = num("newer_versions_greater_than") {
        checks.push(risk.newer_versions.is_some_and(|v| v as f64 > n));
    }
    if let Some(c) = num("release_cadence_per_year_less_than") {
        checks.push(risk.cadence_per_year.is_some_and(|v| v < c));
    }
    if let Some(c) = num("commits_less_than") {
        checks.push(risk.commits.is_some_and(|v| (v as f64) < c));
    }
    if let Some(c) = num("committers_less_than") {
        checks.push(risk.committers.is_some_and(|v| (v as f64) < c));
    }
    if checks.is_empty() {
        return false;
    }
    if custom.get("use_and_condition").and_then(Value::as_bool) == Some(true) {
        checks.iter().all(|c| *c)
    } else {
        checks.iter().any(|c| *c)
    }
}

/// `npm://lodash:4.17.15` → (`lodash`, `4.17.15`).
pub fn name_version(component_id: &str) -> (&str, &str) {
    let bare = component_id
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(component_id);
    bare.rsplit_once(':').unwrap_or((bare, ""))
}

fn any_or(list: &[&str], hit: impl Fn(&str) -> bool) -> bool {
    list.iter().any(|x| x.eq_ignore_ascii_case("any") || hit(x))
}

/// Whether ignore rule `filters` cover a violation. Every filter kind the
/// rule names must match (AND); within a kind, any entry (OR). Kinds that
/// address builds or release bundles never match an artifact.
pub fn ignore_matches(
    filters: &Value,
    v: &Violation,
    issue: Option<&IssueView>,
    watch: &WatchRef,
    policy: &Policy,
    artifact: &ArtifactRef,
) -> bool {
    let Some(f) = filters.as_object() else {
        return false;
    };
    let mut named = false;
    for (kind, value) in f {
        let empty = match value {
            Value::Null => true,
            Value::Array(a) => a.is_empty(),
            _ => false,
        };
        if empty {
            continue;
        }
        named = true;
        let list = strings(Some(value));
        let ok = match kind.as_str() {
            "vulnerabilities" => {
                v.kind == Kind::Security && any_or(&list, |x| x.eq_ignore_ascii_case(&v.issue_id))
            }
            "cves" => {
                v.kind == Kind::Security
                    && any_or(&list, |x| {
                        issue.is_some_and(|i| i.cves().iter().any(|c| c.eq_ignore_ascii_case(x)))
                    })
            }
            "licenses" => {
                v.kind == Kind::License && any_or(&list, |x| x.eq_ignore_ascii_case(&v.issue_id))
            }
            "operational_risk" => v.kind == Kind::OperationalRisk && any_or(&list, |_| false),
            "watches" => list.contains(&watch.name.as_str()),
            "policies" => list.contains(&policy.name.as_str()),
            "components" => value.as_array().is_some_and(|a| {
                a.iter().any(|c| {
                    let name = c.get("name").and_then(Value::as_str).unwrap_or_default();
                    let version = c.get("version").and_then(Value::as_str);
                    v.components.iter().any(|id| {
                        let (n, ver) = name_version(id);
                        (name == id || name == n || name.ends_with(&format!("://{n}")))
                            && version.is_none_or(|w| w.is_empty() || w == ver)
                    })
                })
            }),
            "packages" => v.components.iter().any(|id| {
                let (n, _) = name_version(id);
                list.iter()
                    .any(|p| p.eq_ignore_ascii_case(n) || p.eq_ignore_ascii_case(id))
            }),
            "artifacts" => value
                .as_array()
                .is_some_and(|a| a.iter().any(|x| artifact_entry_matches(x, artifact))),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    named
}

fn artifact_entry_matches(entry: &Value, artifact: &ArtifactRef) -> bool {
    let full = format!("{}/{}", artifact.repo_key, artifact.path.trim_matches('/'));
    if let Some(path) = entry.get("path").and_then(Value::as_str) {
        let p = path.trim_matches('/');
        if !p.is_empty() {
            let cached = format!(
                "{}-cache/{}",
                artifact.repo_key,
                artifact.path.trim_matches('/')
            );
            if full == p || cached == p {
                return true;
            }
            // A folder: the entry's version, when it names one, must be the
            // artifact's, or every version in an npm `<pkg>/-/` folder would
            // be covered.
            let under = full.starts_with(&format!("{p}/")) || cached.starts_with(&format!("{p}/"));
            let version = entry
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let file = full.rsplit('/').next().unwrap_or_default();
            return under && (version.is_empty() || names_version(file, version));
        }
    }
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let file = full.rsplit('/').next().unwrap_or_default();
    !name.is_empty() && (name == file || name == full)
}

/// Whether the file name `rest` names `version` as a whole token:
/// `lodash-4.17.15.tgz` and `x-1.0.jar` name `4.17.15` / `1.0`,
/// `lodash-4.17.150.tgz` and `lodash-14.17.15.tgz` do not.
fn names_version(rest: &str, version: &str) -> bool {
    rest.match_indices(version).any(|(i, _)| {
        let before = rest[..i].chars().next_back();
        let after = &rest[i + version.len()..];
        let boundary_before = before.is_none_or(|c| !c.is_ascii_alphanumeric());
        let mut tail = after.chars();
        let boundary_after = match tail.next() {
            None => true,
            Some('.') => !tail.next().is_some_and(|c| c.is_ascii_digit()),
            Some(c) => !c.is_ascii_alphanumeric(),
        };
        boundary_before && boundary_after
    })
}

/// The violations of `input.watch` on `input.artifact`, ordered by policy,
/// kind and issue. Expired ignore rules are skipped.
pub fn evaluate(input: &Input<'_>) -> Vec<Violation> {
    let ignore: Vec<&IgnoreRule> = input
        .ignore_rules
        .iter()
        .filter(|r| r.expires_at.is_none_or(|e| e > input.now))
        .collect();
    let issues: HashMap<&str, &IssueView> = input
        .issues
        .iter()
        .map(|i| (i.issue_id.as_str(), i))
        .collect();
    let mut out = Vec::new();
    for policy in input.policies {
        let Some(kind) = Kind::of_policy(&policy.policy_type) else {
            continue;
        };
        let rules = rules(policy);
        // issue id → (rule index, components)
        let mut hits: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
        let mut add = |issue: String, rule: usize, component: &str| {
            let e = hits.entry(issue).or_insert_with(|| (rule, Vec::new()));
            if e.0 == rule && !e.1.iter().any(|c| c == component) {
                e.1.push(component.to_string());
            }
        };
        match kind {
            Kind::Security => {
                for issue in input.issues {
                    if let Some(ri) = rules
                        .iter()
                        .position(|r| security_matches(r.criteria, issue))
                    {
                        for c in &issue.components {
                            add(issue.issue_id.clone(), ri, c);
                        }
                    }
                }
            }
            Kind::License => {
                for c in input.components {
                    // Per licence, the first rule that flags it wins.
                    let mut seen: Vec<String> = Vec::new();
                    for (ri, r) in rules.iter().enumerate() {
                        for l in license_violations(r.criteria, &c.licenses) {
                            if !seen.iter().any(|s| s.eq_ignore_ascii_case(&l)) {
                                seen.push(l.clone());
                                add(l, ri, &c.component_id);
                            }
                        }
                    }
                }
            }
            Kind::OperationalRisk => {
                for c in input.components {
                    let Some(risk) = input.op_risk.get(&c.component_id) else {
                        continue;
                    };
                    if let Some(ri) = rules.iter().position(|r| op_risk_matches(r.criteria, risk)) {
                        add(c.component_id.clone(), ri, &c.component_id);
                    }
                }
            }
        }
        for (issue_id, (ri, mut components)) in hits {
            let rule = &rules[ri];
            components.sort();
            let issue = issues.get(issue_id.as_str()).copied();
            let severity = custom_severity(rule.actions).unwrap_or_else(|| match kind {
                Kind::Security => issue.map(|i| i.severity.clone()).unwrap_or_default(),
                Kind::License => LICENSE_SEVERITY.to_string(),
                Kind::OperationalRisk => input
                    .op_risk
                    .get(&issue_id)
                    .and_then(|r| r.risk.as_deref())
                    .map(capitalise)
                    .unwrap_or_else(|| LICENSE_SEVERITY.to_string()),
            });
            let mut v = Violation {
                watch_id: input.watch.id,
                policy_id: policy.id,
                rule_name: rule.name.to_string(),
                kind,
                issue_id,
                components,
                severity,
                is_blocking: is_blocking(rule.actions),
                fail_build: fail_build(rule.actions),
                ignore_rule_id: None,
            };
            v.ignore_rule_id = ignore
                .iter()
                .find(|r| {
                    ignore_matches(&r.filters, &v, issue, input.watch, policy, input.artifact)
                })
                .map(|r| r.id);
            out.push(v);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Storage and the worker's side.

/// The `compat_xr_state` row a watch or policy change bumps.
pub const CHANGED: &str = "policy-change";
/// The `compat_xr_state` row the worker writes once it has re-evaluated.
pub const APPLIED: &str = "policy-applied";

/// Records that watches or policies changed; the worker re-evaluates every
/// evaluated artifact on its next round. A failure is logged only.
pub async fn touch(db: &StorePool) {
    let done = arsenal_store::query(
        "INSERT INTO compat_xr_state (worker, watermark_at, watermark_id, updated_at) \
         VALUES ($1, clock_timestamp(), gen_random_uuid(), now()) \
         ON CONFLICT (worker) DO UPDATE SET watermark_at = EXCLUDED.watermark_at, \
         watermark_id = EXCLUDED.watermark_id, updated_at = now()",
    )
    .bind(CHANGED)
    .execute(db)
    .await;
    if let Err(e) = done {
        tracing::warn!(error = %e, "compat xray policy change not recorded");
    }
}

/// Un-ignores the violations whose ignore rule has since expired or been
/// deleted, and marks a change when there were any, so the next round
/// re-evaluates (another live rule may still cover them). Returns how many
/// violations were un-ignored.
pub async fn lapse_ignores(db: &StorePool) -> arsenal_store::Result<u64> {
    let n = arsenal_store::query(
        "UPDATE compat_xr_violations v SET ignore_rule_id = NULL, updated_at = now() \
         FROM compat_xr_ignore_rules g WHERE g.id = v.ignore_rule_id \
           AND (g.deleted_at IS NOT NULL OR g.expires_at <= now())",
    )
    .execute(db)
    .await?
    .rows_affected();
    if n > 0 {
        touch(db).await;
    }
    Ok(n)
}

/// The change mark not applied yet, if any.
pub async fn pending_change(db: &StorePool) -> arsenal_store::Result<Option<Uuid>> {
    let rows: Vec<(String, Uuid)> = arsenal_store::query_as(
        "SELECT worker, watermark_id FROM compat_xr_state WHERE worker IN ($1, $2)",
    )
    .bind(CHANGED)
    .bind(APPLIED)
    .fetch_all(db)
    .await?;
    let get = |w: &str| rows.iter().find(|(k, _)| k == w).map(|(_, id)| *id);
    Ok(match (get(CHANGED), get(APPLIED)) {
        (Some(c), a) if Some(c) != a => Some(c),
        _ => None,
    })
}

/// Records `mark` as applied.
pub async fn applied(db: &StorePool, mark: Uuid) -> arsenal_store::Result<()> {
    arsenal_store::query(
        "INSERT INTO compat_xr_state (worker, watermark_id, updated_at) VALUES ($1, $2, now()) \
         ON CONFLICT (worker) DO UPDATE SET watermark_id = EXCLUDED.watermark_id, updated_at = now()",
    )
    .bind(APPLIED)
    .bind(mark)
    .execute(db)
    .await?;
    Ok(())
}

/// An active watch with its assigned policies.
#[derive(Debug, Clone)]
pub struct ActiveWatch {
    pub watch: WatchRef,
    pub policies: Vec<Policy>,
}

/// The active watches with their policies, in name order.
pub async fn active_watches(db: &StorePool) -> arsenal_store::Result<Vec<ActiveWatch>> {
    let watches: Vec<(Uuid, String, Value)> = arsenal_store::query_as(
        "SELECT id, name, resources FROM compat_xr_watches WHERE active = true ORDER BY name",
    )
    .fetch_all(db)
    .await?;
    let mut out = Vec::with_capacity(watches.len());
    for (id, name, resources) in watches {
        let policies: Vec<Policy> = arsenal_store::query_as(
            "SELECT p.id, p.name, p.project_key, p.type, p.description, p.rules, p.author, \
             p.created_at, p.modified_at FROM compat_xr_watch_policies wp \
             JOIN compat_xr_policies p ON p.id = wp.policy_id \
             WHERE wp.watch_id = $1 ORDER BY wp.position, p.name",
        )
        .bind(id)
        .fetch_all(db)
        .await?;
        out.push(ActiveWatch {
            watch: WatchRef {
                id,
                name,
                resources,
            },
            policies,
        });
    }
    Ok(out)
}

/// The ignore rules not deleted (`compat_xr_ignore_rules`, migration
/// 1260); [`evaluate`] skips the expired ones.
pub async fn ignore_rules(db: &StorePool) -> arsenal_store::Result<Vec<IgnoreRule>> {
    let rows: Vec<(Uuid, Value, Option<DateTime<Utc>>)> = arsenal_store::query_as(
        "SELECT id, filters, expires_at FROM compat_xr_ignore_rules \
         WHERE deleted_at IS NULL ORDER BY created_at, id",
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, filters, expires_at)| IgnoreRule {
            id,
            filters,
            expires_at,
        })
        .collect())
}

/// Operational-risk data of `components`, read from the registry metadata
/// (`compat_xr_pkg_meta`, plan task 6.2).
pub async fn op_risk(
    db: &StorePool,
    components: &[ComponentView],
) -> arsenal_store::Result<HashMap<String, OpRisk>> {
    Ok(crate::compat::scan::oprisk::assessments(db, components)
        .await?
        .into_iter()
        .map(|(id, a)| (id, a.op_risk()))
        .collect())
}

/// Whether a watch uses an operational-risk policy (only those need the
/// registry metadata).
pub fn needs_op_risk(watches: &[&ActiveWatch]) -> bool {
    watches.iter().any(|w| {
        w.policies
            .iter()
            .any(|p| Kind::of_policy(&p.policy_type) == Some(Kind::OperationalRisk))
    })
}

/// The repository key and path of a live artifact.
pub async fn artifact_ref(
    db: &StorePool,
    artifact_id: Uuid,
) -> arsenal_store::Result<Option<ArtifactRef>> {
    let row: Option<(String, String)> = arsenal_store::query_as(
        "SELECT r.key, a.path FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         WHERE a.id = $1 AND a.is_deleted = false",
    )
    .bind(artifact_id)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(repo_key, path)| ArtifactRef {
        id: artifact_id,
        repo_key,
        path,
    }))
}

/// Evaluates every active watch covering the artifact and replaces its
/// stored violations. Returns how many it now has.
pub async fn evaluate_artifact(
    db: &StorePool,
    artifact_id: Uuid,
    watches: &[ActiveWatch],
    ignore: &[IgnoreRule],
) -> arsenal_store::Result<usize> {
    let Some(artifact) = artifact_ref(db, artifact_id).await? else {
        return Ok(0);
    };
    let covering: Vec<&ActiveWatch> = watches
        .iter()
        .filter(|w| state::covers(&w.watch.resources, &artifact.repo_key))
        .collect();
    let mut all = Vec::new();
    if !covering.is_empty() {
        let issues = view::issues(db, artifact_id).await?;
        let components = view::components(db, artifact_id).await?;
        let op_risk = if needs_op_risk(&covering) {
            op_risk(db, &components).await?
        } else {
            HashMap::new()
        };
        let now = Utc::now();
        for w in covering {
            all.extend(evaluate(&Input {
                artifact: &artifact,
                issues: &issues,
                components: &components,
                op_risk: &op_risk,
                watch: &w.watch,
                policies: &w.policies,
                ignore_rules: ignore,
                now,
            }));
        }
    }
    store(db, artifact_id, &all).await?;
    Ok(all.len())
}

/// Replaces the stored violations of `artifact_id` by `violations`, keeping
/// the id and `created_at` of rows that stay.
pub async fn store(
    db: &StorePool,
    artifact_id: Uuid,
    violations: &[Violation],
) -> arsenal_store::Result<()> {
    let mut tx = db.begin().await?;
    let mut keep: Vec<Uuid> = Vec::with_capacity(violations.len());
    for v in violations {
        let id: Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_xr_violations (watch_id, policy_id, rule_name, kind, issue_id, \
               artifact_id, components, severity, is_blocking, fail_build, ignore_rule_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
             ON CONFLICT (watch_id, policy_id, rule_name, issue_id, artifact_id) DO UPDATE SET \
               kind = EXCLUDED.kind, components = EXCLUDED.components, \
               severity = EXCLUDED.severity, is_blocking = EXCLUDED.is_blocking, \
               fail_build = EXCLUDED.fail_build, ignore_rule_id = EXCLUDED.ignore_rule_id, \
               updated_at = now() \
             RETURNING id",
        )
        .bind(v.watch_id)
        .bind(v.policy_id)
        .bind(&v.rule_name)
        .bind(v.kind.as_str())
        .bind(&v.issue_id)
        .bind(artifact_id)
        .bind(&v.components)
        .bind(&v.severity)
        .bind(v.is_blocking)
        .bind(v.fail_build)
        .bind(v.ignore_rule_id)
        .fetch_one(&mut *tx)
        .await?;
        keep.push(id);
    }
    arsenal_store::query(
        "DELETE FROM compat_xr_violations WHERE artifact_id = $1 AND NOT (id = ANY($2))",
    )
    .bind(artifact_id)
    .bind(&keep)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Re-evaluates every artifact the worker has seen, in pages.
pub async fn reevaluate_all(db: &StorePool) -> arsenal_store::Result<usize> {
    let watches = active_watches(db).await?;
    let ignore = ignore_rules(db).await?;
    let mut after = Uuid::nil();
    let mut n = 0;
    loop {
        let page: Vec<Uuid> = arsenal_store::query_scalar(
            "SELECT artifact_id FROM compat_xr_artifacts \
             WHERE artifact_id > $1 ORDER BY artifact_id LIMIT 500",
        )
        .bind(after)
        .fetch_all(db)
        .await?;
        let Some(last) = page.last().copied() else {
            break;
        };
        for id in page {
            if let Err(e) = evaluate_artifact(db, id, &watches, &ignore).await {
                tracing::warn!(artifact = %id, error = %e, "compat xray violations not evaluated");
            }
            n += 1;
        }
        after = last;
    }
    // Violations of artifacts deleted since (soft deletes keep the row).
    arsenal_store::query(
        "DELETE FROM compat_xr_violations v WHERE NOT EXISTS (SELECT 1 FROM artifacts a \
         WHERE a.id = v.artifact_id AND a.is_deleted = false)",
    )
    .execute(db)
    .await?;
    Ok(n)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
