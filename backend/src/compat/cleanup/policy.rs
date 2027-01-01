//! Cleanup policy documents (REQ-AF-CLEANUP-001, 003, 011, 017): the three
//! policy kinds and the defaults the original fills into a stored policy.
//!
//! A policy is kept as the client sent it plus derived fields, so this module
//! works on `serde_json::Value` and only ever adds what is missing.

use serde_json::{json, Map, Value};

/// Days a time condition defaults to when a package policy names no
/// condition at all (two years, REQ-AF-CLEANUP-003).
pub const DEFAULT_CONDITION_DAYS: i64 = 730;

/// The policy kinds and their path segment under `$CU/<kind>/policies`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyKind {
    Package,
    Build,
    ReleaseBundle,
}

impl PolicyKind {
    /// The kind a `$CU/<segment>/policies` path names.
    pub fn from_segment(segment: &str) -> Option<Self> {
        match segment {
            "packages" => Some(Self::Package),
            "builds" => Some(Self::Build),
            "bundles" => Some(Self::ReleaseBundle),
            _ => None,
        }
    }

    /// The path segment.
    pub fn segment(self) -> &'static str {
        match self {
            Self::Package => "packages",
            Self::Build => "builds",
            Self::ReleaseBundle => "bundles",
        }
    }

    /// The document's `itemType` (and the `compat_cu_policies.item_type`).
    pub fn item_type(self) -> &'static str {
        match self {
            Self::Package => "package",
            Self::Build => "build",
            Self::ReleaseBundle => "releaseBundle",
        }
    }
}

/// The time conditions as (days field, months field) pairs.
const TIME_CONDITIONS: [(&str, &str); 2] = [
    ("createdBeforeInDays", "createdBeforeInMonths"),
    ("lastDownloadedBeforeInDays", "lastDownloadedBeforeInMonths"),
];

/// Whether `v` is a JSON value that counts as "given": not null, not an
/// empty array or object.
fn given(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(_) => true,
    }
}

/// Whether the search criteria name any condition field at all (time,
/// `keepLastNVersions`, properties or a version filter other than the
/// `["**"]` default). With none, a package policy gets the 730-day defaults.
pub fn names_any_condition(criteria: &Map<String, Value>) -> bool {
    let time = TIME_CONDITIONS
        .iter()
        .any(|(d, m)| given(criteria.get(*d)) || given(criteria.get(*m)));
    let versions = match criteria.get("includedPackageVersions") {
        Some(Value::Array(a)) => !(a.len() == 1 && a[0] == "**") && !a.is_empty(),
        _ => false,
    };
    time || versions
        || given(criteria.get("keepLastNVersions"))
        || given(criteria.get("includedProperties"))
        || given(criteria.get("excludedProperties"))
        || given(criteria.get("excludedPackageVersions"))
}

/// Months for a day count: days divided by 30, rounded up.
pub fn months_of(days: i64) -> i64 {
    if days <= 0 {
        0
    } else {
        (days + 29) / 30
    }
}

/// Fill the derived pair of each time condition: months from days, or days
/// (30 × months) when only months were sent. A field the client sent is
/// never overwritten.
fn derive_time_pairs(c: &mut Map<String, Value>) {
    for (d, m) in TIME_CONDITIONS {
        let days = c.get(d).and_then(Value::as_i64);
        let months = c.get(m).and_then(Value::as_i64);
        match (days, months) {
            (Some(days), None) => {
                c.insert(m.into(), json!(months_of(days)));
            }
            (None, Some(months)) => {
                c.insert(d.into(), json!(months.saturating_mul(30)));
            }
            _ => {}
        }
    }
}

fn default_field(o: &mut Map<String, Value>, key: &str, value: Value) {
    if o.get(key).is_none_or(Value::is_null) {
        o.insert(key.to_string(), value);
    }
}

/// The stored form of a policy document: every field sent, plus `itemType`
/// of the kind, `enabled`/`skipTrashcan` `false`, for builds
/// `deleteArtifacts` `false`, and in `searchCriteria` `includeAllStages`
/// `true` and both forms of each time condition. A package policy also gets
/// `includedPackageVersions` `["**"]`, `excludedPackageVersions` `[]` and,
/// when it names no condition at all, 730 days for both time conditions and
/// `keepLastNVersions` `0`. A non-object document is returned unchanged
/// (validation refuses it).
pub fn with_defaults(kind: PolicyKind, doc: Value) -> Value {
    let Value::Object(mut o) = doc else {
        return doc;
    };
    default_field(&mut o, "itemType", json!(kind.item_type()));
    default_field(&mut o, "enabled", json!(false));
    default_field(&mut o, "skipTrashcan", json!(false));
    if kind == PolicyKind::Build {
        default_field(&mut o, "deleteArtifacts", json!(false));
    }
    let mut c = match o.remove("searchCriteria") {
        Some(Value::Object(c)) => c,
        Some(other) => {
            // Not an object: keep it as sent for validation to refuse.
            o.insert("searchCriteria".into(), other);
            return Value::Object(o);
        }
        None => Map::new(),
    };
    if kind == PolicyKind::Package && !names_any_condition(&c) {
        for (d, _) in TIME_CONDITIONS {
            c.insert(d.into(), json!(DEFAULT_CONDITION_DAYS));
        }
        c.insert("keepLastNVersions".into(), json!(0));
    }
    derive_time_pairs(&mut c);
    default_field(&mut c, "includeAllStages", json!(true));
    if kind == PolicyKind::Package {
        default_field(&mut c, "includedPackageVersions", json!(["**"]));
        default_field(&mut c, "excludedPackageVersions", json!([]));
    }
    o.insert("searchCriteria".into(), Value::Object(c));
    Value::Object(o)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn crit(v: &Value) -> &Map<String, Value> {
        v["searchCriteria"].as_object().unwrap()
    }

    #[test]
    fn kinds_round_trip() {
        for k in [
            PolicyKind::Package,
            PolicyKind::Build,
            PolicyKind::ReleaseBundle,
        ] {
            assert_eq!(PolicyKind::from_segment(k.segment()), Some(k));
        }
        assert_eq!(PolicyKind::from_segment("artifacts"), None);
        assert_eq!(PolicyKind::ReleaseBundle.item_type(), "releaseBundle");
    }

    #[test]
    fn months_round_up() {
        assert_eq!(months_of(30), 1);
        assert_eq!(months_of(31), 2);
        assert_eq!(months_of(60), 2);
        assert_eq!(months_of(3650), 122);
        assert_eq!(months_of(1), 1);
        assert_eq!(months_of(0), 0);
    }

    /// REQ-AF-CLEANUP-001: every field echoed, derived fields added.
    #[test]
    fn package_policy_echoes_and_derives() {
        let doc = json!({"key":"k","description":"d","cronExp":"0 0 2 * * ?",
            "durationInMinutes":60,"searchCriteria":{"packageTypes":["npm"],
            "repos":["r-*"],"excludedRepos":["x"],"includedPackages":["**"],
            "excludedPackages":["foo"],"includeAllProjects":true,
            "createdBeforeInDays":30,"lastDownloadedBeforeInDays":60,
            "keepLastNVersions":2,"includedProperties":{"a":["b"]},
            "excludedProperties":{"keep":["yes"]}}});
        let out = with_defaults(PolicyKind::Package, doc);
        assert_eq!(out["itemType"], "package");
        assert_eq!(out["enabled"], false);
        assert_eq!(out["skipTrashcan"], false);
        assert_eq!(out["description"], "d");
        assert_eq!(out["durationInMinutes"], 60);
        assert!(out.get("deleteArtifacts").is_none());
        let c = crit(&out);
        assert_eq!(c["createdBeforeInDays"], 30);
        assert_eq!(c["createdBeforeInMonths"], 1);
        assert_eq!(c["lastDownloadedBeforeInDays"], 60);
        assert_eq!(c["lastDownloadedBeforeInMonths"], 2);
        assert_eq!(c["keepLastNVersions"], 2);
        assert_eq!(c["includeAllStages"], true);
        assert_eq!(c["includedPackageVersions"], json!(["**"]));
        assert_eq!(c["excludedPackageVersions"], json!([]));
        assert_eq!(c["excludedProperties"], json!({"keep":["yes"]}));
    }

    /// REQ-AF-CLEANUP-003: no condition at all → 730/730 and keep 0.
    #[test]
    fn no_condition_gets_two_years() {
        let doc = json!({"key":"k","searchCriteria":{"packageTypes":["npm"],
            "repos":["r-*"],"includedPackages":["**"],"includeAllProjects":true}});
        let out = with_defaults(PolicyKind::Package, doc);
        let c = crit(&out);
        assert_eq!(c["createdBeforeInDays"], 730);
        assert_eq!(c["lastDownloadedBeforeInDays"], 730);
        assert_eq!(c["createdBeforeInMonths"], 25);
        assert_eq!(c["keepLastNVersions"], 0);
    }

    /// keepLastNVersions alone or properties alone are conditions: no
    /// time defaults are added.
    #[test]
    fn a_lone_condition_gets_no_time_default() {
        for extra in [
            json!({"keepLastNVersions":3}),
            json!({"includedProperties":{"m":["del"]}}),
            json!({"includedPackageVersions":["1.*"]}),
        ] {
            let mut c = json!({"packageTypes":["npm"],"includeAllProjects":true});
            c.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let out = with_defaults(PolicyKind::Package, json!({"key":"k","searchCriteria":c}));
            let c = crit(&out);
            assert!(c.get("createdBeforeInDays").is_none(), "{c:?}");
            assert!(c.get("lastDownloadedBeforeInDays").is_none(), "{c:?}");
        }
        // The `["**"]` default itself is no condition.
        let c = json!({"includedPackageVersions":["**"],"excludedPackageVersions":[]});
        assert!(!names_any_condition(c.as_object().unwrap()));
        // An explicit 0 still names the condition (validation refuses it).
        let c = json!({"createdBeforeInDays":0});
        assert!(names_any_condition(c.as_object().unwrap()));
    }

    /// REQ-AF-CLEANUP-017: months only → days = 30 × months.
    #[test]
    fn months_fill_days() {
        let out = with_defaults(
            PolicyKind::Package,
            json!({"key":"k","searchCriteria":{"createdBeforeInMonths":3}}),
        );
        let c = crit(&out);
        assert_eq!(c["createdBeforeInDays"], 90);
        assert_eq!(c["createdBeforeInMonths"], 3);
        assert!(c.get("lastDownloadedBeforeInDays").is_none());
    }

    /// REQ-AF-CLEANUP-011: builds get `deleteArtifacts` false and no
    /// package-only defaults.
    #[test]
    fn build_policy_defaults() {
        let out = with_defaults(
            PolicyKind::Build,
            json!({"key":"b","searchCriteria":{"includeAllProjects":true,
                "includedBuilds":[{"name":"x","projectKey":""}],"createdBeforeInDays":30}}),
        );
        assert_eq!(out["itemType"], "build");
        assert_eq!(out["deleteArtifacts"], false);
        assert_eq!(out["skipTrashcan"], false);
        assert_eq!(out["enabled"], false);
        let c = crit(&out);
        assert_eq!(c["createdBeforeInMonths"], 1);
        assert!(c.get("includedPackageVersions").is_none());
        assert!(c.get("keepLastNVersions").is_none());
    }

    #[test]
    fn bundle_policy_defaults_and_sent_values_win() {
        let out = with_defaults(
            PolicyKind::ReleaseBundle,
            json!({"key":"b","enabled":true,"itemType":"x","searchCriteria":{
                "createdBeforeInDays":3650,"includeAllStages":false}}),
        );
        assert_eq!(out["itemType"], "x", "sent values are echoed");
        assert_eq!(out["enabled"], true);
        assert!(out.get("deleteArtifacts").is_none());
        let c = crit(&out);
        assert_eq!(c["createdBeforeInMonths"], 122);
        assert_eq!(c["includeAllStages"], false);
    }

    #[test]
    fn odd_documents_pass_through() {
        assert_eq!(with_defaults(PolicyKind::Package, json!([1])), json!([1]));
        let out = with_defaults(PolicyKind::Package, json!({"searchCriteria":"x"}));
        assert_eq!(out["searchCriteria"], "x");
        assert_eq!(out["enabled"], false);
        // A missing searchCriteria is created with the defaults.
        let out = with_defaults(PolicyKind::Package, json!({"key":"k"}));
        assert_eq!(crit(&out)["createdBeforeInDays"], 730);
    }
}
