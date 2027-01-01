//! Plan 6.3 (REQ-ACCESS-049): SCIM 2.0 groups under
//! `/access/api/v1/scim/v2/Groups`, on the native groups and memberships.
//!
//! As for users, the SCIM `id` is the group name (`displayName`), so a
//! group provisioned here is the same group `/access/api/v2/groups` and
//! `/artifactory/api/security/groups` show; lookups are case-insensitive.
//!
//! - `POST` creates the group through the Access v2 create path with its
//!   `members` (`[{value: <user name>}]`); `201`, `409` when taken, an
//!   unknown member is refused before anything is written.
//! - `GET /Groups` lists, `?filter=` takes one `eq` on `displayName` or
//!   `id`; `startIndex`/`count` page.
//! - `PATCH` applies a `PatchOp` on `members`: `add`, `remove` (a value
//!   list, or the RFC 7644 path `members[value eq "x"]`, or no value for
//!   all) and `replace`. Writes go through the Access v2 member change.
//! - `PUT` replaces the member list.
//! - A different `displayName` is a rename and is refused `400` (the
//!   native group name is immutable here, as the user name is).
//! - `DELETE` removes the group through the native delete (`204`; the
//!   member users stay).
//!
//! Every error is a SCIM error document.

use std::collections::BTreeSet;

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};

use super::groups as access_groups;
use super::scim::{require_scim_admin, scim_error, BASE, GROUP_SCHEMA};
use super::scim_users::{from_access, paged_list, parse_filter, ListQuery};

const PATCH_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";

type ScimResult<T> = Result<T, Response>;

/// The routes of task 6.3.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{BASE}/Groups"), get(list).post(create))
        .route(
            &format!("{BASE}/Groups/{{id}}"),
            get(get_one).put(replace).patch(patch).delete(delete),
        )
}

// ---------------------------------------------------------------- documents

/// A native group as SCIM sees it.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct ScimGroupRow {
    pub id: Uuid,
    pub name: String,
    pub members: Vec<String>,
}

/// The SCIM group resource.
pub fn group_resource(row: &ScimGroupRow) -> Value {
    let members: Vec<Value> = row
        .members
        .iter()
        .map(|m| {
            json!({
                "value": m,
                "display": m,
                "$ref": format!("{BASE}/Users/{}", urlencoding::encode(m)),
            })
        })
        .collect();
    json!({
        "schemas": [GROUP_SCHEMA],
        "id": row.name,
        "displayName": row.name,
        "members": members,
        "meta": {
            "resourceType": "Group",
            "location": format!("{BASE}/Groups/{}", urlencoding::encode(&row.name)),
        },
    })
}

/// The user names of a SCIM `members` value (`[{value}]`; a bare string
/// is taken as the name).
pub fn member_values(v: &Value) -> Result<Vec<String>, String> {
    let items = match v {
        Value::Array(a) => a.as_slice(),
        Value::Null => return Ok(Vec::new()),
        other => std::slice::from_ref(other),
    };
    items
        .iter()
        .map(|m| {
            let name = match m {
                Value::String(s) => Some(s.as_str()),
                Value::Object(o) => o.get("value").and_then(Value::as_str),
                _ => None,
            };
            match name.map(str::trim) {
                Some(n) if !n.is_empty() => Ok(n.to_string()),
                _ => Err("every member needs a 'value' (the user name)".to_string()),
            }
        })
        .collect()
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// What a PUT or PATCH does to the member list.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MemberChange {
    /// `Some` replaces the whole list (applied before `add`/`remove`).
    pub replace: Option<Vec<String>>,
    pub add: Vec<String>,
    pub remove: Vec<String>,
    /// Remove every member (a `remove` of `members` without a value).
    pub clear: bool,
}

impl MemberChange {
    /// The `{add, remove}` that turns `current` into the requested list.
    pub fn resolve(&self, current: &[String]) -> (Vec<String>, Vec<String>) {
        let key = |s: &String| s.to_lowercase();
        let mut target: Vec<String> = if self.clear {
            Vec::new()
        } else if let Some(r) = &self.replace {
            r.clone()
        } else {
            current.to_vec()
        };
        for a in &self.add {
            if !target.iter().any(|t| same_name(t, a)) {
                target.push(a.clone());
            }
        }
        target.retain(|t| !self.remove.iter().any(|r| same_name(t, r)));
        let cur: BTreeSet<String> = current.iter().map(key).collect();
        let tgt: BTreeSet<String> = target.iter().map(key).collect();
        let add = target
            .iter()
            .filter(|t| !cur.contains(&key(t)))
            .cloned()
            .collect();
        let remove = current
            .iter()
            .filter(|c| !tgt.contains(&key(c)))
            .cloned()
            .collect();
        (add, remove)
    }
}

/// The member named by a path filter `members[value eq "x"]`.
fn path_member(path: &str) -> Result<Option<String>, String> {
    let lower = path.to_ascii_lowercase();
    if lower == "members" {
        return Ok(None);
    }
    let inner = lower
        .strip_prefix("members[")
        .and_then(|_| path.get("members[".len()..))
        .and_then(|p| p.strip_suffix(']'))
        .ok_or_else(|| format!("unsupported path '{path}'"))?;
    let f = parse_filter(inner)?;
    if !f.attr.eq_ignore_ascii_case("value") {
        return Err(format!("unsupported member filter '{inner}'"));
    }
    Ok(Some(f.value))
}

fn check_name(current: &str, value: &Value) -> Result<(), String> {
    let name = value.as_str().ok_or("'displayName' must be a string")?;
    if same_name(name, current) {
        Ok(())
    } else {
        Err(format!(
            "displayName is immutable: cannot rename '{current}' to '{name}'"
        ))
    }
}

/// Apply one `add`/`replace` attribute write.
fn apply_attr(
    current: &str,
    kind: &str,
    attr: &str,
    value: &Value,
    change: &mut MemberChange,
) -> Result<(), String> {
    let lower = attr.to_ascii_lowercase();
    if lower == "members" {
        let names = member_values(value)?;
        if kind == "replace" {
            change.replace = Some(names);
            change.clear = false;
            change.add.clear();
            change.remove.clear();
        } else {
            change.add.extend(names);
        }
    } else if lower == "displayname" {
        check_name(current, value)?;
    } else if lower != "externalid" && lower != "schemas" && lower != "id" && lower != "meta" {
        return Err(format!("unsupported attribute '{attr}'"));
    }
    Ok(())
}

/// The change of a `PatchOp` body (RFC 7644 §3.5.2).
pub fn patch_change(current: &str, body: &Map<String, Value>) -> Result<MemberChange, String> {
    if let Some(schemas) = body.get("schemas") {
        let ok = schemas
            .as_array()
            .is_some_and(|a| a.iter().any(|s| s.as_str() == Some(PATCH_SCHEMA)));
        if !ok {
            return Err(format!("'schemas' must contain {PATCH_SCHEMA}"));
        }
    }
    let ops = body
        .get("Operations")
        .and_then(Value::as_array)
        .filter(|ops| !ops.is_empty())
        .ok_or("'Operations' must be a non-empty array")?;
    let mut change = MemberChange::default();
    for op in ops {
        let kind = op
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let path = op.get("path").and_then(Value::as_str);
        match kind.as_str() {
            "remove" => {
                let path = path.ok_or("a remove operation needs a path")?;
                match path_member(path)? {
                    Some(name) => change.remove.push(name),
                    None => match op.get("value") {
                        None | Some(Value::Null) => {
                            change.clear = true;
                            change.replace = None;
                            change.add.clear();
                        }
                        Some(v) => change.remove.extend(member_values(v)?),
                    },
                }
            }
            "add" | "replace" => {
                let value = op.get("value").ok_or("patch operation without a value")?;
                match path {
                    Some(p) => apply_attr(current, &kind, p, value, &mut change)?,
                    None => {
                        let obj = value
                            .as_object()
                            .ok_or("a patch operation without a path needs an object value")?;
                        for (k, v) in obj {
                            apply_attr(current, &kind, k, v, &mut change)?;
                        }
                    }
                }
            }
            other => return Err(format!("unsupported patch operation '{other}'")),
        }
    }
    Ok(change)
}

/// The change of a PUT body: `displayName` must name the same group and
/// `members` (absent = none) becomes the member list.
pub fn put_change(current: &str, body: &Map<String, Value>) -> Result<MemberChange, String> {
    match body.get("displayName") {
        Some(v) => check_name(current, v)?,
        None => return Err("'displayName' is required".into()),
    }
    let members = body
        .get("members")
        .map(member_values)
        .transpose()?
        .unwrap_or_default();
    Ok(MemberChange {
        replace: Some(members),
        ..Default::default()
    })
}

/// The group name of a create body: `displayName`, else `id`.
pub fn create_name(body: &Map<String, Value>) -> Result<String, String> {
    let pick = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let name = pick("displayName")
        .or_else(|| pick("id"))
        .ok_or("'displayName' is required")?;
    if let Some(id) = pick("id") {
        if !same_name(id, name) {
            return Err(format!("'id' ({id}) must equal 'displayName' ({name})"));
        }
    }
    Ok(name.to_string())
}

// ---------------------------------------------------------------- data

const GROUP_QUERY: &str = "SELECT g.id, g.name, \
       COALESCE(array_agg(u.username ORDER BY u.username) FILTER (WHERE u.username IS NOT NULL), \
                '{}'::text[]) AS members \
     FROM groups g \
     LEFT JOIN user_group_members m ON m.group_id = g.id \
     LEFT JOIN users u ON u.id = m.user_id \
     WHERE ($1::text IS NULL OR lower(g.name) = lower($1)) \
     GROUP BY g.id ORDER BY g.name";

fn db_err(e: arsenal_store::Error) -> Response {
    tracing::error!(error = %e, "SCIM group query failed");
    scim_error(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

fn bad_request(detail: impl Into<String>) -> Response {
    scim_error(StatusCode::BAD_REQUEST, detail)
}

async fn query_groups(state: &SharedState, name: Option<&str>) -> ScimResult<Vec<ScimGroupRow>> {
    arsenal_store::query_as::<_, ScimGroupRow>(GROUP_QUERY)
        .bind(name)
        .fetch_all(&state.db)
        .await
        .map_err(db_err)
}

async fn find(state: &SharedState, id: &str) -> ScimResult<ScimGroupRow> {
    let rows = query_groups(state, Some(id)).await?;
    // Prefer an exact match when names differ only in case.
    let exact = rows.iter().position(|r| r.name == id);
    let mut rows = rows;
    match exact {
        Some(i) => Ok(rows.swap_remove(i)),
        None => rows
            .into_iter()
            .next()
            .ok_or_else(|| scim_error(StatusCode::NOT_FOUND, format!("Group '{id}' not found"))),
    }
}

fn parse_body(body: &[u8]) -> ScimResult<Map<String, Value>> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(bad_request("the request body must be a JSON object")),
    }
}

/// Write `change` through the Access v2 member change (which resolves every
/// name before it writes, so an unknown user changes nothing).
async fn apply_change(
    state: &SharedState,
    user: &CompatUser,
    row: &ScimGroupRow,
    change: &MemberChange,
) -> ScimResult<()> {
    let (add, remove) = change.resolve(&row.members);
    if add.is_empty() && remove.is_empty() {
        return Ok(());
    }
    let body = json!({ "add": add, "remove": remove });
    let _doc = access_groups::change_members(
        State(state.clone()),
        CompatAdmin(user.0.clone()),
        Path(row.name.clone()),
        Bytes::from(body.to_string()),
    )
    .await
    .map_err(from_access)?;
    Ok(())
}

fn resource_response(status: StatusCode, row: &ScimGroupRow) -> Response {
    let mut resp = (status, Json(group_resource(row))).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/scim+json"),
    );
    resp
}

// ---------------------------------------------------------------- handlers

async fn list(
    State(state): State<SharedState>,
    user: CompatUser,
    Query(q): Query<ListQuery>,
) -> ScimResult<Json<Value>> {
    require_scim_admin(&user)?;
    let name = match q.filter.as_deref().filter(|f| !f.trim().is_empty()) {
        None => None,
        Some(f) => {
            let f = parse_filter(f).map_err(bad_request)?;
            match f.attr.to_ascii_lowercase().as_str() {
                "displayname" | "id" => Some(f.value),
                other => {
                    return Err(bad_request(format!(
                        "filtering on '{other}' is not supported"
                    )))
                }
            }
        }
    };
    let rows = query_groups(&state, name.as_deref()).await?;
    let resources = rows.iter().map(group_resource).collect();
    Ok(Json(paged_list(resources, q.start_index, q.count)))
}

async fn create(
    State(state): State<SharedState>,
    user: CompatUser,
    body: Bytes,
) -> ScimResult<Response> {
    require_scim_admin(&user)?;
    let body = parse_body(&body)?;
    let name = create_name(&body).map_err(bad_request)?;
    let members = body
        .get("members")
        .map(member_values)
        .transpose()
        .map_err(bad_request)?
        .unwrap_or_default();
    if !query_groups(&state, Some(&name)).await?.is_empty() {
        return Err(scim_error(
            StatusCode::CONFLICT,
            format!("Group '{name}' already exists"),
        ));
    }
    let v2 = json!({ "name": name, "members": members });
    access_groups::create(
        State(state.clone()),
        CompatAdmin(user.0.clone()),
        Bytes::from(v2.to_string()),
    )
    .await
    .map_err(from_access)?;
    let row = find(&state, &name).await?;
    Ok(resource_response(StatusCode::CREATED, &row))
}

async fn get_one(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(id): Path<String>,
) -> ScimResult<Response> {
    require_scim_admin(&user)?;
    let row = find(&state, &id).await?;
    Ok(resource_response(StatusCode::OK, &row))
}

async fn replace(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(id): Path<String>,
    body: Bytes,
) -> ScimResult<Response> {
    require_scim_admin(&user)?;
    let body = parse_body(&body)?;
    let row = find(&state, &id).await?;
    let change = put_change(&row.name, &body).map_err(bad_request)?;
    apply_change(&state, &user, &row, &change).await?;
    let row = find(&state, &row.name).await?;
    Ok(resource_response(StatusCode::OK, &row))
}

async fn patch(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(id): Path<String>,
    body: Bytes,
) -> ScimResult<Response> {
    require_scim_admin(&user)?;
    let body = parse_body(&body)?;
    let row = find(&state, &id).await?;
    let change = patch_change(&row.name, &body).map_err(bad_request)?;
    apply_change(&state, &user, &row, &change).await?;
    let row = find(&state, &row.name).await?;
    Ok(resource_response(StatusCode::OK, &row))
}

async fn delete(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(id): Path<String>,
) -> ScimResult<StatusCode> {
    require_scim_admin(&user)?;
    let row = find(&state, &id).await?;
    access_groups::delete(
        State(state.clone()),
        CompatAdmin(user.0.clone()),
        Path(row.name),
    )
    .await
    .map_err(from_access)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn resource_carries_name_as_id_and_members() {
        let row = ScimGroupRow {
            id: Uuid::nil(),
            name: "dev ops".into(),
            members: names(&["a"]),
        };
        let d = group_resource(&row);
        assert_eq!(d["id"], "dev ops");
        assert_eq!(d["displayName"], "dev ops");
        assert_eq!(d["members"][0]["value"], "a");
        assert_eq!(d["members"][0]["$ref"], format!("{BASE}/Users/a"));
        assert_eq!(d["meta"]["location"], format!("{BASE}/Groups/dev%20ops"));
    }

    #[test]
    fn member_values_reads_objects_and_strings() {
        assert_eq!(
            member_values(&json!([{"value":"a"},"b"])).unwrap(),
            names(&["a", "b"])
        );
        assert_eq!(member_values(&json!({"value":"c"})).unwrap(), names(&["c"]));
        assert!(member_values(&Value::Null).unwrap().is_empty());
        assert!(member_values(&json!([{"display":"x"}])).is_err());
        assert!(member_values(&json!([1])).is_err());
    }

    #[test]
    fn create_name_takes_display_name_or_id() {
        assert_eq!(
            create_name(&obj(json!({"id":"g","displayName":"g"}))).unwrap(),
            "g"
        );
        assert_eq!(create_name(&obj(json!({"id":"g"}))).unwrap(), "g");
        assert!(create_name(&obj(json!({"id":"g","displayName":"h"}))).is_err());
        assert!(create_name(&obj(json!({"members":[]}))).is_err());
    }

    #[test]
    fn patch_add_and_remove_members() {
        let b = obj(json!({"schemas":[PATCH_SCHEMA],"Operations":[
            {"op":"add","path":"members","value":[{"value":"u"}]},
            {"op":"remove","path":"members[value eq \"old\"]"}]}));
        let c = patch_change("g", &b).unwrap();
        assert_eq!(c.add, names(&["u"]));
        assert_eq!(c.remove, names(&["old"]));
        assert_eq!(
            c.resolve(&names(&["old", "keep"])),
            (names(&["u"]), names(&["old"]))
        );
    }

    #[test]
    fn patch_replace_remove_all_and_pathless_add() {
        let b = obj(json!({"Operations":[
            {"op":"Replace","path":"members","value":[{"value":"x"}]}]}));
        let c = patch_change("g", &b).unwrap();
        assert_eq!(
            c.resolve(&names(&["a", "X"])),
            (Vec::new(), names(&["a"])),
            "case-insensitive: X stays"
        );
        let b = obj(json!({"Operations":[{"op":"remove","path":"members"}]}));
        let c = patch_change("g", &b).unwrap();
        assert_eq!(c.resolve(&names(&["a", "b"])), (vec![], names(&["a", "b"])));
        let b = obj(json!({"Operations":[{"op":"add","value":
            {"members":[{"value":"n"}],"displayName":"G","externalId":"e"}}]}));
        let c = patch_change("g", &b).unwrap();
        assert_eq!(c.resolve(&[]), (names(&["n"]), vec![]));
        let b = obj(json!({"Operations":[{"op":"remove","path":"members",
            "value":[{"value":"a"}]}]}));
        assert_eq!(
            patch_change("g", &b).unwrap().resolve(&names(&["a", "b"])),
            (vec![], names(&["a"]))
        );
    }

    #[test]
    fn patch_refuses_rename_and_unknown_input() {
        let op = |o: Value| obj(json!({ "Operations": [o] }));
        assert!(patch_change(
            "g",
            &op(json!({"op":"replace","path":"displayName","value":"h"}))
        )
        .unwrap_err()
        .contains("immutable"));
        assert!(patch_change("g", &op(json!({"op":"remove"}))).is_err());
        assert!(patch_change("g", &op(json!({"op":"move","path":"members"}))).is_err());
        assert!(patch_change(
            "g",
            &op(json!({"op":"remove","path":"members[display eq \"a\"]"}))
        )
        .is_err());
        assert!(patch_change("g", &op(json!({"op":"add","path":"title","value":1}))).is_err());
        assert!(patch_change("g", &obj(json!({"Operations":[]}))).is_err());
        assert!(patch_change(
            "g",
            &obj(json!({"schemas":["x"],"Operations":[{"op":"remove","path":"members"}]}))
        )
        .is_err());
    }

    #[test]
    fn put_replaces_members_and_refuses_rename() {
        let c = put_change(
            "g",
            &obj(json!({"displayName":"G","members":[{"value":"b"}]})),
        )
        .unwrap();
        assert_eq!(c.resolve(&names(&["a"])), (names(&["b"]), names(&["a"])));
        let c = put_change("g", &obj(json!({"displayName":"g"}))).unwrap();
        assert_eq!(c.resolve(&names(&["a"])), (vec![], names(&["a"])));
        assert!(put_change("g", &obj(json!({"displayName":"h"}))).is_err());
        assert!(put_change("g", &obj(json!({"members":[]}))).is_err());
    }

    #[test]
    fn routes_build_without_conflicts() {
        let _ = routes();
    }
}
