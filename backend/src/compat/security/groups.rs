//! `/artifactory/api/security/groups[/<name>]` (REQ-SECURITY-014..016).
//!
//! - `PUT <name>` creates the group through the fork's `create_group`
//!   (`201`), or replaces the description and flags of an existing one
//!   (`201`, as the original answers and the terraform provider requires).
//!   `userNames` adds those users on create and becomes the exact member
//!   set on replace.
//! - `POST <name>` updates the given fields; `userNames` adds members
//!   (REQ-SECURITY-015). `404` for an unknown group.
//! - `GET <name>[?includeUsers=true]` returns `name`, `description`,
//!   `autoJoin`, `adminPrivileges`, `realm` (and `userNames`); `GET` lists
//!   `{name, uri}`.
//! - `DELETE <name>` goes through the fork's `delete_group`; memberships
//!   cascade, so permissions granted only through the group stop applying.
//!
//! `autoJoin` and `adminPrivileges` live in `compat_group_config`.
//! `adminPrivileges` makes the members admins on the compat routes
//! (`crate::compat::access::groups::promote_group_admin`).

use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::handlers::groups as native;
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::handlers::artifactory_base;

use super::{
    add_memberships, db_err, opt_bool, opt_names, opt_str, parse_object, security_uri, text_ok,
    user_ids, ApiResult, INTERNAL_REALM,
};

/// A group row with its Artifactory flags.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct GroupRow {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub external_source: Option<String>,
    pub auto_join: Option<bool>,
    pub admin_privileges: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
pub struct GetQuery {
    #[serde(rename = "includeUsers")]
    pub include_users: Option<bool>,
}

/// The Artifactory group document.
pub fn group_document(row: &GroupRow, user_names: Option<&[String]>) -> Value {
    let mut doc = json!({
        "name": row.name,
        "description": row.description.clone().unwrap_or_default(),
        "autoJoin": row.auto_join.unwrap_or(false),
        "adminPrivileges": row.admin_privileges.unwrap_or(false),
        "realm": row.external_source.clone().unwrap_or_else(|| INTERNAL_REALM.to_string()),
    });
    if let Some(names) = user_names {
        doc["userNames"] = json!(names);
    }
    doc
}

/// The validated fields of a group create/update body.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct GroupInput {
    pub(crate) description: Option<String>,
    pub(crate) auto_join: Option<bool>,
    pub(crate) admin_privileges: Option<bool>,
    pub(crate) user_names: Option<Vec<String>>,
}

impl GroupInput {
    fn parse(body: &Map<String, Value>) -> ApiResult<Self> {
        Ok(Self {
            description: opt_str(body, "description")?.map(str::to_string),
            auto_join: opt_bool(body, "autoJoin")?,
            admin_privileges: opt_bool(body, "adminPrivileges")?,
            user_names: opt_names(body, "userNames")?,
        })
    }
}

pub(crate) async fn find_group(state: &SharedState, name: &str) -> ApiResult<Option<GroupRow>> {
    arsenal_store::query_as::<_, GroupRow>(
        "SELECT g.id, g.name, g.description, g.external_source, c.auto_join, c.admin_privileges \
         FROM groups g LEFT JOIN compat_group_config c ON c.group_id = g.id \
         WHERE g.name = $1",
    )
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)
}

fn unknown_group(name: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("Group '{name}' does not exist"))
}

pub(crate) async fn member_names(state: &SharedState, group_id: Uuid) -> ApiResult<Vec<String>> {
    arsenal_store::query_scalar(
        "SELECT u.username FROM user_group_members m JOIN users u ON u.id = m.user_id \
         WHERE m.group_id = $1 ORDER BY u.username",
    )
    .bind(group_id)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

/// Write the description (when given) and the flags: `base` supplies the
/// value of every flag the input omits.
pub(crate) async fn save(
    state: &SharedState,
    group_id: Uuid,
    input: &GroupInput,
    base: (bool, bool),
) -> ApiResult<()> {
    if let Some(d) = &input.description {
        arsenal_store::query(
            "UPDATE groups SET description = $2, updated_at = NOW() WHERE id = $1",
        )
        .bind(group_id)
        .bind(d)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    }
    // An admin group never auto-joins new users (review m1), as in the
    // Access groups API.
    let (auto_join, admin) = crate::compat::access::groups::effective_flags(input, base);
    arsenal_store::query(
        "INSERT INTO compat_group_config (group_id, auto_join, admin_privileges) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (group_id) DO UPDATE SET auto_join = $2, admin_privileges = $3, \
           updated_at = now()",
    )
    .bind(group_id)
    .bind(auto_join)
    .bind(admin)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(())
}

async fn add_users(state: &SharedState, group_id: Uuid, input: &GroupInput) -> ApiResult<()> {
    if let Some(names) = &input.user_names {
        let ids = user_ids(&state.db, names).await?;
        let pairs: Vec<_> = ids.into_iter().map(|u| (u, group_id)).collect();
        add_memberships(state, &pairs).await?;
    }
    Ok(())
}

/// Make `names` the exact member set of an internal group (a `PUT` replace
/// recreates the group with these users). Every name must exist.
async fn replace_members(state: &SharedState, group_id: Uuid, names: &[String]) -> ApiResult<()> {
    let ids = user_ids(&state.db, names).await?;
    arsenal_store::query(
        "DELETE FROM user_group_members m USING groups g \
         WHERE m.group_id = g.id AND g.id = $1 AND g.external_source IS NULL \
           AND NOT (m.user_id = ANY($2))",
    )
    .bind(group_id)
    .bind(&ids)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    let pairs: Vec<_> = ids.into_iter().map(|u| (u, group_id)).collect();
    add_memberships(state, &pairs).await
}

/// `GET /artifactory/api/security/groups`.
pub async fn list(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> ApiResult<Json<Value>> {
    let names: Vec<String> = arsenal_store::query_scalar("SELECT name FROM groups ORDER BY name")
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?;
    let base = artifactory_base(&headers, &uri);
    Ok(Json(list_body(&base, &names)))
}

pub fn list_body(base: &str, names: &[String]) -> Value {
    Value::Array(
        names
            .iter()
            .map(|n| json!({"name": n, "uri": security_uri(base, "groups", n)}))
            .collect(),
    )
}

/// `GET /artifactory/api/security/groups/<name>`.
pub async fn get_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
    Query(q): Query<GetQuery>,
) -> ApiResult<Json<Value>> {
    let row = find_group(&state, &name)
        .await?
        .ok_or_else(|| unknown_group(&name))?;
    let users = match q.include_users {
        Some(true) => Some(member_names(&state, row.id).await?),
        _ => None,
    };
    Ok(Json(group_document(&row, users.as_deref())))
}

/// `PUT /artifactory/api/security/groups/<name>`: create or replace.
pub async fn create_or_replace(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let input = GroupInput::parse(&parse_object(&body)?)?;
    if let Some(row) = find_group(&state, &name).await? {
        // Replace: an omitted description or flag takes its default.
        let input = GroupInput {
            description: Some(input.description.clone().unwrap_or_default()),
            ..input
        };
        save(&state, row.id, &input, (false, false)).await?;
        if let Some(names) = &input.user_names {
            replace_members(&state, row.id, names).await?;
        }
        return Ok(text_ok(StatusCode::CREATED, String::new()));
    }
    // Resolve members first so an unknown user creates nothing.
    if let Some(names) = &input.user_names {
        user_ids(&state.db, names).await?;
    }
    let created = native::create_group(
        State(state.clone()),
        Extension(Some(auth)),
        Json(native::CreateGroupRequest {
            name,
            description: input.description.clone(),
        }),
    )
    .await?;
    let group_id = created.0.id;
    save(&state, group_id, &input, (false, false)).await?;
    add_users(&state, group_id, &input).await?;
    Ok(text_ok(StatusCode::CREATED, String::new()))
}

/// `POST /artifactory/api/security/groups/<name>`: partial update.
pub async fn update(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let input = GroupInput::parse(&parse_object(&body)?)?;
    let row = find_group(&state, &name)
        .await?
        .ok_or_else(|| unknown_group(&name))?;
    let base = (
        row.auto_join.unwrap_or(false),
        row.admin_privileges.unwrap_or(false),
    );
    save(&state, row.id, &input, base).await?;
    add_users(&state, row.id, &input).await?;
    Ok(text_ok(StatusCode::OK, String::new()))
}

/// `DELETE /artifactory/api/security/groups/<name>`.
pub async fn delete(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    let row = find_group(&state, &name)
        .await?
        .ok_or_else(|| unknown_group(&name))?;
    native::delete_group(State(state.clone()), Extension(Some(auth)), Path(row.id)).await?;
    Ok(text_ok(
        StatusCode::OK,
        format!("Group '{name}' has been removed successfully."),
    ))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> GroupRow {
        GroupRow {
            id: Uuid::nil(),
            name: "readers".into(),
            description: None,
            external_source: None,
            auto_join: Some(true),
            admin_privileges: None,
        }
    }

    #[test]
    fn document_fields() {
        let doc = group_document(&row(), None);
        assert_eq!(doc["name"], "readers");
        assert_eq!(doc["description"], "");
        assert_eq!(doc["autoJoin"], true);
        assert_eq!(doc["adminPrivileges"], false);
        assert_eq!(doc["realm"], INTERNAL_REALM);
        assert!(doc.get("userNames").is_none());

        let mut r = row();
        r.external_source = Some("ldap".into());
        let doc = group_document(&r, Some(&["bob".to_string()]));
        assert_eq!(doc["userNames"], json!(["bob"]));
        assert_eq!(doc["realm"], "ldap");
    }

    #[test]
    fn input_parsing() {
        let body =
            parse_object(br#"{"description":"d","autoJoin":true,"userNames":["a"]}"#).unwrap();
        assert_eq!(
            GroupInput::parse(&body).unwrap(),
            GroupInput {
                description: Some("d".into()),
                auto_join: Some(true),
                admin_privileges: None,
                user_names: Some(vec!["a".into()]),
            }
        );
        let bad = parse_object(br#"{"autoJoin":"true"}"#).unwrap();
        assert_eq!(
            GroupInput::parse(&bad).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn list_entries_have_name_and_uri() {
        let v = list_body("http://h/artifactory", &["g1".to_string()]);
        assert_eq!(
            v,
            json!([{"name": "g1", "uri": "http://h/artifactory/api/security/groups/g1"}])
        );
    }
}
