//! The wire rules of Xray watches (plan task 1.3; REQ-SCAN-040/041/043,
//! REQ-XRAY-POLICIES-010-012, 065, 072): body validation, resource
//! normalisation and the v2 and v1 (legacy) views. Pure functions; the
//! handlers of [`super::watches`] add the store lookups (builds, repository
//! types, policies).

use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::compat::error::XrayError;
use crate::compat::xray::policy_model::{v1_actions, Policy};
use crate::compat::xray::projects::Rights;
use crate::compat::xray::wire::BodyError;

type XResult<T> = Result<T, XrayError>;

/// A plain `400 {"error":"<msg>"}` (watch texts carry no prefix).
pub fn invalid(msg: impl Into<String>) -> XrayError {
    XrayError::new(axum::http::StatusCode::BAD_REQUEST, msg)
}

pub const CREATED: &str = "Watch has been successfully created";
pub const UPDATED: &str = "Watch was successfully updated";
pub const DELETED: &str = "Watch was deleted successfully";
pub const EXISTS: &str = "Watch already exists";
pub const NOT_FOUND: &str = "Watch was not found";
pub const DELETE_NOT_FOUND: &str = "Failed to delete Watch: Watch was not found";
pub const NAME_MISSING: &str = "watch name is missing";
pub const BIN_MGR_MISSING: &str = "binary manager id is missing";
pub const PROJECTS_MIXED: &str =
    "projects resources cannot be defined together with repositories/builds/release-bundles";

/// The resource kinds a watch accepts.
pub const RESOURCE_TYPES: &[&str] = &[
    "repository",
    "all-repos",
    "build",
    "all-builds",
    "releaseBundle",
    "all-releaseBundles",
    "releaseBundleV2",
    "all-releaseBundlesV2",
    "project",
    "all-projects",
    "gitRepository",
];

/// Display names of the `all-*` kinds that carry one.
fn all_name(kind: &str) -> Option<&'static str> {
    match kind {
        "all-repos" => Some("All Repositories"),
        "all-projects" => Some("All Projects"),
        _ => None,
    }
}

fn is_project_kind(kind: &str) -> bool {
    matches!(kind, "project" | "all-projects")
}

pub fn invalid_type(kind: &str) -> XrayError {
    invalid(format!("invalid target type ({kind})"))
}

pub fn unknown_build(name: &str) -> XrayError {
    invalid(format!("build {name} doesn't exist"))
}

/// The original's spelling (sic).
pub fn unknown_policy(name: &str) -> XrayError {
    invalid(format!("policy {name} doen't exist"))
}

/// A validated create or replace body.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchInput {
    pub name: String,
    pub description: Option<String>,
    pub active: bool,
    /// Normalised resources ([`resources`]).
    pub resources: Vec<Map<String, Value>>,
    /// Assigned policy names, in body order, duplicates dropped.
    pub policies: Vec<String>,
    pub recipients: Vec<String>,
}

fn unbound() -> XrayError {
    BodyError::Request.to_error()
}

fn string_list(v: Option<&Value>) -> XResult<Vec<String>> {
    match v {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(unbound),
        _ => Err(unbound()),
    }
}

/// Checks and normalises the resource list: known kinds, a binary manager
/// on everything but `all-repos`, no projects mixed with anything else, and
/// the display name of the `all-*` kinds.
pub fn resources(v: Option<&Value>) -> XResult<Vec<Map<String, Value>>> {
    let list = match v {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        _ => return Err(unbound()),
    };
    let mut out = Vec::with_capacity(list.len());
    for r in list {
        let mut r = r.as_object().cloned().ok_or_else(unbound)?;
        let kind = r
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if !RESOURCE_TYPES.contains(&kind.as_str()) {
            return Err(invalid_type(&kind));
        }
        let has_bm = r
            .get("bin_mgr_id")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !has_bm && kind != "all-repos" {
            return Err(invalid(BIN_MGR_MISSING));
        }
        if let Some(n) = all_name(&kind) {
            r.insert("name".into(), json!(n));
        }
        // An explicitly empty filter list reads like none.
        if r.get("filters")
            .is_some_and(|f| f.is_null() || f.as_array().is_some_and(Vec::is_empty))
        {
            r.remove("filters");
        }
        out.push(r);
    }
    let kinds: Vec<&str> = out
        .iter()
        .filter_map(|r| r.get("type").and_then(Value::as_str))
        .collect();
    if kinds.iter().any(|k| is_project_kind(k)) && kinds.iter().any(|k| !is_project_kind(k)) {
        return Err(invalid(PROJECTS_MIXED));
    }
    Ok(out)
}

/// Validates a create (`path_name` none) or replace body.
pub fn validate(body: &Map<String, Value>, path_name: Option<&str>) -> XResult<WatchInput> {
    let general = match body.get("general_data") {
        Some(Value::Object(g)) => g.clone(),
        None | Some(Value::Null) => Map::new(),
        _ => return Err(unbound()),
    };
    let name = match path_name {
        Some(n) => n.to_string(),
        None => general
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or_else(|| invalid(NAME_MISSING))?
            .to_string(),
    };
    let description = match general.get("description") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()).filter(|s| !s.is_empty()),
        _ => return Err(unbound()),
    };
    let active = match general.get("active") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        _ => return Err(unbound()),
    };
    let resources = resources(
        body.get("project_resources")
            .and_then(|p| p.as_object())
            .and_then(|p| p.get("resources")),
    )?;
    let mut policies: Vec<String> = Vec::new();
    match body.get("assigned_policies") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            for p in a {
                let n = p
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(unbound)?
                    .to_string();
                if !policies.contains(&n) {
                    policies.push(n);
                }
            }
        }
        _ => return Err(unbound()),
    }
    let recipients = string_list(body.get("watch_recipients"))?;
    Ok(WatchInput {
        name,
        description,
        active,
        resources,
        policies,
        recipients,
    })
}

/// The ticketing defaults every v2 read carries (REQ-XRAY-POLICIES-065).
pub fn ticket_generation() -> Value {
    json!({
        "create_duplicate_tickets": {
            "by_version": { "build": false, "package": false, "release_bundle": false }
        },
        "impact_path_profiles_mapping": {},
        "create_tickets_for_ignored_violation": false,
    })
}

/// A stored watch.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct Watch {
    pub id: Uuid,
    pub name: String,
    pub project_key: Option<String>,
    pub description: Option<String>,
    pub active: bool,
    pub resources: Value,
    pub doc: Value,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub modified_at: DateTime<Utc>,
}

/// The extra stored fields of a watch (`doc`).
pub fn stored_doc(input: &WatchInput) -> Value {
    let mut d = Map::new();
    if !input.recipients.is_empty() {
        d.insert("watch_recipients".into(), json!(input.recipients));
    }
    Value::Object(d)
}

impl Watch {
    fn resource_list(&self) -> &[Value] {
        self.resources
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// The v2 read. `policies` are the assigned `(name, type)` pairs in
    /// assignment order.
    pub fn v2_doc(&self, policies: &[(String, String)]) -> Value {
        let mut general = Map::new();
        general.insert("id".into(), json!(self.id.simple().to_string()));
        general.insert("name".into(), json!(self.name));
        if let Some(d) = &self.description {
            general.insert("description".into(), json!(d));
        }
        // An inactive watch omits `active` (REQ-SCAN-041).
        if self.active {
            general.insert("active".into(), json!(true));
        }
        if let Some(k) = &self.project_key {
            general.insert("project_key".into(), json!(k));
        }
        let mut doc = Map::new();
        doc.insert("general_data".into(), Value::Object(general));
        doc.insert(
            "project_resources".into(),
            json!({ "resources": self.resource_list() }),
        );
        doc.insert(
            "assigned_policies".into(),
            Value::Array(
                policies
                    .iter()
                    .map(|(n, t)| json!({ "name": n, "type": t }))
                    .collect(),
            ),
        );
        if let Some(r) = self
            .doc
            .get("watch_recipients")
            .filter(|r| r.as_array().is_some_and(|a| !a.is_empty()))
        {
            doc.insert("watch_recipients".into(), r.clone());
        }
        doc.insert("ticket_generation".into(), ticket_generation());
        Value::Object(doc)
    }

    /// The v1 (legacy) flat read (REQ-XRAY-POLICIES-011).
    pub fn v1_doc(&self, policies: &[Policy], rights: Rights, alerts: i64) -> Value {
        let first = self.resource_list().first().and_then(Value::as_object);
        let field = |k: &str| {
            first
                .and_then(|r| r.get(k))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let kind = field("type");
        let art_id = if kind == "all-repos" {
            String::new()
        } else {
            field("bin_mgr_id")
        };
        let filters = first
            .and_then(|r| r.get("filters"))
            .filter(|f| f.as_array().is_some_and(|a| !a.is_empty()))
            .cloned()
            .unwrap_or(Value::Null);
        json!({
            "id": self.id.simple().to_string(),
            "name": self.name,
            "description": self.description.clone().unwrap_or_default(),
            "active": self.active,
            "art_id": art_id,
            "target_type": kind,
            "target_name": field("name"),
            "filters": filters,
            "alerts": alerts,
            "permissions": {
                "manageable": rights.manage,
                "readable": rights.read,
                "deletable": rights.manage,
            },
            "post_actions": post_actions(policies),
        })
    }
}

/// The legacy `post_actions`: the v1 actions of every rule of the assigned
/// policies combined.
pub fn post_actions(policies: &[Policy]) -> Value {
    let mut fail_build = false;
    let mut active = false;
    let mut unscanned = false;
    let mut emails: Vec<Value> = Vec::new();
    for p in policies {
        for rule in p.rules.as_array().map(Vec::as_slice).unwrap_or_default() {
            let Some(stored) = rule.get("actions").and_then(Value::as_object) else {
                continue;
            };
            let a = v1_actions(stored);
            fail_build |= a.get("fail_build").and_then(Value::as_bool) == Some(true);
            let bd = |k: &str| {
                a.get("block_download")
                    .and_then(|b| b.get(k))
                    .and_then(Value::as_bool)
                    == Some(true)
            };
            active |= bd("active");
            unscanned |= bd("unscanned");
            for m in a
                .get("mails")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                if !emails.contains(m) {
                    emails.push(m.clone());
                }
            }
        }
    }
    let mut out = json!({
        "fail_build": fail_build,
        "block_download": { "active": active, "unscanned": unscanned },
    });
    if !emails.is_empty() {
        out["emails"] = Value::Array(emails);
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn err(body: Value) -> (u16, String) {
        let e = validate(&obj(body), None).unwrap_err();
        (e.status.as_u16(), e.message)
    }

    fn watch(active: bool, resources: Value, doc: Value) -> Watch {
        let now = Utc::now();
        Watch {
            id: Uuid::nil(),
            name: "w".into(),
            project_key: None,
            description: None,
            active,
            resources,
            doc,
            created_by: "admin".into(),
            created_at: now,
            modified_at: now,
        }
    }

    fn policy(actions: Value) -> Policy {
        let now = Utc::now();
        Policy {
            id: Uuid::nil(),
            name: "p".into(),
            project_key: None,
            policy_type: "security".into(),
            description: None,
            rules: json!([{"name":"r1","priority":1,"criteria":{},"actions":actions}]),
            author: "admin".into(),
            created_at: now,
            modified_at: now,
        }
    }

    #[test]
    fn validation_texts() {
        assert_eq!(
            err(json!({"general_data":{"active":true}})),
            (400, NAME_MISSING.into())
        );
        let w =
            |rs: Value| json!({"general_data":{"name":"w"},"project_resources":{"resources":rs}});
        assert_eq!(
            err(w(json!([{"type":"build","name":"x"}]))),
            (400, BIN_MGR_MISSING.into())
        );
        assert_eq!(
            err(w(json!([{"type":"gitRepository","name":"o/r"}]))),
            (400, BIN_MGR_MISSING.into())
        );
        for t in ["git-repository", "git_repository"] {
            assert_eq!(
                err(w(json!([{"type":t,"bin_mgr_id":"default","name":"o/r"}]))),
                (400, format!("invalid target type ({t})"))
            );
        }
        assert_eq!(
            err(w(
                json!([{"type":"all-repos"},{"type":"all-projects","bin_mgr_id":"default"}])
            )),
            (400, PROJECTS_MIXED.into())
        );
        assert_eq!(
            err(json!({"general_data":{"name":"w"},"assigned_policies":[{"type":"security"}]})),
            (400, "Failed to parse request".into())
        );
        assert_eq!(unknown_policy("p").message, "policy p doen't exist");
        assert_eq!(unknown_build("b").message, "build b doesn't exist");
    }

    #[test]
    fn input_is_normalised() {
        let i = validate(
            &obj(json!({"general_data":{"name":"w","description":"","active":true},
                "project_resources":{"resources":[
                    {"type":"all-repos","filters":[]},
                    {"type":"all-builds","bin_mgr_id":"default","filters":[{"type":"ant-patterns","value":{}}]}]},
                "assigned_policies":[{"name":"a","type":"security"},{"name":"a","type":"security"}],
                "watch_recipients":["x@example.com"]})),
            None,
        )
        .unwrap();
        assert_eq!(i.name, "w");
        assert_eq!(i.description, None);
        assert!(i.active);
        assert_eq!(i.policies, vec!["a"]);
        assert_eq!(i.recipients, vec!["x@example.com"]);
        assert_eq!(
            Value::Object(i.resources[0].clone()),
            json!({"type":"all-repos","name":"All Repositories"})
        );
        assert!(i.resources[1].contains_key("filters"));
        // The path names a replaced watch.
        let i = validate(&obj(json!({"general_data":{"name":"x"}})), Some("w")).unwrap();
        assert_eq!(i.name, "w");
        assert!(!i.active);
        let i = validate(
            &obj(
                json!({"general_data":{"name":"w"},"project_resources":{"resources":[
                {"type":"all-projects","bin_mgr_id":"default"}]}}),
            ),
            None,
        )
        .unwrap();
        assert_eq!(i.resources[0]["name"], "All Projects");
    }

    #[test]
    fn v2_view() {
        let w = watch(
            false,
            json!([{"type":"all-repos","name":"All Repositories"}]),
            json!({}),
        );
        let d = w.v2_doc(&[("p".into(), "security".into())]);
        assert!(!d["general_data"]
            .as_object()
            .unwrap()
            .contains_key("active"));
        assert!(!d["general_data"]
            .as_object()
            .unwrap()
            .contains_key("project_key"));
        assert!(!d.as_object().unwrap().contains_key("watch_recipients"));
        assert_eq!(
            d["assigned_policies"],
            json!([{"name":"p","type":"security"}])
        );
        assert_eq!(d["ticket_generation"], ticket_generation());
        assert!(!d["project_resources"]
            .as_object()
            .unwrap()
            .contains_key("global_filters"));
        let w = watch(true, json!([]), json!({"watch_recipients":["a@b.c"]}));
        let d = w.v2_doc(&[]);
        assert_eq!(d["general_data"]["active"], true);
        assert_eq!(d["watch_recipients"], json!(["a@b.c"]));
    }

    #[test]
    fn v1_view() {
        let w = watch(
            false,
            json!([{"type":"all-repos","name":"All Repositories","bin_mgr_id":"default"}]),
            json!({}),
        );
        let p = policy(
            json!({"block_download":{"active":true,"unscanned":true},"fail_build":true,"mails":["x@e.com"]}),
        );
        let d = w.v1_doc(
            &[p],
            Rights {
                read: true,
                manage: true,
            },
            0,
        );
        assert_eq!(d["art_id"], "");
        assert_eq!(d["target_type"], "all-repos");
        assert_eq!(d["target_name"], "All Repositories");
        assert_eq!(d["description"], "");
        assert_eq!(d["filters"], Value::Null);
        assert_eq!(
            d["post_actions"],
            json!({"fail_build":true,"block_download":{"active":true,"unscanned":true},"emails":["x@e.com"]})
        );
        let mut keys: Vec<&String> = d.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "active",
                "alerts",
                "art_id",
                "description",
                "filters",
                "id",
                "name",
                "permissions",
                "post_actions",
                "target_name",
                "target_type"
            ]
        );
        let w = watch(
            true,
            json!([{"type":"gitRepository","name":"o/r","bin_mgr_id":"default"}]),
            json!({}),
        );
        let d = w.v1_doc(&[], Rights::default(), 0);
        assert_eq!(
            (d["art_id"].as_str(), d["target_name"].as_str()),
            (Some("default"), Some("o/r"))
        );
        assert_eq!(
            d["post_actions"],
            json!({"fail_build":false,"block_download":{"active":false,"unscanned":false}})
        );
    }
}
