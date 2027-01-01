//! Cleanup policy validation (REQ-AF-CLEANUP-002, 010, 017): the `400`
//! refusals the original gives for a policy document, checked on the
//! document as the client sent it (before [`super::policy::with_defaults`]).
//!
//! The checks are pure: what needs the database (the explicit repositories a
//! package policy names, the existing bundle names) is looked up by the
//! handler first and passed in as [`Known`]. [`explicit_repos`] tells it
//! which repository keys to look up.

use std::collections::HashMap;
use std::str::FromStr;

use axum::http::StatusCode;
use chrono::{TimeZone, Utc};
use serde_json::{Map, Value};

use super::model::{check_package_type, format_of};
use super::policy::PolicyKind;
use crate::compat::aql::parser::wildcard;
use crate::models::repository::RepositoryFormat;

/// A refusal: the status and the error message.
pub type Refusal = (StatusCode, String);

/// The longest `description` a policy may carry.
pub const MAX_DESCRIPTION: usize = 256;

/// The shortest interval between two firings of a policy's `cronExp`.
pub const MIN_CRON_INTERVAL_HOURS: i64 = 6;

/// Message for a missing or blank key.
pub const KEY_MISSING: &str = "Incorrect policy key value";

/// Message for a policy that names no project.
pub const NO_PROJECT: &str =
    "Invalid policy: At least one project should be included or all projects should be included";

/// Whether the call creates a policy or replaces an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Create,
    Update,
}

/// A repository named explicitly in a package policy's `repos`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownRepo {
    /// Local or federated: a repository that holds packages a policy can
    /// clean. Remote and virtual repositories count as missing.
    pub hosts_packages: bool,
    pub format: RepositoryFormat,
}

/// What the database knows, looked up by the handler before validation.
#[derive(Debug, Default, Clone)]
pub struct Known {
    /// The explicit `repos` entries that exist, by key.
    pub repos: HashMap<String, KnownRepo>,
    /// The names of the existing (live) release bundles.
    pub bundle_names: Vec<String>,
}

fn bad(message: impl Into<String>) -> Refusal {
    (StatusCode::BAD_REQUEST, message.into())
}

fn is_wildcard(s: &str) -> bool {
    s.contains('*') || s.contains('?')
}

fn strings(v: Option<&Value>) -> Vec<&str> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// The non-wildcard `repos` entries of a policy document, the keys the
/// handler must look up for [`Known::repos`].
pub fn explicit_repos(doc: &Value) -> Vec<String> {
    strings(doc.pointer("/searchCriteria/repos"))
        .into_iter()
        .filter(|r| !is_wildcard(r))
        .map(str::to_string)
        .collect()
}

/// Validate a policy document for `path_key`. `Ok` means it may be stored
/// (after [`super::policy::with_defaults`]).
pub fn validate(
    kind: PolicyKind,
    mode: Mode,
    path_key: &str,
    doc: &Value,
    known: &Known,
) -> Result<(), Refusal> {
    let Value::Object(o) = doc else {
        return Err(bad("Invalid policy: the body must be a JSON object"));
    };
    check_key(path_key, o)?;
    if mode == Mode::Create && o.get("enabled").and_then(Value::as_bool) == Some(true) {
        return Err(bad(
            "Invalid policy: a policy is created disabled, use the enablement endpoint",
        ));
    }
    if let Some(d) = o.get("description").and_then(Value::as_str) {
        if d.chars().count() > MAX_DESCRIPTION {
            return Err(bad(format!(
                "Invalid policy: description must not exceed {MAX_DESCRIPTION} characters"
            )));
        }
    }
    if let Some(cron) = o.get("cronExp") {
        match cron {
            Value::Null => {}
            Value::String(s) if s.trim().is_empty() => {}
            Value::String(s) => check_cron(s)?,
            _ => return Err(bad("Invalid cron expression")),
        }
    }
    let empty = Map::new();
    let c = match o.get("searchCriteria") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(c)) => c,
        Some(_) => return Err(bad("Invalid policy: searchCriteria must be an object")),
    };
    check_projects(c)?;
    match kind {
        PolicyKind::Package => check_package_criteria(c, known)?,
        PolicyKind::ReleaseBundle => check_bundles(c, known)?,
        PolicyKind::Build => {}
    }
    check_conditions(c)
}

/// The body key must be present and equal the path key.
fn check_key(path_key: &str, o: &Map<String, Value>) -> Result<(), Refusal> {
    match o.get("key").and_then(Value::as_str).map(str::trim) {
        None | Some("") => Err(bad(KEY_MISSING)),
        Some(k) if k != path_key => Err(bad(format!(
            "{KEY_MISSING}: the policy key '{k}' does not match the path key '{path_key}'"
        ))),
        Some(_) => Ok(()),
    }
}

/// Quartz-style cron (`0 0 2 * * ?`): it must parse and must not fire more
/// often than every [`MIN_CRON_INTERVAL_HOURS`] hours.
pub fn check_cron(expr: &str) -> Result<(), Refusal> {
    let normalized = crate::services::scheduler_service::normalize_cron_expression(expr);
    let schedule = cron::Schedule::from_str(&normalized)
        .map_err(|_| bad(format!("Invalid cron expression '{expr}'")))?;
    // A fixed start keeps the check deterministic; a year of firings covers
    // every month and weekday pattern.
    let start = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
    let firings: Vec<_> = schedule.after(&start).take(400).collect();
    let too_often = firings
        .windows(2)
        .any(|w| (w[1] - w[0]).num_seconds() < MIN_CRON_INTERVAL_HOURS * 3600);
    if too_often {
        return Err(bad(format!(
            "Invalid cron expression '{expr}': a policy may run at most once every {MIN_CRON_INTERVAL_HOURS} hours"
        )));
    }
    Ok(())
}

/// `includeAllProjects` true, or at least one project listed.
fn check_projects(c: &Map<String, Value>) -> Result<(), Refusal> {
    let all = c.get("includeAllProjects").and_then(Value::as_bool) == Some(true);
    let listed = !strings(c.get("includedProjects")).is_empty();
    if all || listed {
        Ok(())
    } else {
        Err(bad(NO_PROJECT))
    }
}

/// Package types, `keepLastNVersions` on `generic`, and the explicit
/// repositories.
fn check_package_criteria(c: &Map<String, Value>, known: &Known) -> Result<(), Refusal> {
    let types = match c.get("packageTypes") {
        Some(Value::Array(a)) if !a.is_empty() => a,
        _ => return Err(bad("Invalid policy: packageTypes is required")),
    };
    let mut formats = Vec::new();
    for t in types {
        let name = t
            .as_str()
            .ok_or_else(|| bad("invalid packageType: packageTypes holds names"))?;
        let t = check_package_type(name).map_err(bad)?;
        if t == "generic"
            && c.get("keepLastNVersions")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                > 0
        {
            return Err(bad(
                "Invalid policy: keepLastNVersions is not supported for package type 'generic'",
            ));
        }
        formats.extend(format_of(t));
    }
    for r in strings(c.get("repos"))
        .into_iter()
        .filter(|r| !is_wildcard(r))
    {
        match known.repos.get(r) {
            Some(k) if k.hosts_packages => {
                if !formats.contains(&k.format) {
                    return Err(bad(format!(
                        "Invalid policy: repository '{r}' does not match the policy package types"
                    )));
                }
            }
            _ => {
                return Err(bad(format!(
                    "Invalid policy: repository '{r}' does not exist or is not a local repository"
                )))
            }
        }
    }
    Ok(())
}

/// Each `releaseBundles[].name` must match an existing bundle (`**` always
/// matches).
fn check_bundles(c: &Map<String, Value>, known: &Known) -> Result<(), Refusal> {
    let Some(list) = c.get("releaseBundles").and_then(Value::as_array) else {
        return Ok(());
    };
    for b in list {
        let name = b.get("name").and_then(Value::as_str).unwrap_or("");
        if name == "**" {
            continue;
        }
        if name.is_empty() || !known.bundle_names.iter().any(|n| wildcard(name, n)) {
            return Err(bad(format!(
                "Invalid policy: release bundle '{name}' does not match any release bundle"
            )));
        }
    }
    Ok(())
}

/// A time condition sent as `0` needs another condition next to it.
fn check_conditions(c: &Map<String, Value>) -> Result<(), Refusal> {
    const TIME: [&str; 4] = [
        "createdBeforeInDays",
        "createdBeforeInMonths",
        "lastDownloadedBeforeInDays",
        "lastDownloadedBeforeInMonths",
    ];
    let zero_time = TIME
        .iter()
        .any(|f| c.get(*f).and_then(Value::as_i64) == Some(0));
    if !zero_time {
        return Ok(());
    }
    let positive_time = TIME
        .iter()
        .any(|f| c.get(*f).and_then(Value::as_i64).unwrap_or(0) > 0);
    let non_empty = |f: &str| match c.get(f) {
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(m)) => !m.is_empty(),
        _ => false,
    };
    let versions = match c.get("includedPackageVersions") {
        Some(Value::Array(a)) => !a.is_empty() && !(a.len() == 1 && a[0] == "**"),
        _ => false,
    };
    let other = positive_time
        || c.get("keepLastNVersions")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            > 0
        || non_empty("includedProperties")
        || non_empty("excludedProperties")
        || non_empty("excludedPackageVersions")
        || versions;
    if other {
        Ok(())
    } else {
        Err(bad(
            "Invalid policy: at least one condition must be defined (time, version or property)",
        ))
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pkg(key: &str, extra: Value) -> Value {
        let mut c = json!({"packageTypes":["generic"],"repos":["afc-none-*"],
            "includedPackages":["**"],"includeAllProjects":true,"createdBeforeInDays":3650});
        for (k, v) in extra.as_object().unwrap() {
            c[k] = v.clone();
        }
        json!({"key": key, "itemType":"package", "searchCriteria": c})
    }

    fn check(doc: &Value, known: &Known) -> Result<(), Refusal> {
        validate(PolicyKind::Package, Mode::Create, "k", doc, known)
    }

    fn refused(doc: &Value, known: &Known) -> String {
        let (s, m) = check(doc, known).unwrap_err();
        assert_eq!(s, StatusCode::BAD_REQUEST);
        m
    }

    fn known_npm(key: &str, hosts: bool) -> Known {
        let mut k = Known::default();
        k.repos.insert(
            key.into(),
            KnownRepo {
                hosts_packages: hosts,
                format: RepositoryFormat::Npm,
            },
        );
        k
    }

    #[test]
    fn a_valid_package_policy_passes() {
        let k = Known::default();
        assert!(check(&pkg("k", json!({})), &k).is_ok());
        let mut d = pkg("k", json!({}));
        d["cronExp"] = json!("0 0 2 * * ?");
        d["description"] = json!("x".repeat(256));
        assert!(check(&d, &k).is_ok());
    }

    /// REQ-AF-CLEANUP-002 / 017: key missing or different from the path.
    #[test]
    fn key_checks() {
        let k = Known::default();
        assert_eq!(refused(&json!({}), &k), KEY_MISSING);
        assert_eq!(refused(&pkg(" ", json!({})), &k), KEY_MISSING);
        assert!(refused(&pkg("other", json!({})), &k).starts_with(KEY_MISSING));
        let (s, _) = validate(PolicyKind::Package, Mode::Create, "k", &json!([1]), &k).unwrap_err();
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn enabled_only_refused_on_create() {
        let k = Known::default();
        let mut d = pkg("k", json!({}));
        d["enabled"] = json!(true);
        assert!(refused(&d, &k).contains("disabled"));
        assert!(validate(PolicyKind::Package, Mode::Update, "k", &d, &k).is_ok());
        d["enabled"] = json!(false);
        assert!(check(&d, &k).is_ok());
    }

    #[test]
    fn cron_checks() {
        assert!(check_cron("0 0 2 * * ?").is_ok());
        assert!(check_cron("0 0 */6 * * ?").is_ok());
        assert!(check_cron("0 0 0 ? * MON").is_ok());
        assert!(check_cron("nonsense").is_err());
        assert!(check_cron("0 0 * * * ?").unwrap_err().1.contains("6 hours"));
        assert!(check_cron("0 0 2,3 * * ?").is_err());
        let k = Known::default();
        let mut d = pkg("k", json!({}));
        d["cronExp"] = json!("nonsense");
        assert!(refused(&d, &k).contains("cron"));
        d["cronExp"] = json!("");
        assert!(check(&d, &k).is_ok());
        d["cronExp"] = json!(5);
        assert!(refused(&d, &k).contains("cron"));
    }

    #[test]
    fn description_limit() {
        let mut d = pkg("k", json!({}));
        d["description"] = json!("x".repeat(257));
        assert!(refused(&d, &Known::default()).contains("description"));
    }

    #[test]
    fn package_types() {
        let k = Known::default();
        let mut d = pkg("k", json!({}));
        d["searchCriteria"]
            .as_object_mut()
            .unwrap()
            .remove("packageTypes");
        assert!(refused(&d, &k).contains("packageTypes"));
        assert!(refused(&pkg("k", json!({"packageTypes":[]})), &k).contains("packageTypes"));
        assert!(refused(&pkg("k", json!({"packageTypes":["bogus"]})), &k)
            .contains("invalid packageType"));
        assert!(refused(&pkg("k", json!({"packageTypes":["vcs"]})), &k).contains("not configured"));
        assert!(refused(&pkg("k", json!({"packageTypes":[1]})), &k).contains("packageType"));
    }

    #[test]
    fn keep_last_on_generic() {
        let k = Known::default();
        assert!(refused(&pkg("k", json!({"keepLastNVersions":2})), &k).contains("generic"));
        assert!(check(&pkg("k", json!({"keepLastNVersions":0})), &k).is_ok());
        assert!(check(
            &pkg("k", json!({"packageTypes":["npm"],"keepLastNVersions":2})),
            &k
        )
        .is_ok());
    }

    #[test]
    fn explicit_repositories() {
        let d = pkg("k", json!({"packageTypes":["npm"],"repos":["r1","w-*"]}));
        assert_eq!(explicit_repos(&d), vec!["r1".to_string()]);
        // missing
        assert!(refused(&d, &Known::default()).contains("does not exist"));
        // remote / virtual
        assert!(refused(&d, &known_npm("r1", false)).contains("does not exist"));
        // present and matching
        assert!(check(&d, &known_npm("r1", true)).is_ok());
        // type mismatch
        let d = pkg("k", json!({"packageTypes":["maven"],"repos":["r1"]}));
        assert!(refused(&d, &known_npm("r1", true)).contains("does not match"));
        // a type with no fork format only matches wildcards
        let d = pkg("k", json!({"packageTypes":["nix"],"repos":["r1"]}));
        assert!(refused(&d, &known_npm("r1", true)).contains("does not match"));
        // docker and oci share the fork format
        let mut kd = Known::default();
        kd.repos.insert(
            "d".into(),
            KnownRepo {
                hosts_packages: true,
                format: RepositoryFormat::Docker,
            },
        );
        assert!(check(
            &pkg("k", json!({"packageTypes":["oci"],"repos":["d"]})),
            &kd
        )
        .is_ok());
    }

    /// REQ-AF-CLEANUP-017: projects.
    #[test]
    fn projects() {
        let k = Known::default();
        assert_eq!(
            refused(&pkg("k", json!({"includeAllProjects":false})), &k),
            NO_PROJECT
        );
        assert!(check(
            &pkg(
                "k",
                json!({"includeAllProjects":false,"includedProjects":["p"]})
            ),
            &k
        )
        .is_ok());
        let d = json!({"key":"k","searchCriteria":{"packageTypes":["generic"]}});
        assert_eq!(refused(&d, &k), NO_PROJECT);
        assert_eq!(refused(&json!({"key":"k"}), &k), NO_PROJECT);
        let d = json!({"key":"k","searchCriteria":"x"});
        assert!(refused(&d, &k).contains("searchCriteria"));
    }

    #[test]
    fn zero_time_condition_needs_another() {
        let k = Known::default();
        assert!(refused(&pkg("k", json!({"createdBeforeInDays":0})), &k)
            .contains("at least one condition"));
        let others = [
            json!({"createdBeforeInDays":0,"lastDownloadedBeforeInDays":5}),
            json!({"createdBeforeInDays":0,"packageTypes":["npm"],"keepLastNVersions":1}),
            json!({"createdBeforeInDays":0,"includedProperties":{"a":["b"]}}),
            json!({"createdBeforeInDays":0,"excludedProperties":{"a":["b"]}}),
            json!({"createdBeforeInDays":0,"includedPackageVersions":["1.*"]}),
            json!({"createdBeforeInDays":0,"excludedPackageVersions":["1.0"]}),
        ];
        for o in others {
            assert!(check(&pkg("k", o.clone()), &k).is_ok(), "{o}");
        }
        assert!(refused(
            &pkg(
                "k",
                json!({"createdBeforeInDays":0,"includedPackageVersions":["**"]})
            ),
            &k
        )
        .contains("condition"));
    }

    /// REQ-AF-CLEANUP-010: bundle names must match an existing bundle.
    #[test]
    fn bundle_names() {
        let doc = |name: &str| {
            json!({"key":"k","itemType":"releaseBundle","searchCriteria":{
                "includeAllProjects":true,"releaseBundles":[{"name":name,"projectKey":""}],
                "createdBeforeInDays":3650}})
        };
        let v = |d: &Value, k: &Known| validate(PolicyKind::ReleaseBundle, Mode::Create, "k", d, k);
        let mut k = Known::default();
        assert!(v(&doc("**"), &k).is_ok());
        assert!(v(&doc("afc-none-*"), &k).is_err());
        assert!(v(&doc(""), &k).is_err());
        k.bundle_names.push("app".into());
        assert!(v(&doc("ap*"), &k).is_ok());
        assert!(v(&doc("app"), &k).is_ok());
        assert!(v(&doc("other"), &k).is_err());
        assert!(v(
            &json!({"key":"k","searchCriteria":{"includeAllProjects":true}}),
            &k
        )
        .is_ok());
    }

    /// REQ-AF-CLEANUP-011: build names need not exist; no package checks.
    #[test]
    fn builds_skip_package_checks() {
        let d = json!({"key":"k","itemType":"build","searchCriteria":{
            "includeAllProjects":true,"includedBuilds":[{"name":"nope","projectKey":""}],
            "createdBeforeInDays":30}});
        assert!(validate(PolicyKind::Build, Mode::Create, "k", &d, &Known::default()).is_ok());
    }
}
