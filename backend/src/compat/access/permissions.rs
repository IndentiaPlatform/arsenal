//! Access v2 permissions (plan tasks 2.1, 2.2; REQ-ACCESS-014..016, 053):
//!
//! - `POST /access/api/v2/permissions` `{name, resources}` → `201` + the
//!   document; a taken name is `409`;
//! - `GET /access/api/v2/permissions[?limit&cursor]` → a cursor page of
//!   `{name, uri}`;
//! - `GET|DELETE /access/api/v2/permissions/<n>` → the document / `204`;
//! - `GET|PUT|PATCH|DELETE /access/api/v2/permissions/<n>/<type>` read,
//!   replace, merge (per principal and per target) and remove one resource.
//!
//! This module only translates. The store is the MVP's permission targets
//! ([`crate::compat::security::permissions`]), so a permission made here is
//! the target `/artifactory/api/v2/security/permissions/<n>` serves, and its
//! grants are enforced by the same `sync_grants` / path-scoped decision.
//!
//! The mapping ([`access_to_target`], [`target_to_access`]):
//!
//! | Access | MVP target |
//! |---|---|
//! | `resources.artifact` / `build` / `release_bundle` | `repo` / `build` / `releaseBundle` |
//! | `READ WRITE ANNOTATE DELETE MANAGE SCAN DISTRIBUTE` | `read write annotate delete manage managedXrayMeta distribute` |
//! | `targets.{<key>:{include_patterns, exclude_patterns}}` | `repositories: [<key>...]`, one `include-patterns` / `exclude-patterns` |
//!
//! The fork stores one pattern pair per resource, so every target of a
//! resource must carry the same patterns (`400` otherwise). The fork has no
//! `destination` or `pipeline_source` section: those resources are a `400`.

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::compat::repos::handlers::artifactory_base;
use crate::compat::security::parse_object;
use crate::compat::security::permissions::{
    canonical_action, check_references, find_target, remove_target, store_target, sync_grants,
    Section, Target, ACTIONS,
};
use crate::error::AppError;

use super::common::{page, validate_name, PageQuery};

type AccessResult<T> = Result<T, AccessError>;

pub const PERMISSIONS_ENDPOINT: &str = "/access/api/v2/permissions";

/// Access resource type → MVP section kind, in document order.
const RESOURCES: [(&str, &str); 3] = [
    ("artifact", "repo"),
    ("build", "build"),
    ("release_bundle", "releaseBundle"),
];

/// Access resource types the fork has no section for.
const UNSUPPORTED_RESOURCES: [&str; 2] = ["destination", "pipeline_source"];

/// Access action → canonical MVP action.
const ACTION_NAMES: [(&str, &str); 7] = [
    ("READ", "read"),
    ("WRITE", "write"),
    ("ANNOTATE", "annotate"),
    ("DELETE", "delete"),
    ("MANAGE", "manage"),
    ("SCAN", "managedXrayMeta"),
    ("DISTRIBUTE", "distribute"),
];

/// The Access permission routes.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            PERMISSIONS_ENDPOINT,
            // Bulk delete: registered only (REQ-ACCESS-090, task 3.7).
            get(list)
                .post(create)
                .delete(super::registered::not_implemented),
        )
        .route(
            "/access/api/v2/permissions/{name}",
            get(get_one).delete(delete),
        )
        .route(
            "/access/api/v2/permissions/{name}/{resource}",
            get(get_resource)
                .put(put_resource)
                .patch(patch_resource)
                .delete(delete_resource),
        )
}

fn bad(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

fn not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Permission not found: {name}"),
    )
}

/// The MVP section kind of an Access resource type (`400` when unknown or
/// unsupported).
pub fn section_kind(resource: &str) -> AccessResult<&'static str> {
    if let Some((_, kind)) = RESOURCES.iter().find(|(r, _)| *r == resource) {
        return Ok(kind);
    }
    if UNSUPPORTED_RESOURCES.contains(&resource) {
        return Err(bad(format!(
            "Resource type '{resource}' is not supported by this server"
        )));
    }
    Err(bad(format!(
        "Unknown resource type '{resource}'; expected one of {}",
        RESOURCES.map(|(r, _)| r).join(", ")
    )))
}

/// Canonical MVP action of an Access action (case-insensitive; the MVP
/// names are accepted too).
pub fn action_from_access(action: &str) -> Option<&'static str> {
    let upper = action.to_ascii_uppercase();
    ACTION_NAMES
        .iter()
        .find(|(a, _)| *a == upper || (*a == "SCAN" && upper == "MANAGED_XRAY_META"))
        .map(|(_, c)| *c)
        .or_else(|| canonical_action(action))
}

/// Access name of a canonical MVP action.
pub fn action_to_access(action: &str) -> Option<&'static str> {
    ACTION_NAMES
        .iter()
        .find(|(_, c)| *c == action)
        .map(|(a, _)| *a)
}

fn canonical_order(held: &BTreeSet<&'static str>) -> Vec<String> {
    ACTIONS
        .iter()
        .filter(|a| held.contains(*a))
        .map(|a| a.to_string())
        .collect()
}

/// `actions.users` / `actions.groups` of an Access resource: principal →
/// canonical actions. A principal given an empty list maps to an empty
/// list (a PATCH uses that to drop it).
fn principals_of(
    value: Option<&Value>,
    field: &str,
) -> AccessResult<BTreeMap<String, Vec<String>>> {
    let map = match value {
        None | Some(Value::Null) => return Ok(BTreeMap::new()),
        Some(Value::Object(m)) => m,
        Some(_) => return Err(bad(format!("'actions.{field}' must be an object"))),
    };
    let mut out = BTreeMap::new();
    for (principal, actions) in map {
        let list = actions
            .as_array()
            .ok_or_else(|| bad(format!("'actions.{field}.{principal}' must be an array")))?;
        let mut held = BTreeSet::new();
        for a in list {
            let a = a
                .as_str()
                .ok_or_else(|| bad(format!("'actions.{field}.{principal}' must hold strings")))?;
            held.insert(action_from_access(a).ok_or_else(|| {
                bad(format!(
                    "Unknown action '{a}' for '{principal}'; expected one of {}",
                    ACTION_NAMES.map(|(a, _)| a).join(", ")
                ))
            })?);
        }
        out.insert(principal.clone(), canonical_order(&held));
    }
    Ok(out)
}

fn patterns(value: Option<&Value>, field: &str) -> AccessResult<Option<Vec<String>>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| bad(format!("'{field}' must be an array of strings")))
            })
            .collect::<AccessResult<Vec<_>>>()
            .map(Some),
        Some(_) => Err(bad(format!("'{field}' must be an array of strings"))),
    }
}

/// `targets` of an Access resource: key → (include, exclude), defaults
/// filled in (`include ["**"]`, no exclude).
fn targets_of(value: Option<&Value>) -> AccessResult<Targets> {
    let map = match value {
        None | Some(Value::Null) => return Ok(BTreeMap::new()),
        Some(Value::Object(m)) => m,
        Some(_) => return Err(bad("'targets' must be an object")),
    };
    let mut out = BTreeMap::new();
    for (key, t) in map {
        let (include, exclude) = match t {
            Value::Null => (None, None),
            Value::Object(o) => (
                patterns(o.get("include_patterns"), "include_patterns")?,
                patterns(o.get("exclude_patterns"), "exclude_patterns")?,
            ),
            _ => return Err(bad(format!("'targets.{key}' must be an object"))),
        };
        let include = include
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| vec!["**".to_string()]);
        out.insert(key.clone(), (include, exclude.unwrap_or_default()));
    }
    Ok(out)
}

/// Target key → (include patterns, exclude patterns).
type Targets = BTreeMap<String, (Vec<String>, Vec<String>)>;

/// The parts of one Access resource body, before they become a section.
#[derive(Debug, Default)]
struct ResourceParts {
    users: BTreeMap<String, Vec<String>>,
    groups: BTreeMap<String, Vec<String>>,
    targets: Targets,
}

fn resource_parts(value: &Value, resource: &str) -> AccessResult<ResourceParts> {
    let obj = value
        .as_object()
        .ok_or_else(|| bad(format!("'{resource}' must be an object")))?;
    let (users, groups) = match obj.get("actions") {
        None | Some(Value::Null) => (BTreeMap::new(), BTreeMap::new()),
        Some(Value::Object(a)) => (
            principals_of(a.get("users"), "users")?,
            principals_of(a.get("groups"), "groups")?,
        ),
        Some(_) => return Err(bad(format!("'{resource}.actions' must be an object"))),
    };
    Ok(ResourceParts {
        users,
        groups,
        targets: targets_of(obj.get("targets"))?,
    })
}

/// A section from its parts. Principals with no action are dropped; every
/// target must carry the same patterns (the fork keeps one pair).
fn section_of(parts: ResourceParts, resource: &str) -> AccessResult<Section> {
    let mut pairs = parts.targets.values();
    let (include, exclude) = match pairs.next() {
        Some(first) => {
            if pairs.any(|p| p != first) {
                return Err(bad(format!(
                    "All targets of '{resource}' must use the same include_patterns and \
                     exclude_patterns on this server"
                )));
            }
            first.clone()
        }
        None => (vec!["**".to_string()], Vec::new()),
    };
    let keep = |m: BTreeMap<String, Vec<String>>| -> BTreeMap<String, Vec<String>> {
        m.into_iter().filter(|(_, a)| !a.is_empty()).collect()
    };
    Ok(Section {
        repositories: parts.targets.into_keys().collect(),
        include,
        exclude,
        users: keep(parts.users),
        groups: keep(parts.groups),
    })
}

/// One Access resource body → a section.
pub fn resource_to_section(value: &Value, resource: &str) -> AccessResult<Section> {
    section_of(resource_parts(value, resource)?, resource)
}

/// One section → its Access resource document.
pub fn section_to_resource(s: &Section) -> Value {
    let principals = |m: &BTreeMap<String, Vec<String>>| -> Value {
        Value::Object(
            m.iter()
                .map(|(p, actions)| {
                    let names: Vec<&str> =
                        actions.iter().filter_map(|a| action_to_access(a)).collect();
                    (p.clone(), json!(names))
                })
                .collect(),
        )
    };
    let targets: Map<String, Value> = s
        .repositories
        .iter()
        .map(|k| {
            (
                k.clone(),
                json!({"include_patterns": s.include, "exclude_patterns": s.exclude}),
            )
        })
        .collect();
    json!({
        "actions": {"users": principals(&s.users), "groups": principals(&s.groups)},
        "targets": targets,
    })
}

/// An Access permission document → the MVP target (plan task 2.1).
pub fn access_to_target(doc: &Map<String, Value>) -> AccessResult<Target> {
    let name = match doc.get("name") {
        Some(Value::String(n)) => n.trim().to_string(),
        _ => return Err(bad("'name' is required")),
    };
    validate_name("Permission", &name)?;
    let resources = match doc.get("resources") {
        Some(Value::Object(r)) => r,
        _ => return Err(bad("'resources' is required")),
    };
    let mut sections = BTreeMap::new();
    for (resource, value) in resources {
        if value.is_null() {
            continue;
        }
        let kind = section_kind(resource)?;
        sections.insert(kind.to_string(), resource_to_section(value, resource)?);
    }
    if sections.is_empty() {
        return Err(bad("A permission needs at least one resource"));
    }
    Ok(Target { name, sections })
}

/// The MVP target → its Access permission document.
pub fn target_to_access(t: &Target) -> Value {
    let resources: Map<String, Value> = RESOURCES
        .iter()
        .filter_map(|(resource, kind)| {
            t.sections
                .get(*kind)
                .map(|s| (resource.to_string(), section_to_resource(s)))
        })
        .collect();
    json!({"name": t.name, "resources": resources})
}

/// A PATCH of one resource: principals named in `patch` replace their
/// actions (an empty list removes them), others stay; targets named replace
/// theirs (`null` removes one), others stay.
pub fn merge_resource(base: &Section, patch: &Value, resource: &str) -> AccessResult<Section> {
    let given = resource_parts(patch, resource)?;
    let removed: BTreeSet<String> = patch
        .get("targets")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter(|(_, v)| v.is_null())
                .map(|(k, _)| k.clone())
                .collect()
        })
        .unwrap_or_default();
    let mut parts = ResourceParts {
        users: base.users.clone(),
        groups: base.groups.clone(),
        targets: base
            .repositories
            .iter()
            .filter(|k| !removed.contains(*k))
            .map(|k| (k.clone(), (base.include.clone(), base.exclude.clone())))
            .collect(),
    };
    parts.users.extend(given.users);
    parts.groups.extend(given.groups);
    parts.targets.extend(
        given
            .targets
            .into_iter()
            .filter(|(k, _)| !removed.contains(k)),
    );
    section_of(parts, resource)
}

/// The list body: `{permissions:[{name, uri}]}` (+ `cursor` when more follow).
pub fn list_body(root: &str, names: &[String], cursor: Option<String>) -> Value {
    let permissions: Vec<Value> = names
        .iter()
        .map(|n| {
            json!({
                "name": n,
                "uri": format!("{root}{PERMISSIONS_ENDPOINT}/{}", urlencoding::encode(n)),
            })
        })
        .collect();
    let mut body = json!({ "permissions": permissions });
    if let Some(c) = cursor {
        body["cursor"] = json!(c);
    }
    body
}

async fn existing(state: &SharedState, name: &str) -> AccessResult<Target> {
    find_target(state, name)
        .await?
        .ok_or_else(|| not_found(name))
}

/// Check references, write `t` over the stored target, and recompute grants.
async fn replace(state: &SharedState, t: &Target) -> AccessResult<()> {
    check_references(state, t).await?;
    store_target(&state.db, t, true).await?;
    sync_grants(state).await?;
    Ok(())
}

/// `GET /access/api/v2/permissions`.
pub async fn list(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(paging): Query<PageQuery>,
) -> AccessResult<Json<Value>> {
    let names: Vec<String> =
        arsenal_store::query_scalar("SELECT name FROM compat_permission_targets")
            .fetch_all(&state.db)
            .await
            .map_err(|e| AccessError::from(AppError::Database(e.to_string())))?;
    let base = artifactory_base(&headers, &uri);
    let root = base.strip_suffix("/artifactory").unwrap_or(&base);
    let (names, cursor) = page(names, |n| n.as_str(), &paging);
    Ok(Json(list_body(root, &names, cursor)))
}

/// `POST /access/api/v2/permissions`.
pub async fn create(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    body: Bytes,
) -> AccessResult<Response> {
    let t = access_to_target(&parse_object(&body)?)?;
    check_references(&state, &t).await?;
    if !store_target(&state.db, &t, false).await? {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Permission '{}' already exists", t.name),
        ));
    }
    sync_grants(&state).await?;
    let doc = target_to_access(&existing(&state, &t.name).await?);
    Ok((StatusCode::CREATED, Json(doc)).into_response())
}

/// `GET /access/api/v2/permissions/<n>`.
pub async fn get_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    Ok(Json(target_to_access(&existing(&state, &name).await?)))
}

/// `DELETE /access/api/v2/permissions/<n>`.
pub async fn delete(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<StatusCode> {
    if !remove_target(&state, &name).await? {
        return Err(not_found(&name));
    }
    Ok(StatusCode::NO_CONTENT)
}

fn resource_not_found(name: &str, resource: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Permission '{name}' has no resource '{resource}'"),
    )
}

/// `GET /access/api/v2/permissions/<n>/<type>`.
pub async fn get_resource(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((name, resource)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    let kind = section_kind(&resource)?;
    let t = existing(&state, &name).await?;
    let s = t
        .sections
        .get(kind)
        .ok_or_else(|| resource_not_found(&name, &resource))?;
    Ok(Json(section_to_resource(s)))
}

/// `PUT /access/api/v2/permissions/<n>/<type>`: add or replace a resource.
pub async fn put_resource(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((name, resource)): Path<(String, String)>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let kind = section_kind(&resource)?;
    let section = resource_to_section(&Value::Object(parse_object(&body)?), &resource)?;
    let mut t = existing(&state, &name).await?;
    t.sections.insert(kind.to_string(), section);
    replace(&state, &t).await?;
    Ok(Json(section_to_resource(&t.sections[kind])))
}

/// `PATCH /access/api/v2/permissions/<n>/<type>`: merge into a resource.
pub async fn patch_resource(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((name, resource)): Path<(String, String)>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let kind = section_kind(&resource)?;
    let patch = Value::Object(parse_object(&body)?);
    let mut t = existing(&state, &name).await?;
    let base = t
        .sections
        .get(kind)
        .ok_or_else(|| resource_not_found(&name, &resource))?;
    let merged = merge_resource(base, &patch, &resource)?;
    t.sections.insert(kind.to_string(), merged);
    replace(&state, &t).await?;
    Ok(Json(section_to_resource(&t.sections[kind])))
}

/// `DELETE /access/api/v2/permissions/<n>/<type>`: `204`. The last resource
/// of a permission cannot be removed (delete the permission instead).
pub async fn delete_resource(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((name, resource)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    let kind = section_kind(&resource)?;
    let mut t = existing(&state, &name).await?;
    if t.sections.remove(kind).is_none() {
        return Err(resource_not_found(&name, &resource));
    }
    if t.sections.is_empty() {
        return Err(bad(format!(
            "'{resource}' is the last resource of permission '{name}'; delete the permission"
        )));
    }
    replace(&state, &t).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn sample_doc() -> Value {
        json!({
            "name": "p1",
            "resources": {
                "artifact": {
                    "actions": {
                        "users": {"u1": ["READ"]},
                        "groups": {"g1": ["WRITE", "READ", "SCAN"]}
                    },
                    "targets": {
                        "ANY LOCAL": {"include_patterns": ["**"], "exclude_patterns": ["secret/**"]},
                        "libs": {"include_patterns": ["**"], "exclude_patterns": ["secret/**"]}
                    }
                },
                "build": {
                    "actions": {"users": {"u1": ["READ", "MANAGE"]}, "groups": {}},
                    "targets": {"artifactory-build-info": {"include_patterns": ["**"], "exclude_patterns": []}}
                },
                "release_bundle": {
                    "actions": {"users": {}, "groups": {"g1": ["DISTRIBUTE", "ANNOTATE", "DELETE"]}},
                    "targets": {"release-bundles": {"include_patterns": ["a/**"], "exclude_patterns": []}}
                }
            }
        })
    }

    #[test]
    fn every_resource_type_round_trips() {
        let t = access_to_target(&obj(sample_doc())).unwrap();
        assert_eq!(t.name, "p1");
        let repo = &t.sections["repo"];
        assert_eq!(repo.repositories, ["ANY LOCAL", "libs"]);
        assert_eq!(repo.exclude, ["secret/**"]);
        assert_eq!(repo.users["u1"], ["read"]);
        assert_eq!(repo.groups["g1"], ["read", "write", "managedXrayMeta"]);
        assert_eq!(t.sections["build"].users["u1"], ["read", "manage"]);
        assert_eq!(
            t.sections["releaseBundle"].groups["g1"],
            ["annotate", "delete", "distribute"]
        );

        let back = target_to_access(&t);
        assert_eq!(
            back["resources"]["artifact"]["actions"]["groups"]["g1"],
            json!(["READ", "WRITE", "SCAN"])
        );
        assert_eq!(
            back["resources"]["release_bundle"]["targets"]["release-bundles"]["include_patterns"],
            json!(["a/**"])
        );
        // Translating the rendered document again yields the same target.
        assert_eq!(access_to_target(back.as_object().unwrap()).unwrap(), t);
        // ... and the MVP document of it carries the Artifactory shape.
        let af = t.document();
        assert_eq!(af["repo"]["repositories"], json!(["ANY LOCAL", "libs"]));
        assert_eq!(af["repo"]["actions"]["users"]["u1"], json!(["read"]));
        assert_eq!(af["repo"]["exclude-patterns"], json!(["secret/**"]));
    }

    #[test]
    fn actions_map_both_ways() {
        for (access, mvp) in ACTION_NAMES {
            assert_eq!(action_from_access(access), Some(mvp));
            assert!(action_from_access(&access.to_lowercase()).is_some());
            assert_eq!(action_to_access(mvp), Some(access));
        }
        assert_eq!(
            action_from_access("MANAGED_XRAY_META"),
            Some("managedXrayMeta")
        );
        assert_eq!(action_from_access("r"), Some("read"));
        assert_eq!(action_from_access("FLY"), None);
    }

    fn status(doc: Value) -> StatusCode {
        access_to_target(&obj(doc)).unwrap_err().status
    }

    #[test]
    fn invalid_documents_are_refused() {
        let res = |r: Value| json!({"name": "p", "resources": r});
        for doc in [
            json!({"resources": {"artifact": {}}}),
            json!({"name": "a/b", "resources": {"artifact": {}}}),
            json!({"name": "p"}),
            res(json!({})),
            res(json!({"widget": {}})),
            res(json!({"destination": {}})),
            res(json!({"pipeline_source": {}})),
            res(json!({"artifact": {"actions": {"users": {"u": ["FLY"]}}}})),
            res(json!({"artifact": {"actions": {"users": {"u": "READ"}}}})),
            res(json!({"artifact": {"targets": {
                "a": {"include_patterns": ["x/**"]},
                "b": {"include_patterns": ["y/**"]}
            }}})),
        ] {
            assert_eq!(status(doc.clone()), StatusCode::BAD_REQUEST, "{doc}");
        }
    }

    #[test]
    fn defaults_fill_patterns_and_drop_empty_principals() {
        let s = resource_to_section(
            &json!({"actions": {"users": {"u": [], "v": ["READ"]}}, "targets": {"r": {}}}),
            "artifact",
        )
        .unwrap();
        assert_eq!(s.include, ["**"]);
        assert!(s.exclude.is_empty());
        assert!(s.whole_repository());
        assert_eq!(s.users.keys().collect::<Vec<_>>(), ["v"]);
    }

    #[test]
    fn patch_merges_per_principal_and_target() {
        let base = resource_to_section(
            &json!({
                "actions": {"users": {"u": ["READ"], "x": ["READ"]}, "groups": {"g": ["READ", "WRITE"]}},
                "targets": {"ANY LOCAL": {"include_patterns": ["**"]}, "old": {"include_patterns": ["**"]}}
            }),
            "artifact",
        )
        .unwrap();
        let merged = merge_resource(
            &base,
            &json!({
                "actions": {"users": {"u": ["READ", "ANNOTATE"], "x": []}},
                "targets": {"old": null, "new": {"include_patterns": ["**"]}}
            }),
            "artifact",
        )
        .unwrap();
        assert_eq!(merged.users["u"], ["read", "annotate"]);
        assert!(
            !merged.users.contains_key("x"),
            "an empty list drops the user"
        );
        assert_eq!(merged.groups["g"], ["read", "write"], "groups untouched");
        assert_eq!(merged.repositories, ["ANY LOCAL", "new"]);
    }

    #[test]
    fn list_body_has_uris_and_cursor() {
        let body = list_body("http://h", &["a b".to_string()], Some("a b".into()));
        assert_eq!(
            body["permissions"][0]["uri"],
            "http://h/access/api/v2/permissions/a%20b"
        );
        assert_eq!(body["cursor"], "a b");
        assert!(list_body("http://h", &[], None).get("cursor").is_none());
    }
}
