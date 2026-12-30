//! `GET /service/rest/atlas/security-diagnostic/user/{userId}`
//! (REQ-NEXUS-SECURITY-047).
//!
//! The user object with every role resolved recursively: each role carries
//! its privileges (keyed by name, with the permission string of N4.3) and
//! its nested roles (keyed by id). Authorization is the endpoint table's
//! `nexus:atlas:read`, so only administrators get past it; an unknown user
//! is Siesta's 404 with the fault id also in `X-Siesta-FaultId`.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde::{ser::SerializeMap, Serialize, Serializer};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json;

use super::privileges::{self, ApiPrivilege};
use super::users::{self, ApiUser, ListQuery};

pub const DIAGNOSTIC_USER: &str = "/service/rest/atlas/security-diagnostic/user/{id}";

/// The entity version Nexus reports; the fork keeps no revision counter.
const VERSION: u64 = 1;

pub fn routes() -> Router<SharedState> {
    Router::new().route(DIAGNOSTIC_USER, get(diagnose))
}

/// A Nexus role as the diagnostic needs it (the raw description: `None`
/// when none was given).
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct RoleRow {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub source: String,
    pub privileges: Vec<String>,
    pub roles: Vec<String>,
}

const ROLE_ROWS: &str = "SELECT r.name AS id, c.name, r.description, c.source, \
        c.privileges, c.child_roles AS roles \
     FROM roles r JOIN nexus_role_config c ON c.role_id = r.id";

fn db_err(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

/// Key/value pairs serialized as a JSON object in the given order
/// (`serde_json::Map` would sort them; jq and Nexus keep insertion order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ordered(pub Vec<(&'static str, String)>);

impl Serialize for Ordered {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        let mut m = ser.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

/// The privilege entry: exactly `{name, description, permission, version,
/// properties}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrivilegeEntry {
    pub name: String,
    pub description: String,
    pub permission: String,
    pub version: u64,
    pub properties: Ordered,
}

impl PrivilegeEntry {
    pub fn of(p: &ApiPrivilege) -> Self {
        Self {
            name: p.name.clone(),
            description: p.description.clone(),
            permission: p.permission(),
            version: VERSION,
            properties: Ordered(p.properties()),
        }
    }
}

/// A resolved role: exactly `{name, description, source, version,
/// privileges, roles}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoleEntry {
    pub name: String,
    pub description: Option<String>,
    pub source: String,
    pub version: u64,
    pub privileges: BTreeMap<String, PrivilegeEntry>,
    pub roles: BTreeMap<String, RoleEntry>,
}

/// The `roles` object of `ids`, each resolved recursively. Unknown roles
/// are left out; a role already on the current path is not expanded again
/// (cycle guard), so the output is always finite.
pub fn resolve_roles(
    ids: &[String],
    roles: &HashMap<String, RoleRow>,
    privs: &HashMap<String, ApiPrivilege>,
    path: &mut HashSet<String>,
) -> BTreeMap<String, RoleEntry> {
    let mut out = BTreeMap::new();
    for id in ids {
        let Some(r) = roles.get(id) else { continue };
        if !path.insert(id.clone()) {
            continue;
        }
        let privileges = r
            .privileges
            .iter()
            .filter_map(|n| privs.get(n).map(|p| (n.clone(), PrivilegeEntry::of(p))))
            .collect();
        let nested = resolve_roles(&r.roles, roles, privs, path);
        path.remove(id);
        out.insert(
            id.clone(),
            RoleEntry {
                name: r.name.clone(),
                description: r.description.clone(),
                source: r.source.clone(),
                version: VERSION,
                privileges,
                roles: nested,
            },
        );
    }
    out
}

/// The `user` object: exactly the nine fields of REQ-047.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserEntry {
    pub user_id: String,
    pub first_name: String,
    pub last_name: String,
    pub name: String,
    pub email_address: String,
    pub source: String,
    pub status: String,
    pub version: u64,
    pub roles: BTreeMap<String, RoleEntry>,
}

impl UserEntry {
    pub fn of(u: &ApiUser, roles: BTreeMap<String, RoleEntry>) -> Self {
        Self {
            user_id: u.user_id.clone(),
            first_name: u.first_name.clone(),
            last_name: u.last_name.clone(),
            name: format!("{} {}", u.first_name, u.last_name)
                .trim()
                .to_string(),
            email_address: u.email_address.clone(),
            source: u.source.clone(),
            status: u.status.clone(),
            version: VERSION,
            roles,
        }
    }
}

#[derive(Serialize)]
struct Diagnostic {
    user: UserEntry,
}

/// Every privilege name reachable from `ids`.
fn reachable_privileges(ids: &[String], roles: &HashMap<String, RoleRow>) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut out = HashSet::new();
    let mut stack: Vec<&String> = ids.iter().collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(r) = roles.get(id) {
            out.extend(r.privileges.iter().cloned());
            stack.extend(r.roles.iter());
        }
    }
    out
}

async fn diagnose(State(state): State<SharedState>, Path(id): Path<String>) -> Response {
    match build(&state, &id).await {
        Ok(v) => json::pretty(&v),
        Err(e) => e.into_response(),
    }
}

async fn build(state: &SharedState, id: &str) -> NexusResult<Diagnostic> {
    let natives = users::load(&state.db, Some(id)).await.map_err(db_err)?;
    let query = ListQuery {
        user_id: Some(id.to_string()),
        source: None,
    };
    let user = users::select(natives, &query)
        .into_iter()
        .find(|u| u.user_id == id)
        .ok_or_else(|| NexusError::siesta(StatusCode::NOT_FOUND))?;

    let rows: Vec<RoleRow> = arsenal_store::query_as(ROLE_ROWS)
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?;
    let roles: HashMap<String, RoleRow> = rows.into_iter().map(|r| (r.id.clone(), r)).collect();
    let mut privs = HashMap::new();
    for name in reachable_privileges(&user.roles, &roles) {
        if let Some(p) = privileges::lookup(&state.db, &name).await.map_err(db_err)? {
            privs.insert(name, p);
        }
    }
    let resolved = resolve_roles(&user.roles, &roles, &privs, &mut HashSet::new());
    Ok(Diagnostic {
        user: UserEntry::of(&user, resolved),
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn role(id: &str, privs: &[&str], children: &[&str]) -> RoleRow {
        RoleRow {
            id: id.into(),
            name: id.into(),
            description: None,
            source: "default".into(),
            privileges: privs.iter().map(|s| s.to_string()).collect(),
            roles: children.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn privilege(kind: &str, v: Value) -> ApiPrivilege {
        let mut p: ApiPrivilege = serde_json::from_value(v).unwrap();
        p.kind = kind.into();
        p
    }

    fn app_priv(name: &str) -> ApiPrivilege {
        privilege(
            "application",
            json!({"name": name, "domain": "users", "actions": ["READ"]}),
        )
    }

    fn keys(v: &Value) -> Vec<String> {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    }

    #[test]
    fn privilege_entry_has_the_five_fields_and_the_permission() {
        let e = serde_json::to_value(PrivilegeEntry::of(&app_priv("p"))).unwrap();
        assert_eq!(
            keys(&e),
            ["description", "name", "permission", "properties", "version"]
        );
        assert_eq!(e["permission"], "nexus:users:read");
        assert_eq!(e["description"], "");
        assert!(e["version"].is_number());
    }

    #[test]
    fn properties_keep_nexus_key_order() {
        let p = privilege(
            "repository-content-selector",
            json!({"name":"p","format":"raw","repository":"r","contentSelector":"s","actions":["READ"]}),
        );
        let text = serde_json::to_string(&PrivilegeEntry::of(&p).properties).unwrap();
        assert_eq!(
            text,
            r#"{"format":"raw","contentSelector":"s","repository":"r","actions":"read"}"#
        );
    }

    #[test]
    fn roles_resolve_recursively_with_null_description_and_cycle_guard() {
        let roles: HashMap<String, RoleRow> = [
            role("parent", &[], &["child", "missing"]),
            role("child", &["p"], &["parent"]),
        ]
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();
        let privs: HashMap<String, ApiPrivilege> = [("p".to_string(), app_priv("p"))].into();
        let out = resolve_roles(&["parent".into()], &roles, &privs, &mut HashSet::new());
        let v = serde_json::to_value(&out).unwrap();
        let parent = &v["parent"];
        assert_eq!(
            keys(parent),
            [
                "description",
                "name",
                "privileges",
                "roles",
                "source",
                "version"
            ]
        );
        assert!(parent["description"].is_null());
        assert_eq!(keys(&parent["roles"]), ["child"]);
        let child = &parent["roles"]["child"];
        assert_eq!(child["privileges"]["p"]["permission"], "nexus:users:read");
        // the cycle back to `parent` is not expanded
        assert_eq!(child["roles"], json!({}));
    }

    #[test]
    fn user_entry_has_the_nine_fields_and_a_joined_name() {
        let u = users::builtin_anonymous();
        let e = serde_json::to_value(UserEntry::of(&u, BTreeMap::new())).unwrap();
        assert_eq!(
            keys(&e),
            [
                "emailAddress",
                "firstName",
                "lastName",
                "name",
                "roles",
                "source",
                "status",
                "userId",
                "version"
            ]
        );
        assert_eq!(e["name"], "Anonymous User");
    }

    #[test]
    fn reachable_privileges_follow_child_roles() {
        let roles: HashMap<String, RoleRow> =
            [role("a", &["p1"], &["b"]), role("b", &["p2"], &["a"])]
                .into_iter()
                .map(|r| (r.id.clone(), r))
                .collect();
        let got = reachable_privileges(&["a".into()], &roles);
        assert_eq!(got, ["p1".to_string(), "p2".to_string()].into());
    }
}
