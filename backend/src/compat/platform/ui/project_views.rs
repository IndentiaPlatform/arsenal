//! Access UI project and token views (plan task 12.2, REQ-ACCESS-060, 062).
//!
//! - Projects: the list, one project, its resources and roles reuse the v1
//!   Access handlers and stores (an unknown project answers their `404`
//!   "Could not find project"). The environment view lists the global
//!   environments (the built-in `DEV` and `PROD` among them) for any key, and
//!   a known project's own after them, as the original does.
//! - Tokens: a page (at most [`TOKEN_PAGE`]) of the signed-in user's own
//!   live tokens, never another user's, even for an admin. Metadata only.

use axum::{
    extract::{Path, Query, State},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::access::common::PageQuery;
use crate::compat::access::environments::{list_environments, Environment};
use crate::compat::access::project_helpers::read_resources;
use crate::compat::access::project_scope::{get_project_role, list_project_roles};
use crate::compat::access::projects::{find_project, list_projects, read, Project};
use crate::compat::access::roles::RoleScope;
use crate::compat::access_tokens::{is_revocable, listed_tokens};
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::AccessError;

use super::views::ACCESS_UI;
use super::{ui_page, ui_route};

type AccessResult<T> = Result<T, AccessError>;

/// Longest token page of the UI.
pub const TOKEN_PAGE: usize = 15;

/// The project and token view routes.
pub fn routes() -> Router<SharedState> {
    let p = |rest: &str| format!("{ACCESS_UI}/projects{rest}");
    let mut router = Router::new();
    router = ui_route(router, &p(""), get(projects));
    router = ui_route(router, &p("/{key}"), get(read));
    router = ui_route(router, &p("/{key}/environments"), get(environments));
    router = ui_route(router, &p("/{key}/resources"), get(read_resources));
    router = ui_route(router, &p("/{key}/roles"), get(project_roles));
    router = ui_route(router, &p("/{key}/roles/{name}"), get(get_project_role));
    ui_route(router, &format!("{ACCESS_UI}/tokens"), get(tokens))
}

/// The UI project document: the Access one plus `name`.
pub fn project_doc(p: &Project) -> Value {
    let mut doc = p.document();
    doc["name"] = json!(p.display_name);
    doc
}

/// `{environments:[{environment:{id,name}}]}`.
pub fn environments_doc(envs: &[Environment]) -> Value {
    let list: Vec<Value> = envs
        .iter()
        .map(|e| json!({ "environment": { "id": e.name, "name": e.name } }))
        .collect();
    json!({ "environments": list })
}

async fn projects(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let list: Vec<Value> = list_projects(&state.db)
        .await?
        .iter()
        .map(project_doc)
        .collect();
    Ok(Json(json!({ "projects": list })))
}

async fn environments(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<Json<Value>> {
    let mut envs = list_environments(&state.db, RoleScope::Global).await?;
    if let Some(project) = find_project(&state.db, &key).await? {
        envs.extend(list_environments(&state.db, RoleScope::Project(project.id)).await?);
    }
    Ok(Json(environments_doc(&envs)))
}

async fn project_roles(
    state: State<SharedState>,
    admin: CompatAdmin,
    key: Path<String>,
) -> AccessResult<Json<Value>> {
    let Json(roles) = list_project_roles(state, admin, key).await?;
    Ok(Json(json!({ "roles": roles })))
}

/// One token of the UI list: the Access metadata, with the expiry as
/// `expiration_time` and `revocable` derived from refreshability and
/// lifetime (`force_revocable` is not in the listed metadata, so such a
/// short-lived token may be under-reported as not revocable, never the
/// reverse).
pub fn ui_token(mut t: Value) -> Value {
    let issued = t["issued_at"].as_i64();
    let expiry = t.get("expiry").and_then(Value::as_i64);
    let refreshable = t["refreshable"].as_bool().unwrap_or(false);
    let ttl = expiry.zip(issued).map(|(e, i)| e - i);
    if let Some(map) = t.as_object_mut() {
        map.remove("expiry");
        map.insert("expiration_time".into(), json!(expiry));
        map.insert(
            "revocable".into(),
            json!(is_revocable(refreshable, false, false, ttl)),
        );
        map.entry("description").or_insert(json!(""));
    }
    t
}

/// Whether listed token `t` belongs to `username` (its `subject`).
pub fn owned_by(t: &Value, username: &str) -> bool {
    t["subject"]
        .as_str()
        .and_then(|s| s.rsplit_once("/users/"))
        .is_some_and(|(_, u)| u == username)
}

async fn tokens(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Query(mut paging): Query<PageQuery>,
) -> AccessResult<Json<Value>> {
    let own: Vec<Value> = listed_tokens(&state.db, &user)
        .await
        .map_err(AccessError::from)?
        .into_iter()
        .filter(|t| owned_by(t, &user.username))
        .map(ui_token)
        .collect();
    paging.limit = Some(paging.limit.map_or(TOKEN_PAGE, |n| n.clamp(1, TOKEN_PAGE)));
    let (page, cursor) = ui_page(own, |t| t["token_id"].as_str().unwrap_or(""), &paging);
    Ok(Json(json!({ "tokens": page, "cursor": cursor })))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_token_renames_the_expiry_and_adds_revocable() {
        let t = ui_token(json!({
            "token_id": "a", "subject": "jfac@x/users/u", "scope": "s",
            "issued_at": 100, "expiry": 100 + 24 * 3600, "refreshable": false,
        }));
        assert_eq!(t["expiration_time"], 100 + 24 * 3600);
        assert!(t.get("expiry").is_none());
        assert_eq!(t["revocable"], true);
        assert_eq!(t["description"], "");
        // A short, non-refreshable token is not revocable (REQ-ACCESS-035).
        let short = ui_token(json!({"issued_at": 0, "expiry": 4 * 3600, "refreshable": false}));
        assert_eq!(short["revocable"], false);
        let never = ui_token(json!({"issued_at": 0, "refreshable": false}));
        assert_eq!(never["expiration_time"], Value::Null);
        assert_eq!(never["revocable"], true);
    }

    #[test]
    fn only_the_callers_tokens_are_owned() {
        let t = json!({"subject": "jfac@artifact-keeper/users/alice"});
        assert!(owned_by(&t, "alice"));
        assert!(!owned_by(&t, "ali"));
        assert!(!owned_by(&t, "bob"));
        assert!(!owned_by(&json!({}), "alice"));
    }

    #[test]
    fn environments_doc_nests_id_and_name() {
        let doc = environments_doc(&[Environment {
            name: "DEV".into(),
            builtin: true,
        }]);
        assert_eq!(doc["environments"][0]["environment"]["id"], "DEV");
        assert_eq!(doc["environments"][0]["environment"]["name"], "DEV");
    }

    #[test]
    fn routes_build_without_conflicts() {
        let _ = routes();
    }
}
