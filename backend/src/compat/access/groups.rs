//! Access v2 groups (plan task 1.3, REQ-ACCESS-009..013, 004):
//!
//! - `POST /access/api/v2/groups` `{name, description, members, auto_join,
//!   admin_privileges, external_id}` → `201` + the group; a taken name is
//!   `409`, a name with any of `/ \ : ; | ? < > * "` is `400`;
//! - `GET /access/api/v2/groups[?limit&cursor]` → a cursor page of
//!   `{group_name, uri}`;
//! - `GET|PATCH|DELETE /access/api/v2/groups/<g>`: the document, a partial
//!   update (`200` + document) and a delete (`204`; member users stay);
//! - `PATCH /access/api/v2/groups/<g>/members` `{add, remove}` → `200` +
//!   document.
//!
//! The rows are the MVP's: `groups`, `user_group_members` and
//! `compat_group_config` through [`crate::compat::security::groups`], so a
//! group made here is the same group `/artifactory/api/security/groups`
//! shows. A group with `admin_privileges` is never auto-join, and its
//! members are effective admins: [`promote_group_admin`] runs in the compat
//! auth middleware. `external_id` is accepted and not stored (the fork has
//! no column for it).

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, patch},
    Extension, Json, Router,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::handlers::groups as native;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::compat::repos::handlers::artifactory_base;
use crate::compat::security::groups::{find_group, member_names, save, GroupInput, GroupRow};
use crate::compat::security::{
    add_memberships, opt_bool, opt_names, opt_str, parse_object, user_ids, INTERNAL_REALM,
};
use crate::error::AppError;

use super::common::{page, validate_name, IdentityReader, PageQuery};

type AccessResult<T> = Result<T, AccessError>;

pub const GROUPS_ENDPOINT: &str = "/access/api/v2/groups";

/// The Access v2 group routes.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(GROUPS_ENDPOINT, get(list).post(create))
        .route(
            "/access/api/v2/groups/{name}",
            get(get_one).patch(update).delete(delete),
        )
        .route(
            "/access/api/v2/groups/{name}/members",
            patch(change_members),
        )
}

/// The validated fields of a create (`with_members`) or update body.
pub(crate) fn input_of(body: &Map<String, Value>, with_members: bool) -> AccessResult<GroupInput> {
    let mut input = GroupInput {
        description: opt_str(body, "description")?.map(str::to_string),
        auto_join: opt_bool(body, "auto_join")?,
        admin_privileges: opt_bool(body, "admin_privileges")?,
        user_names: if with_members {
            opt_names(body, "members")?
        } else {
            None
        },
    };
    // REQ-ACCESS-013: an admin group is kept out of auto-join.
    if input.admin_privileges == Some(true) {
        input.auto_join = Some(false);
    }
    Ok(input)
}

/// The flags to save: an update that grants `admin_privileges` (now or
/// before) never leaves `auto_join` on.
pub(crate) fn effective_flags(input: &GroupInput, base: (bool, bool)) -> (bool, bool) {
    let admin = input.admin_privileges.unwrap_or(base.1);
    let auto_join = input.auto_join.unwrap_or(base.0) && !admin;
    (auto_join, admin)
}

/// The Access v2 group document.
pub fn document(row: &GroupRow, members: &[String]) -> Value {
    json!({
        "name": row.name,
        "description": row.description.clone().unwrap_or_default(),
        "auto_join": row.auto_join.unwrap_or(false),
        "admin_privileges": row.admin_privileges.unwrap_or(false),
        "realm": row.external_source.clone().unwrap_or_else(|| INTERNAL_REALM.to_string()),
        "members": members,
    })
}

/// The list body: `{groups:[{group_name, uri}]}` (+ `cursor` when more follow).
pub fn list_body(root: &str, names: &[String], cursor: Option<String>) -> Value {
    let groups: Vec<Value> = names
        .iter()
        .map(|n| {
            json!({
                "group_name": n,
                "uri": format!("{root}{GROUPS_ENDPOINT}/{}", urlencoding::encode(n)),
            })
        })
        .collect();
    let mut body = json!({ "groups": groups });
    if let Some(c) = cursor {
        body["cursor"] = json!(c);
    }
    body
}

fn not_found(name: &str) -> AccessError {
    AccessError::new(StatusCode::NOT_FOUND, format!("Group not found: {name}"))
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

async fn existing(state: &SharedState, name: &str) -> AccessResult<GroupRow> {
    find_group(state, name)
        .await?
        .ok_or_else(|| not_found(name))
}

async fn document_of(state: &SharedState, name: &str) -> AccessResult<Value> {
    let row = existing(state, name).await?;
    let members = member_names(state, row.id).await?;
    Ok(document(&row, &members))
}

/// `GET /access/api/v2/groups`.
pub async fn list(
    State(state): State<SharedState>,
    IdentityReader(_): IdentityReader,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(paging): Query<PageQuery>,
) -> AccessResult<Json<Value>> {
    let names: Vec<String> = arsenal_store::query_scalar("SELECT name FROM groups")
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?;
    let base = artifactory_base(&headers, &uri);
    let root = base.strip_suffix("/artifactory").unwrap_or(&base);
    let (names, cursor) = page(names, |n| n.as_str(), &paging);
    Ok(Json(list_body(root, &names, cursor)))
}

/// `POST /access/api/v2/groups`.
pub async fn create(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    body: Bytes,
) -> AccessResult<Response> {
    let body = parse_object(&body)?;
    let name = match body.get("name") {
        Some(Value::String(n)) => n.trim().to_string(),
        _ => {
            return Err(AccessError::new(
                StatusCode::BAD_REQUEST,
                "'name' is required",
            ))
        }
    };
    validate_name("Group", &name)?;
    let input = input_of(&body, true)?;
    if find_group(&state, &name).await?.is_some() {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Group '{name}' already exists"),
        ));
    }
    // Resolve members first so an unknown user creates nothing.
    let members = match &input.user_names {
        Some(names) => user_ids(&state.db, names).await?,
        None => Vec::new(),
    };
    let created = native::create_group(
        State(state.clone()),
        Extension(Some(auth)),
        Json(native::CreateGroupRequest {
            name: name.clone(),
            description: input.description.clone(),
        }),
    )
    .await?;
    let group_id = created.0.id;
    save(&state, group_id, &input, (false, false)).await?;
    let pairs: Vec<_> = members.into_iter().map(|u| (u, group_id)).collect();
    add_memberships(&state, &pairs).await?;
    let doc = document_of(&state, &name).await?;
    Ok((StatusCode::CREATED, Json(doc)).into_response())
}

/// `GET /access/api/v2/groups/<name>`.
pub async fn get_one(
    State(state): State<SharedState>,
    IdentityReader(_): IdentityReader,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    Ok(Json(document_of(&state, &name).await?))
}

/// `PATCH /access/api/v2/groups/<name>`.
pub async fn update(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let input = input_of(&parse_object(&body)?, false)?;
    let row = existing(&state, &name).await?;
    let base = (
        row.auto_join.unwrap_or(false),
        row.admin_privileges.unwrap_or(false),
    );
    let (auto_join, admin) = effective_flags(&input, base);
    let input = GroupInput {
        auto_join: Some(auto_join),
        admin_privileges: Some(admin),
        ..input
    };
    save(&state, row.id, &input, base).await?;
    if admin != base.1 {
        // Admin status of every member changed.
        state.permission_service.invalidate_cache();
    }
    Ok(Json(document_of(&state, &name).await?))
}

/// `DELETE /access/api/v2/groups/<name>`: memberships cascade, users stay.
pub async fn delete(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<StatusCode> {
    let row = existing(&state, &name).await?;
    native::delete_group(State(state.clone()), Extension(Some(auth)), Path(row.id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The `{add, remove}` user names of a `PATCH .../members` body.
pub fn member_change(body: &Map<String, Value>) -> AccessResult<(Vec<String>, Vec<String>)> {
    Ok((
        opt_names(body, "add")?.unwrap_or_default(),
        opt_names(body, "remove")?.unwrap_or_default(),
    ))
}

async fn remove_members(state: &SharedState, group_id: Uuid, users: &[Uuid]) -> AccessResult<()> {
    arsenal_store::query(
        "DELETE FROM user_group_members m USING groups g \
         WHERE m.group_id = g.id AND g.id = $1 AND g.external_source IS NULL \
           AND m.user_id = ANY($2)",
    )
    .bind(group_id)
    .bind(users)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    state.permission_service.invalidate_cache();
    Ok(())
}

/// `PATCH /access/api/v2/groups/<name>/members`.
pub async fn change_members(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let (add, remove) = member_change(&parse_object(&body)?)?;
    let row = existing(&state, &name).await?;
    // An external (LDAP/SSO) group's members come from its source: adds are
    // refused like removes (review m8).
    if row.external_source.is_some() && !add.is_empty() {
        return Err(AccessError::new(
            StatusCode::BAD_REQUEST,
            format!("Cannot change the members of external group '{name}'"),
        ));
    }
    // Resolve both lists before writing anything.
    let add_ids = user_ids(&state.db, &add).await?;
    let remove_ids = user_ids(&state.db, &remove).await?;
    let pairs: Vec<_> = add_ids
        .into_iter()
        .filter(|u| !remove_ids.contains(u))
        .map(|u| (u, row.id))
        .collect();
    add_memberships(&state, &pairs).await?;
    if !remove_ids.is_empty() {
        remove_members(&state, row.id, &remove_ids).await?;
    }
    Ok(Json(document_of(&state, &name).await?))
}

/// Whether `user_id` belongs to a group whose compat config grants
/// `admin_privileges`.
pub async fn in_admin_group(db: &StorePool, user_id: Uuid) -> Result<bool, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM user_group_members m \
         JOIN compat_group_config c ON c.group_id = m.group_id \
         WHERE m.user_id = $1 AND c.admin_privileges)",
    )
    .bind(user_id)
    .fetch_one(db)
    .await
}

/// `ext` as an admin when `via_admin_group`, exactly as if the user row
/// carried `is_admin`: a token's action ceiling still gates admin (the
/// native `with_scope_gated_admin` rule) and its repository restriction
/// (`allowed_repo_ids`) is left untouched, so nothing a token was minted
/// without is granted.
pub fn promoted(mut ext: AuthExtension, via_admin_group: bool) -> AuthExtension {
    if via_admin_group && !ext.is_admin {
        ext.is_admin = ext.has_scope("admin");
    }
    ext
}

/// Fold group `admin_privileges` into a resolved compat principal
/// (REQ-ACCESS-013). Fails closed: a lookup error leaves `ext` unchanged.
pub async fn promote_group_admin(db: &StorePool, ext: AuthExtension) -> AuthExtension {
    if ext.is_admin || ext.is_service_account {
        return ext;
    }
    match in_admin_group(db, ext.user_id).await {
        Ok(via) => promoted(ext, via),
        Err(e) => {
            tracing::warn!(error = %e, "admin-group lookup failed; not promoting");
            ext
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::auth::unscoped_admin_refusal;
    use crate::models::access_scope::AccessScope;

    fn obj(s: &str) -> Map<String, Value> {
        parse_object(s.as_bytes()).unwrap()
    }

    fn row() -> GroupRow {
        GroupRow {
            id: Uuid::nil(),
            name: "devs".into(),
            description: Some("d".into()),
            external_source: None,
            auto_join: Some(true),
            admin_privileges: None,
        }
    }

    #[test]
    fn input_reads_access_keys_and_members_only_on_create() {
        let body = obj(r#"{"description":"x","auto_join":true,"members":["a"],"external_id":"e"}"#);
        let created = input_of(&body, true).unwrap();
        assert_eq!(created.description.as_deref(), Some("x"));
        assert_eq!(created.auto_join, Some(true));
        assert_eq!(created.admin_privileges, None);
        assert_eq!(created.user_names, Some(vec!["a".to_string()]));
        assert_eq!(input_of(&body, false).unwrap().user_names, None);
        let bad = obj(r#"{"auto_join":"yes"}"#);
        assert_eq!(
            input_of(&bad, true).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn admin_groups_are_never_auto_join() {
        let input = input_of(&obj(r#"{"auto_join":true,"admin_privileges":true}"#), true).unwrap();
        assert_eq!(input.auto_join, Some(false));
        // An update that only sets auto_join on an admin group keeps it off.
        let only_join = input_of(&obj(r#"{"auto_join":true}"#), false).unwrap();
        assert_eq!(effective_flags(&only_join, (false, true)), (false, true));
        assert_eq!(effective_flags(&only_join, (false, false)), (true, false));
        let empty = input_of(&obj("{}"), false).unwrap();
        assert_eq!(effective_flags(&empty, (true, false)), (true, false));
    }

    #[test]
    fn document_and_list_shapes() {
        let doc = document(&row(), &["bob".to_string()]);
        assert_eq!(doc["name"], "devs");
        assert_eq!(doc["description"], "d");
        assert_eq!(doc["auto_join"], true);
        assert_eq!(doc["admin_privileges"], false);
        assert_eq!(doc["realm"], "internal");
        assert_eq!(doc["members"], json!(["bob"]));

        let v = list_body("http://h", &["a b".to_string()], Some("a b".into()));
        assert_eq!(
            v,
            json!({"groups": [{"group_name": "a b", "uri": "http://h/access/api/v2/groups/a%20b"}],
                   "cursor": "a b"})
        );
        assert!(list_body("http://h", &[], None).get("cursor").is_none());
    }

    #[test]
    fn member_change_parsing() {
        let (add, remove) = member_change(&obj(r#"{"add":["a"],"remove":["b"]}"#)).unwrap();
        assert_eq!(add, ["a"]);
        assert_eq!(remove, ["b"]);
        let (add, remove) = member_change(&obj("{}")).unwrap();
        assert!(add.is_empty() && remove.is_empty());
        assert!(member_change(&obj(r#"{"add":"a"}"#)).is_err());
    }

    fn ext(scopes: Option<&[&str]>, repos: AccessScope) -> AuthExtension {
        AuthExtension {
            username: "m".into(),
            is_admin: false,
            scopes: scopes.map(|s| s.iter().map(|x| x.to_string()).collect()),
            allowed_repo_ids: repos,
            ..Default::default()
        }
    }

    #[test]
    fn group_admin_promotion_respects_token_limits() {
        // Full credential of a member: an instance admin.
        let full = promoted(ext(None, AccessScope::Admin), true);
        assert!(full.is_admin);
        assert!(unscoped_admin_refusal(&full).is_none());
        // Not a member: unchanged.
        assert!(!promoted(ext(None, AccessScope::Admin), false).is_admin);
        // A token without the admin action stays non-admin.
        let read = promoted(ext(Some(&["read"]), AccessScope::Admin), true);
        assert!(!read.is_admin);
        // A repository-restricted credential keeps its restriction, so the
        // instance-wide admin APIs stay refused.
        let restricted = promoted(ext(None, AccessScope::Restricted(vec![])), true);
        assert!(restricted.is_admin);
        assert_eq!(restricted.allowed_repo_ids, AccessScope::Restricted(vec![]));
        assert!(unscoped_admin_refusal(&restricted).is_some());
    }

    #[test]
    fn routes_build_without_conflicts() {
        let _ = routes();
    }
}
