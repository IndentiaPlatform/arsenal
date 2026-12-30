//! The ignore-rule model (plan task 4.4; REQ-SCAN-055/056,
//! REQ-XRAY-POLICIES-020/021/066/067): parsing, validation and
//! normalisation of a create body, the stored row and its wire document,
//! and the list query. Everything here is pure; [`super::ignore_rules`]
//! owns the routes.

use std::collections::HashMap;

use axum::http::StatusCode;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::compat::error::XrayError;

/// A body that binds but breaks a rule (`400`).
pub const VALIDATION: &str = "Ignore rule validation failed";
/// A body (or filter kind) that does not bind (`400`).
pub const PARSE: &str = "Failed to parse ignore rule";
/// An unknown list query parameter (`400`).
pub const FILTER_PARAMS: &str = "Failed to get filters params";
/// Bulk delete where no id is known (`404`).
pub const BULK_NOT_FOUND: &str = "Ignore rules were sent for deletion but were not found";
/// The retired per-violation routes (`404`).
pub const DEPRECATED: &str = "Endpoint has been deprecated";
/// Prefix the stored `release_bundles_v2` names carry.
pub const RB_V2_PREFIX: &str = "releaseBundleV2://";
/// Page size of the list when the query names none.
pub const DEFAULT_ROWS: usize = 10;

/// Filter kinds holding a list of strings.
pub const STRING_KINDS: &[&str] = &[
    "vulnerabilities",
    "cves",
    "licenses",
    "operational_risk",
    "watches",
    "policies",
    "git_repositories",
    "packages",
    "projects",
    "exposures",
    "sast",
];
/// Filter kinds holding a list of objects.
pub const OBJECT_KINDS: &[&str] = &["components", "artifacts", "builds", "release_bundles_v2"];
/// Filter kinds the original refuses to bind.
pub const REFUSED_KINDS: &[&str] = &["release_bundles", "docker_layers", "suspicious_checksum"];
/// The objectives that make a rule a security rule.
const SECURITY_OBJECTIVES: &[&str] = &["vulnerabilities", "cves"];
/// Filter kinds that only state *what* is ignored, not *where*.
const OBJECTIVES: &[&str] = &[
    "vulnerabilities",
    "cves",
    "licenses",
    "operational_risk",
    "exposures",
    "sast",
];

/// The query parameters the list route accepts.
pub const LIST_PARAMS: &[&str] = &[
    "watch",
    "policy",
    "cve",
    "vulnerability",
    "license",
    "component_name",
    "component_version",
    "artifact_name",
    "artifact_version",
    "artifact_path",
    "build_name",
    "build_version",
    "release_bundle_name",
    "release_bundle_version",
    "docker_layer",
    "git_repository",
    "package",
    "exposure",
    "operational_risk",
    "project_key",
    "expires_before",
    "expires_after",
    "order_by",
    "direction",
    "page_num",
    "num_of_rows",
];

fn parse_err() -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, PARSE)
}

fn invalid() -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, VALIDATION)
}

/// A validated create body.
#[derive(Debug, Clone, PartialEq)]
pub struct NewRule {
    pub notes: String,
    /// The normalised `ignore_filters`.
    pub filters: Value,
    pub expires_at: Option<DateTime<Utc>>,
    /// `expires_at` as the caller wrote it.
    pub expires_raw: Option<String>,
    /// The project keys the rule names; the handler checks they exist.
    pub projects: Vec<String>,
}

/// Binds the `ignore_filters` object: kinds the original cannot bind give
/// `400 Failed to parse ignore rule`; unknown kinds, `null` and empty lists
/// are dropped; the rest is normalised ([`normalise`]).
pub fn bind_filters(raw: &Map<String, Value>) -> Result<Map<String, Value>, XrayError> {
    let mut out = Map::new();
    for (kind, value) in raw {
        let k = kind.as_str();
        if REFUSED_KINDS.contains(&k) {
            return Err(parse_err());
        }
        if value.is_null() {
            continue;
        }
        let strings = STRING_KINDS.contains(&k);
        if !strings && !OBJECT_KINDS.contains(&k) {
            continue;
        }
        let Value::Array(items) = value else {
            return Err(parse_err());
        };
        let fits = |v: &Value| {
            if strings {
                v.is_string()
            } else {
                v.is_object()
            }
        };
        if !items.iter().all(fits) {
            return Err(parse_err());
        }
        if !items.is_empty() {
            out.insert(kind.clone(), value.clone());
        }
    }
    Ok(normalise(out))
}

/// `vulnerabilities:["any"]` adds `cves:["any"]`; `release_bundles_v2`
/// names get the `releaseBundleV2://` prefix; an artifact `path` naming a
/// file is cut to its folder.
pub fn normalise(mut f: Map<String, Value>) -> Map<String, Value> {
    let any_vuln = f
        .get("vulnerabilities")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("any")))
        });
    if any_vuln && !f.contains_key("cves") {
        f.insert("cves".into(), json!(["any"]));
    }
    if let Some(Value::Array(items)) = f.get_mut("release_bundles_v2") {
        for item in items.iter_mut().filter_map(Value::as_object_mut) {
            if let Some(Value::String(name)) = item.get_mut("name") {
                if !name.starts_with(RB_V2_PREFIX) {
                    *name = format!("{RB_V2_PREFIX}{name}");
                }
            }
        }
    }
    if let Some(Value::Array(items)) = f.get_mut("artifacts") {
        for item in items.iter_mut().filter_map(Value::as_object_mut) {
            if let Some(Value::String(path)) = item.get_mut("path") {
                *path = folder_of(path);
            }
        }
    }
    f
}

/// `repo/lodash/-/lodash-4.17.15.tgz` → `repo/lodash/-/`; a path already
/// ending in `/` (or without any `/`) is kept.
pub fn folder_of(path: &str) -> String {
    if path.ends_with('/') {
        return path.to_string();
    }
    match path.rfind('/') {
        Some(i) => path[..=i].to_string(),
        None => path.to_string(),
    }
}

/// The checks the original runs once the body binds.
pub fn validate(f: &Map<String, Value>) -> Result<(), XrayError> {
    if f.is_empty() {
        return Err(invalid());
    }
    let component_with_path = f
        .get("components")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|c| c.get("path").is_some()));
    if component_with_path {
        return Err(invalid());
    }
    // A security objective needs a scope other than watches alone.
    let security = SECURITY_OBJECTIVES.iter().any(|k| f.contains_key(*k));
    let scopes: Vec<&str> = f
        .keys()
        .map(String::as_str)
        .filter(|k| !OBJECTIVES.contains(k))
        .collect();
    if security && scopes == ["watches"] {
        return Err(invalid());
    }
    Ok(())
}

/// Parses and validates a create body at time `now`.
pub fn parse_rule(body: &[u8], now: DateTime<Utc>) -> Result<NewRule, XrayError> {
    let v: Value = serde_json::from_slice(body).map_err(|_| parse_err())?;
    let Value::Object(body) = v else {
        return Err(parse_err());
    };
    let empty = Map::new();
    let raw = match body.get("ignore_filters") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(m)) => m,
        Some(_) => return Err(parse_err()),
    };
    let filters = bind_filters(raw)?;
    let notes = match body.get("notes") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => return Err(parse_err()),
    };
    let expires_raw = match body.get("expires_at") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(s.trim().to_string()),
        Some(_) => return Err(parse_err()),
    };
    let expires_at = match &expires_raw {
        Some(s) => Some(
            DateTime::parse_from_rfc3339(s)
                .map_err(|_| parse_err())?
                .with_timezone(&Utc),
        ),
        None => None,
    };
    if notes.is_empty() || expires_at.is_some_and(|t| t <= now) {
        return Err(invalid());
    }
    validate(&filters)?;
    let projects = filters
        .get("projects")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(NewRule {
        notes,
        filters: Value::Object(filters),
        expires_at,
        expires_raw,
        projects,
    })
}

/// The create answer's `info`.
pub fn created_info(id: Uuid) -> String {
    format!("Successfully added Ignore rule with id: {id}")
}

/// `404` for an id no rule ever had.
pub fn not_found(id: &str) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!("Ignore rule '{id}' doesn't exist"),
    )
}

/// One stored rule.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct StoredRule {
    pub id: Uuid,
    pub author: String,
    pub notes: String,
    pub filters: Value,
    pub expires_at: Option<DateTime<Utc>>,
    pub expires_raw: Option<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_by: Option<String>,
    pub deleted_at: Option<DateTime<Utc>>,
}

fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

impl StoredRule {
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_some_and(|t| t <= now)
    }

    /// The `ignore_rule_details` of a violation this rule covers.
    pub fn details_doc(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".into(), json!(self.id.to_string()));
        m.insert("author".into(), json!(self.author));
        m.insert("created".into(), json!(iso(self.created_at)));
        m.insert("notes".into(), json!(self.notes));
        if let Some(by) = &self.deleted_by {
            m.insert("deleted_by".into(), json!(by));
        }
        if let Some(at) = self.deleted_at {
            m.insert("deleted_at".into(), json!(iso(at)));
        }
        Value::Object(m)
    }

    /// The wire document of one rule.
    pub fn doc(&self, now: DateTime<Utc>) -> Value {
        let Value::Object(mut m) = self.details_doc() else {
            unreachable!("details_doc is an object");
        };
        m.insert("is_expired".into(), json!(self.is_expired(now)));
        if let Some(t) = self.expires_at {
            let raw = self.expires_raw.clone().unwrap_or_else(|| iso(t));
            m.insert("expires_at".into(), json!(raw));
        }
        m.insert("ignore_filters".into(), self.filters.clone());
        Value::Object(m)
    }

    fn strings(&self, kind: &str) -> Vec<&str> {
        self.filters
            .get(kind)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    }

    fn object_field(&self, kind: &str, field: &str) -> Vec<&str> {
        self.filters
            .get(kind)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|o| o.get(field).and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The values of filter `kind` (strings, or the `name` of objects).
    pub fn values(&self, kind: &str) -> Vec<&str> {
        if OBJECT_KINDS.contains(&kind) {
            self.object_field(kind, "name")
        } else {
            self.strings(kind)
        }
    }
}

/// The list route's query.
#[derive(Debug, Clone, PartialEq)]
pub struct ListQuery {
    /// (rule kind, field or `None` for string kinds, wanted value).
    pub matches: Vec<(&'static str, Option<&'static str>, String)>,
    pub expires_before: Option<DateTime<Utc>>,
    pub expires_after: Option<DateTime<Utc>>,
    pub order_by: String,
    pub descending: bool,
    pub page_num: usize,
    pub num_of_rows: usize,
}

fn filter_params() -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, FILTER_PARAMS)
}

/// The rule kind and field a list parameter matches.
fn param_target(param: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match param {
        "watch" => ("watches", None),
        "policy" => ("policies", None),
        "cve" => ("cves", None),
        "vulnerability" => ("vulnerabilities", None),
        "license" => ("licenses", None),
        "operational_risk" => ("operational_risk", None),
        "git_repository" => ("git_repositories", None),
        "package" => ("packages", None),
        "exposure" => ("exposures", None),
        "project_key" => ("projects", None),
        "component_name" => ("components", Some("name")),
        "component_version" => ("components", Some("version")),
        "artifact_name" => ("artifacts", Some("name")),
        "artifact_version" => ("artifacts", Some("version")),
        "artifact_path" => ("artifacts", Some("path")),
        "build_name" => ("builds", Some("name")),
        "build_version" => ("builds", Some("version")),
        "release_bundle_name" => ("release_bundles_v2", Some("name")),
        "release_bundle_version" => ("release_bundles_v2", Some("version")),
        _ => return None,
    })
}

fn query_time(v: &str) -> Result<DateTime<Utc>, XrayError> {
    DateTime::parse_from_rfc3339(v.trim())
        .map(|t| t.with_timezone(&Utc))
        .map_err(|_| filter_params())
}

/// Binds the list query; an unknown parameter or a bad value gives `400
/// Failed to get filters params`.
pub fn parse_list_query(q: &HashMap<String, String>) -> Result<ListQuery, XrayError> {
    let mut out = ListQuery {
        matches: Vec::new(),
        expires_before: None,
        expires_after: None,
        order_by: "created".into(),
        descending: true,
        page_num: 1,
        num_of_rows: DEFAULT_ROWS,
    };
    let mut keys: Vec<&String> = q.keys().collect();
    keys.sort();
    for k in keys {
        let v = &q[k];
        if !LIST_PARAMS.contains(&k.as_str()) {
            return Err(filter_params());
        }
        let positive = || {
            v.trim()
                .parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(filter_params)
        };
        match k.as_str() {
            "expires_before" => out.expires_before = Some(query_time(v)?),
            "expires_after" => out.expires_after = Some(query_time(v)?),
            "order_by" => out.order_by = v.trim().to_ascii_lowercase(),
            "direction" => out.descending = !v.trim().eq_ignore_ascii_case("asc"),
            "page_num" => out.page_num = positive()?,
            "num_of_rows" => out.num_of_rows = positive()?,
            other => {
                if let Some((kind, field)) = param_target(other) {
                    if !v.trim().is_empty() {
                        out.matches.push((kind, field, v.trim().to_string()));
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Whether `rule` passes the list query.
pub fn list_keep(rule: &StoredRule, q: &ListQuery) -> bool {
    let hit = |kind: &str, field: Option<&str>, want: &str| {
        let vals = match field {
            Some(f) => rule.object_field(kind, f),
            None => rule.strings(kind),
        };
        vals.iter().any(|v| {
            v.eq_ignore_ascii_case(want) || (field == Some("name") && name_tail(v) == want)
        })
    };
    if !q.matches.iter().all(|(k, f, w)| hit(k, *f, w)) {
        return false;
    }
    if let Some(t) = q.expires_before {
        if !rule.expires_at.is_some_and(|e| e < t) {
            return false;
        }
    }
    if let Some(t) = q.expires_after {
        if !rule.expires_at.is_some_and(|e| e > t) {
            return false;
        }
    }
    true
}

/// `npm://lodash` → `lodash`.
pub fn name_tail(name: &str) -> &str {
    name.split_once("://").map(|(_, r)| r).unwrap_or(name)
}

/// Sorts by `order_by` (`created`, `expires_at`, `author`, `notes`, `id`;
/// anything else is `created`), ties by id.
pub fn sort(rules: &mut [StoredRule], q: &ListQuery) {
    rules.sort_by(|a, b| {
        let primary = match q.order_by.as_str() {
            "expires_at" | "expiration" => a.expires_at.cmp(&b.expires_at),
            "author" => a.author.cmp(&b.author),
            "notes" => a.notes.cmp(&b.notes),
            "id" => a.id.cmp(&b.id),
            _ => a.created_at.cmp(&b.created_at),
        };
        let o = primary.then(a.id.cmp(&b.id));
        if q.descending {
            o.reverse()
        } else {
            o
        }
    });
}

/// The page `q` names of `rules`.
pub fn page<'a>(rules: &'a [StoredRule], q: &ListQuery) -> &'a [StoredRule] {
    let start = (q.page_num - 1)
        .saturating_mul(q.num_of_rows)
        .min(rules.len());
    let end = start.saturating_add(q.num_of_rows).min(rules.len());
    &rules[start..end]
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
