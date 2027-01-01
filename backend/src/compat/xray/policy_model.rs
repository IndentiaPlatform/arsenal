//! Xray policy wire rules (plan task 1.2), pure functions only.
//!
//! - [`validate`] binds and checks a create/update body and returns the rules
//!   to store: criteria as given (`min_severity` capitalised), actions as given
//!   minus the binary-schema-only keys the original accepts and drops
//!   (`violation_severity`, `fail_build_config`, `fail_pull_request`,
//!   `emails`; rule-level `banned_targets`), and `custom_severity` taken from
//!   `op_risk_custom.risk` (REQ-XRAY-POLICIES-002/003/004/007/063, REQ-SCAN-030/035).
//! - [`v2_actions`] is the v2 view of a stored rule's actions
//!   (REQ-XRAY-POLICIES-061/062/084): `false`/`0`/empty values are left out
//!   and the release-bundle block actions are mirrored between their boolean
//!   and object forms.
//! - [`v1_actions`] is the legacy subset (REQ-XRAY-POLICIES-064, REQ-SCAN-031):
//!   `block_download{active,unscanned,grace_period_days}` always, plus
//!   `fail_build`, `mails` and `custom_severity`.
//! - [`Policy::v2_doc`] / [`Policy::v1_doc`] assemble the reads
//!   (REQ-XRAY-POLICIES-001/060/076).

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::compat::error::XrayError;
use crate::compat::xray::wire::{BodyError, PARSE_REQUEST};
use axum::http::StatusCode;

/// The policy types the API accepts.
pub const TYPES: &[&str] = &["security", "license", "operational_risk"];

/// Action keys of the binary schema that are accepted and dropped
/// (REQ-XRAY-POLICIES-062/063).
const DROPPED_ACTIONS: &[&str] = &[
    "violation_severity",
    "fail_build_config",
    "fail_pull_request",
    "emails",
];

/// Action keys that must be objects when present (anything else does not
/// bind: `400 Failed to parse request`).
const OBJECT_ACTIONS: &[&str] = &[
    "block_download",
    "block_promotion",
    "block_distribution",
    "fail_build_config",
    "fail_pull_request",
];

/// Action keys that must be booleans when present.
const BOOL_ACTIONS: &[&str] = &[
    "fail_build",
    "create_ticket_enabled",
    "notify_deployer",
    "notify_watch_recipients",
    "block_release_bundle_distribution",
    "block_release_bundle_promotion",
];

/// The `min_severity` values (case-insensitive) and their stored form.
const SEVERITIES: &[(&str, &str)] = &[
    ("critical", "Critical"),
    ("high", "High"),
    ("medium", "Medium"),
    ("low", "Low"),
    ("all severities", "All Severities"),
];

/// `400 {"error":"Found Invalid Policy: <msg>"}`.
pub fn invalid(msg: impl AsRef<str>) -> XrayError {
    XrayError::new(
        StatusCode::BAD_REQUEST,
        format!("Found Invalid Policy: {}", msg.as_ref()),
    )
}

fn unbound() -> XrayError {
    BodyError::Request.to_error()
}

/// A validated create/update body.
#[derive(Debug, Clone, PartialEq)]
pub struct PolicyInput {
    pub name: String,
    pub policy_type: String,
    pub description: Option<String>,
    pub rules: Vec<Value>,
}

/// Binds and validates `body`; `path_name` (update) wins over the body's name.
pub fn validate(
    body: &Map<String, Value>,
    path_name: Option<&str>,
) -> Result<PolicyInput, XrayError> {
    let name = match (path_name, body.get("name")) {
        (Some(n), Some(Value::String(_)) | None | Some(Value::Null)) => n.to_string(),
        (None, Some(Value::String(n))) => n.clone(),
        (None, None | Some(Value::Null)) => String::new(),
        _ => return Err(unbound()),
    };
    let description = match body.get("description") {
        None | Some(Value::Null) => None,
        Some(Value::String(d)) => Some(d.clone()),
        _ => return Err(unbound()),
    };
    let policy_type = match body.get("type") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(t)) => t.clone(),
        _ => return Err(unbound()),
    };
    let raw_rules = match body.get("rules") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(r)) => r.clone(),
        _ => return Err(unbound()),
    };
    // Shape first: a rule that does not bind fails before the semantic checks.
    for rule in &raw_rules {
        check_rule_shape(rule)?;
    }
    if name.trim().is_empty() {
        return Err(invalid("Policy name is empty"));
    }
    if !TYPES.contains(&policy_type.as_str()) {
        return Err(invalid(format!(
            "Policy {name} type {policy_type} is invalid"
        )));
    }
    if raw_rules.is_empty() {
        return Err(invalid(format!("Policy {name} rules are empty")));
    }
    let rules = raw_rules
        .iter()
        .enumerate()
        .map(|(i, r)| normalize_rule(&policy_type, i, r))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PolicyInput {
        name,
        policy_type,
        description,
        rules,
    })
}

fn check_rule_shape(rule: &Value) -> Result<(), XrayError> {
    let Value::Object(rule) = rule else {
        return Err(unbound());
    };
    match rule.get("name") {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        _ => return Err(unbound()),
    }
    match rule.get("priority") {
        None | Some(Value::Null) | Some(Value::Number(_)) => {}
        _ => return Err(unbound()),
    }
    for key in ["criteria", "actions"] {
        match rule.get(key) {
            None | Some(Value::Null) | Some(Value::Object(_)) => {}
            _ => return Err(unbound()),
        }
    }
    if let Some(Value::Object(actions)) = rule.get("actions") {
        for (k, v) in actions {
            let ok = if OBJECT_ACTIONS.contains(&k.as_str()) {
                v.is_object() || v.is_null()
            } else if BOOL_ACTIONS.contains(&k.as_str()) {
                v.is_boolean() || v.is_null()
            } else if k == "build_failure_grace_period_in_days" {
                v.is_number() || v.is_null()
            } else if k == "mails" || k == "emails" {
                v.is_array() || v.is_null()
            } else if k == "custom_severity" {
                v.is_string() || v.is_null()
            } else if k == "webhooks" {
                // A list of names; an object entry answers `415`
                // (REQ-XRAY-POLICIES-075).
                let names = match v {
                    Value::Null => true,
                    Value::Array(a) => a.iter().all(Value::is_string),
                    _ => false,
                };
                if !names {
                    return Err(BodyError::Request415.to_error());
                }
                true
            } else {
                true
            };
            if !ok {
                return Err(unbound());
            }
        }
    }
    Ok(())
}

/// Capitalised `min_severity`, or `None` for an unknown value.
pub fn severity(value: &str) -> Option<&'static str> {
    let v = value.trim().to_ascii_lowercase();
    SEVERITIES.iter().find(|(k, _)| *k == v).map(|(_, s)| *s)
}

/// `"high"` → `"High"`.
fn capitalise(value: &str) -> String {
    let lower = value.trim().to_ascii_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(c) => c.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn normalize_rule(policy_type: &str, index: usize, rule: &Value) -> Result<Value, XrayError> {
    let rule = rule.as_object().cloned().unwrap_or_default();
    let name = rule
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let priority = rule
        .get("priority")
        .cloned()
        .filter(Value::is_number)
        .unwrap_or_else(|| json!(index + 1));
    let mut criteria = match rule.get("criteria") {
        Some(Value::Object(c)) => c.clone(),
        _ => Map::new(),
    };
    if criteria.is_empty() {
        return Err(invalid(format!("rule {name} has empty criteria")));
    }
    let mut actions = match rule.get("actions") {
        Some(Value::Object(a)) => a.clone(),
        _ => Map::new(),
    };
    for k in DROPPED_ACTIONS {
        actions.remove(*k);
    }
    match policy_type {
        "security" => {
            if criteria.contains_key("min_severity") && criteria.contains_key("cvss_range") {
                return Err(invalid(format!(
                    "rule {name} has conflicting security criteria"
                )));
            }
            if truthy(criteria.get("applicable_cves_only")) {
                return Err(invalid(
                    "your current JFrog license does not support creating contextual analysis policies",
                ));
            }
            if let Some(v) = criteria.get("min_severity") {
                let s = v
                    .as_str()
                    .and_then(severity)
                    .ok_or_else(|| invalid(format!("rule {name} has invalid min_severity")))?;
                criteria.insert("min_severity".into(), json!(s));
            }
            if let Some(range) = criteria.get("cvss_range") {
                let from = range.get("from").and_then(Value::as_f64);
                let to = range.get("to").and_then(Value::as_f64);
                match (from, to) {
                    (Some(f), Some(t))
                        if (0.0..=10.0).contains(&f) && (0.0..=10.0).contains(&t) && f <= t => {}
                    _ => return Err(invalid(format!("rule {name} has invalid cvss range"))),
                }
            }
        }
        "license" => {
            if criteria.contains_key("allowed_licenses") && criteria.contains_key("banned_licenses")
            {
                return Err(invalid(format!(
                    "rule {name} has conflicting license criteria"
                )));
            }
        }
        _ => {
            if criteria.contains_key("op_risk_min_risk") && criteria.contains_key("op_risk_custom")
            {
                return Err(invalid(format!(
                    "rule {name} has conflicting operational risk criteria"
                )));
            }
            if let Some(risk) = criteria
                .get("op_risk_custom")
                .and_then(|c| c.get("risk"))
                .and_then(Value::as_str)
            {
                actions.insert("custom_severity".into(), json!(capitalise(risk)));
            }
        }
    }
    Ok(json!({
        "name": name,
        "priority": priority,
        "criteria": criteria,
        "actions": actions,
    }))
}

/// An object action with its `false`/`0` fields left out; `None` when
/// nothing is left.
fn trimmed_object(v: &Value) -> Option<Value> {
    let o = v.as_object()?;
    let kept: Map<String, Value> = o
        .iter()
        .filter(|(_, v)| truthy(Some(v)))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    (!kept.is_empty()).then_some(Value::Object(kept))
}

fn active(v: Option<&Value>) -> bool {
    v.and_then(|o| o.get("active")).and_then(Value::as_bool) == Some(true)
}

/// The v2 view of a stored rule's `actions`.
pub fn v2_actions(stored: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, v) in stored {
        if DROPPED_ACTIONS.contains(&k.as_str()) {
            continue;
        }
        let kept = if OBJECT_ACTIONS.contains(&k.as_str()) {
            trimmed_object(v)
        } else {
            truthy(Some(v)).then(|| v.clone())
        };
        if let Some(v) = kept {
            out.insert(k.clone(), v);
        }
    }
    // The release-bundle block actions exist in a boolean and an object form;
    // either one shows both.
    for (flag, object) in [
        ("block_release_bundle_promotion", "block_promotion"),
        ("block_release_bundle_distribution", "block_distribution"),
    ] {
        let on = out.get(flag).and_then(Value::as_bool) == Some(true) || active(out.get(object));
        if on {
            out.insert(flag.into(), json!(true));
            if !active(out.get(object)) {
                out.insert(object.into(), json!({ "active": true }));
            }
        }
    }
    out
}

/// The v1 (legacy) view of a stored rule's `actions`.
pub fn v1_actions(stored: &Map<String, Value>) -> Map<String, Value> {
    let bd = stored.get("block_download");
    let flag = |k: &str| bd.and_then(|o| o.get(k)).and_then(Value::as_bool) == Some(true);
    let grace = bd
        .and_then(|o| o.get("grace_period_days"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let mut out = Map::new();
    out.insert(
        "block_download".into(),
        json!({ "active": flag("active"), "unscanned": flag("unscanned"), "grace_period_days": grace }),
    );
    if stored.get("fail_build").and_then(Value::as_bool) == Some(true) {
        out.insert("fail_build".into(), json!(true));
    }
    for k in ["mails", "custom_severity"] {
        if let Some(v) = stored.get(k).filter(|v| truthy(Some(v))) {
            out.insert(k.into(), v.clone());
        }
    }
    out
}

/// `2026-12-14T10:00:00Z`.
pub fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// A stored policy.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct Policy {
    pub id: Uuid,
    pub name: String,
    pub project_key: Option<String>,
    #[store(rename = "type")]
    pub policy_type: String,
    pub description: Option<String>,
    pub rules: Value,
    pub author: String,
    pub created_at: DateTime<Utc>,
    pub modified_at: DateTime<Utc>,
}

impl Policy {
    fn rule_docs(&self, view: fn(&Map<String, Value>) -> Map<String, Value>) -> Vec<Value> {
        self.rules
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|r| {
                let empty = Map::new();
                let actions = r
                    .get("actions")
                    .and_then(Value::as_object)
                    .unwrap_or(&empty);
                json!({
                    "name": r.get("name").cloned().unwrap_or(Value::Null),
                    "priority": r.get("priority").cloned().unwrap_or(Value::Null),
                    "criteria": r.get("criteria").cloned().unwrap_or_else(|| json!({})),
                    "actions": view(actions),
                })
            })
            .collect()
    }

    fn head(&self, rules: Vec<Value>) -> Map<String, Value> {
        let mut doc = Map::new();
        doc.insert("name".into(), json!(self.name));
        doc.insert("type".into(), json!(self.policy_type));
        if let Some(d) = &self.description {
            doc.insert("description".into(), json!(d));
        }
        doc.insert("author".into(), json!(self.author));
        doc.insert("rules".into(), Value::Array(rules));
        doc.insert("created".into(), json!(timestamp(self.created_at)));
        doc.insert("modified".into(), json!(timestamp(self.modified_at)));
        if let Some(k) = &self.project_key {
            doc.insert("project_key".into(), json!(k));
        }
        doc
    }

    /// The v2 read: `watches` only when a watch assigns the policy.
    pub fn v2_doc(&self, watches: &[String]) -> Value {
        let mut doc = self.head(self.rule_docs(v2_actions));
        if !watches.is_empty() {
            doc.insert("watches".into(), json!(watches));
        }
        Value::Object(doc)
    }

    /// The v1 (legacy) read: never `watches`.
    pub fn v1_doc(&self) -> Value {
        Value::Object(self.head(self.rule_docs(v1_actions)))
    }
}

/// The `400 Failed to parse request` text, re-exported for the handlers.
pub const UNBOUND: &str = PARSE_REQUEST;

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn sec(criteria: Value, actions: Value) -> Map<String, Value> {
        obj(json!({"name":"p","type":"security","description":"d",
            "rules":[{"name":"r1","priority":1,"criteria":criteria,"actions":actions}]}))
    }

    fn err(body: Map<String, Value>) -> (u16, String) {
        let e = validate(&body, None).unwrap_err();
        (e.status.as_u16(), e.message)
    }

    #[test]
    fn webhook_actions_are_lists_of_names() {
        let ok = validate(
            &sec(json!({"min_severity":"High"}), json!({"webhooks":["h"]})),
            None,
        )
        .unwrap();
        assert_eq!(ok.rules[0]["actions"]["webhooks"], json!(["h"]));
        for bad in [json!([{"name":"h"}]), json!("h"), json!([1])] {
            assert_eq!(
                err(sec(json!({"min_severity":"High"}), json!({"webhooks":bad}))),
                (415, PARSE_REQUEST.to_string())
            );
        }
    }

    #[test]
    fn validation_texts() {
        let mut b = sec(json!({"min_severity":"High"}), json!({}));
        b.insert("type".into(), json!("bogus"));
        assert_eq!(
            err(b),
            (
                400,
                "Found Invalid Policy: Policy p type bogus is invalid".into()
            )
        );
        let mut b = sec(json!({"min_severity":"High"}), json!({}));
        b.insert("rules".into(), json!([]));
        assert_eq!(
            err(b),
            (400, "Found Invalid Policy: Policy p rules are empty".into())
        );
        assert_eq!(
            err(obj(json!({"name":"p"}))),
            (
                400,
                "Found Invalid Policy: Policy p type  is invalid".into()
            )
        );
        assert_eq!(
            err(sec(
                json!({"min_severity":"High","cvss_range":{"from":7,"to":10}}),
                json!({})
            )),
            (
                400,
                "Found Invalid Policy: rule r1 has conflicting security criteria".into()
            )
        );
        assert_eq!(
            err(sec(json!({}), json!({}))),
            (
                400,
                "Found Invalid Policy: rule r1 has empty criteria".into()
            )
        );
        let mut b = sec(json!({}), json!({}));
        b["rules"][0].as_object_mut().unwrap().remove("criteria");
        b["rules"][0].as_object_mut().unwrap().insert(
            "conditions".into(),
            json!([{"type":"min_severity","value":"High"}]),
        );
        assert_eq!(
            err(b),
            (
                400,
                "Found Invalid Policy: rule r1 has empty criteria".into()
            )
        );
        assert_eq!(
            err(sec(json!({"min_severity":"High","applicable_cves_only":true}), json!({}))),
            (400, "Found Invalid Policy: your current JFrog license does not support creating contextual analysis policies".into())
        );
        let lic = obj(
            json!({"name":"p","type":"license","rules":[{"name":"r1","priority":1,
            "criteria":{"allowed_licenses":["MIT"],"banned_licenses":["GPL-3.0"]},"actions":{}}]}),
        );
        assert_eq!(
            err(lic),
            (
                400,
                "Found Invalid Policy: rule r1 has conflicting license criteria".into()
            )
        );
    }

    #[test]
    fn shapes_that_do_not_bind() {
        for b in [
            sec(
                json!({"min_severity":"High"}),
                json!({"fail_pull_request":true}),
            ),
            sec(json!({"min_severity":"High"}), json!({"fail_build":"yes"})),
            obj(json!({"name":"p","type":"security","rules":"x"})),
            obj(json!({"name":1,"type":"security","rules":[]})),
        ] {
            assert_eq!(err(b), (400, UNBOUND.into()));
        }
    }

    #[test]
    fn stored_rules_drop_schema_only_keys_and_capitalise() {
        let mut b = sec(
            json!({"min_severity":"high"}),
            json!({"violation_severity":"Low","emails":["a@x"],"fail_pull_request":{"active":true},"fail_build":true}),
        );
        b["rules"][0]
            .as_object_mut()
            .unwrap()
            .insert("banned_targets".into(), json!([{"target":"x"}]));
        let p = validate(&b, None).unwrap();
        assert_eq!(
            p.rules[0],
            json!({"name":"r1","priority":1,"criteria":{"min_severity":"High"},"actions":{"fail_build":true}})
        );
        assert_eq!(validate(&b, Some("other")).unwrap().name, "other");
        let op = obj(
            json!({"name":"o","type":"operational_risk","rules":[{"name":"r1","priority":1,
            "criteria":{"op_risk_custom":{"is_eol":true,"risk":"high"}},"actions":{}}]}),
        );
        let p = validate(&op, None).unwrap();
        assert_eq!(p.rules[0]["actions"], json!({"custom_severity":"High"}));
        assert_eq!(severity("ALL severities"), Some("All Severities"));
        assert_eq!(severity("nope"), None);
    }

    #[test]
    fn v2_view_normalises_block_actions() {
        let a = v2_actions(&obj(json!({
            "block_download":{"active":true,"unscanned":false},
            "block_promotion":{"active":true,"grace_period_days":4}
        })));
        assert_eq!(
            Value::Object(a),
            json!({"block_download":{"active":true},"block_promotion":{"active":true,"grace_period_days":4},"block_release_bundle_promotion":true})
        );
        let a = v2_actions(&obj(json!({
            "block_download":{"active":true,"unscanned":true},
            "block_release_bundle_distribution":true,
            "block_release_bundle_promotion":true
        })));
        assert_eq!(
            Value::Object(a),
            json!({"block_download":{"active":true,"unscanned":true},
                   "block_release_bundle_distribution":true,"block_distribution":{"active":true},
                   "block_release_bundle_promotion":true,"block_promotion":{"active":true}})
        );
        let a = v2_actions(&obj(json!({
            "fail_build":false,"build_failure_grace_period_in_days":0,"custom_severity":"Medium",
            "notify_deployer":false,"notify_watch_recipients":false,"mails":[]
        })));
        assert_eq!(Value::Object(a), json!({"custom_severity":"Medium"}));
        assert!(v2_actions(&Map::new()).is_empty());
    }

    #[test]
    fn v1_view_is_the_legacy_subset() {
        let a = v1_actions(&obj(json!({
            "block_download":{"active":true,"unscanned":false},"fail_build":true,
            "mails":["x@example.com"],"create_ticket_enabled":true,"custom_severity":"Low",
            "block_release_bundle_promotion":true,"notify_deployer":true
        })));
        assert_eq!(
            Value::Object(a),
            json!({"block_download":{"active":true,"unscanned":false,"grace_period_days":0},
                   "fail_build":true,"mails":["x@example.com"],"custom_severity":"Low"})
        );
        assert_eq!(
            Value::Object(v1_actions(&Map::new())),
            json!({"block_download":{"active":false,"unscanned":false,"grace_period_days":0}})
        );
    }

    #[test]
    fn documents() {
        let at = DateTime::parse_from_rfc3339("2026-12-14T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let p = Policy {
            id: Uuid::nil(),
            name: "p".into(),
            project_key: None,
            policy_type: "security".into(),
            description: Some("d".into()),
            rules: json!([{"name":"r1","priority":1,"criteria":{"min_severity":"High"},"actions":{}}]),
            author: "admin".into(),
            created_at: at,
            modified_at: at,
        };
        let v2 = p.v2_doc(&[]);
        assert_eq!(v2["created"], "2026-12-14T10:00:00Z");
        assert_eq!(v2["created"], v2["modified"]);
        assert!(v2.get("watches").is_none() && v2.get("project_key").is_none());
        assert_eq!(v2["rules"][0]["actions"], json!({}));
        assert_eq!(p.v2_doc(&["w".into()])["watches"], json!(["w"]));
        let v1 = p.v1_doc();
        let mut keys: Vec<_> = v1.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "author",
                "created",
                "description",
                "modified",
                "name",
                "rules",
                "type"
            ]
        );
        let scoped = Policy {
            project_key: Some("k".into()),
            description: None,
            ..p
        };
        assert_eq!(scoped.v1_doc()["project_key"], "k");
        assert!(scoped.v1_doc().get("description").is_none());
    }
}
