//! Plan 6.2 (REQ-ACCESS-048): SCIM 2.0 users under
//! `/access/api/v1/scim/v2/Users`, on the native users.
//!
//! The SCIM `id` is the user name, as on the original (`.../Users/<name>`),
//! so no id table is needed; lookups by name are case-insensitive (SCIM
//! `userName` is `caseExact: false`).
//!
//! - `POST` creates the user through the Access v2 create path (native
//!   `create_user`, autoJoin groups) with `internal_password_disabled`: the
//!   identity provider owns the credentials. `201`, `409` when taken.
//! - `GET /Users` lists, `?filter=` takes one `eq` comparison on `userName`,
//!   `id` or `emails[.value]` ([`parse_filter`]); `startIndex`/`count` page.
//! - `PUT` replaces `active` and the e-mail; a different `userName` is a
//!   rename and is refused `400` (the native user name is immutable).
//! - `PATCH` applies a `PatchOp` (`add`/`replace` of `active`, `emails`;
//!   `displayName`, `externalId` and `name.*` are not modelled and ignored).
//! - `active:false` deactivates the native user (`is_active`), which also
//!   evicts its cached credentials and refresh tokens.
//! - `DELETE` removes the user through the native delete (`204`).
//!
//! Every error is a SCIM error document.

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::handlers::users as native;
use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::{AccessError, ArtifactoryError};
use crate::compat::security::access_users;
use crate::compat::security::users::is_valid_email;

use super::scim::{list_response, require_scim_admin, scim_error, BASE, USER_SCHEMA};

const PATCH_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";

type ScimResult<T> = Result<T, Response>;

/// The routes of task 6.2.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{BASE}/Users"), get(list).post(create))
        .route(
            &format!("{BASE}/Users/{{id}}"),
            get(get_one).put(replace).patch(patch).delete(delete),
        )
}

// ---------------------------------------------------------------- filter

/// One SCIM filter comparison `<attr> eq <value>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub attr: String,
    pub value: String,
}

/// Parse a SCIM filter. Only a single `eq` comparison is supported (what
/// provisioners send to look a user or group up); anything else is an
/// `Err` with the reason.
pub fn parse_filter(input: &str) -> Result<Filter, String> {
    let s = input.trim();
    let (attr, rest) = s
        .split_once(char::is_whitespace)
        .ok_or_else(|| format!("invalid filter '{input}'"))?;
    let rest = rest.trim_start();
    let (op, value) = rest
        .split_once(char::is_whitespace)
        .ok_or_else(|| format!("invalid filter '{input}'"))?;
    if !op.eq_ignore_ascii_case("eq") {
        return Err(format!("unsupported filter operator '{op}'"));
    }
    let value = value.trim();
    let value = if let Some(inner) = value.strip_prefix('"') {
        let inner = inner
            .strip_suffix('"')
            .ok_or_else(|| format!("unterminated string in filter '{input}'"))?;
        unescape(inner)?
    } else if value.contains(char::is_whitespace) || value.is_empty() {
        return Err(format!("unsupported filter '{input}'"));
    } else {
        value.to_string()
    };
    if attr.is_empty() || !attr.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') {
        return Err(format!("invalid filter attribute '{attr}'"));
    }
    Ok(Filter {
        attr: attr.to_string(),
        value,
    })
}

fn unescape(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(n) => out.push(n),
                None => return Err("dangling escape in filter".into()),
            },
            '"' => return Err("unescaped quote in filter".into()),
            c => out.push(c),
        }
    }
    Ok(out)
}

/// What a user filter selects on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserKey {
    Name(String),
    Email(String),
}

/// The user lookup of a filter; unsupported attributes are an `Err`.
pub fn user_key(f: &Filter) -> Result<UserKey, String> {
    match f.attr.to_ascii_lowercase().as_str() {
        "username" | "id" => Ok(UserKey::Name(f.value.clone())),
        "emails" | "emails.value" => Ok(UserKey::Email(f.value.clone())),
        other => Err(format!("filtering on '{other}' is not supported")),
    }
}

// ---------------------------------------------------------------- documents

/// A native user as SCIM sees it.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct ScimUserRow {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub is_active: bool,
    pub groups: Vec<String>,
}

/// The SCIM user resource.
pub fn user_resource(row: &ScimUserRow) -> Value {
    let groups: Vec<Value> = row
        .groups
        .iter()
        .map(|g| json!({"value": g, "display": g}))
        .collect();
    json!({
        "schemas": [USER_SCHEMA],
        "id": row.username,
        "userName": row.username,
        "active": row.is_active,
        "emails": [{"value": row.email, "primary": true, "type": "work"}],
        "groups": groups,
        "meta": {
            "resourceType": "User",
            "location": format!("{BASE}/Users/{}", urlencoding::encode(&row.username)),
        },
    })
}

/// The primary (else the first) address of a SCIM `emails` value; a bare
/// string is taken as the address.
pub fn primary_email(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Array(items) => items
            .iter()
            .find(|e| e.get("primary").and_then(Value::as_bool) == Some(true))
            .or_else(|| items.first())
            .and_then(|e| e.get("value").and_then(Value::as_str))
            .map(|s| s.trim().to_string()),
        Value::Object(_) => v
            .get("value")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string()),
        _ => None,
    }
}

/// A SCIM boolean; provisioners also send `"True"`/`"False"`.
pub fn scim_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) if s.eq_ignore_ascii_case("true") => Some(true),
        Value::String(s) if s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

/// The changes a PUT or PATCH asks for.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UserChange {
    pub active: Option<bool>,
    pub email: Option<String>,
}

/// Attributes the native user has no place for; writes to them are
/// accepted and ignored so a provisioner's full sync does not fail.
fn ignored_attr(attr: &str) -> bool {
    let a = attr.to_ascii_lowercase();
    a == "displayname" || a == "externalid" || a == "name" || a.starts_with("name.")
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Apply one attribute write (`attr` = value) to `change`.
fn apply_attr(
    current: &str,
    attr: &str,
    value: &Value,
    change: &mut UserChange,
) -> Result<(), String> {
    let lower = attr.to_ascii_lowercase();
    if lower == "active" {
        change.active = Some(scim_bool(value).ok_or("'active' must be a boolean")?);
    } else if lower == "emails" || lower.starts_with("emails[") || lower == "emails.value" {
        change.email = Some(primary_email(value).ok_or("'emails' carries no address")?);
    } else if lower == "username" {
        let name = value.as_str().ok_or("'userName' must be a string")?;
        if !same_name(name, current) {
            return Err(format!(
                "userName is immutable: cannot rename '{current}' to '{name}'"
            ));
        }
    } else if !ignored_attr(attr) && lower != "schemas" && lower != "id" && lower != "meta" {
        return Err(format!("unsupported attribute '{attr}'"));
    }
    Ok(())
}

/// The change of a PUT body: `userName` must name the same user.
pub fn put_change(current: &str, body: &Map<String, Value>) -> Result<UserChange, String> {
    match body.get("userName").and_then(Value::as_str) {
        Some(n) if same_name(n, current) => {}
        Some(n) => {
            return Err(format!(
                "userName is immutable: cannot rename '{current}' to '{n}'"
            ))
        }
        None => return Err("'userName' is required".into()),
    }
    let mut change = UserChange::default();
    for key in ["active", "emails"] {
        if let Some(v) = body.get(key) {
            apply_attr(current, key, v, &mut change)?;
        }
    }
    Ok(change)
}

/// The change of a `PatchOp` body (RFC 7644 §3.5.2): `add`/`replace` with
/// a path, or with an object value and no path. `remove` is refused.
pub fn patch_change(current: &str, body: &Map<String, Value>) -> Result<UserChange, String> {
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
    let mut change = UserChange::default();
    for op in ops {
        let kind = op.get("op").and_then(Value::as_str).unwrap_or_default();
        if !kind.eq_ignore_ascii_case("add") && !kind.eq_ignore_ascii_case("replace") {
            return Err(format!("unsupported patch operation '{kind}'"));
        }
        let value = op.get("value").ok_or("patch operation without a value")?;
        match op.get("path").and_then(Value::as_str) {
            Some(path) => apply_attr(current, path, value, &mut change)?,
            None => {
                let obj = value
                    .as_object()
                    .ok_or("a patch operation without a path needs an object value")?;
                for (k, v) in obj {
                    apply_attr(current, k, v, &mut change)?;
                }
            }
        }
    }
    Ok(change)
}

// ---------------------------------------------------------------- data

const USER_QUERY: &str = "SELECT u.id, u.username, u.email, u.is_active, \
       COALESCE(array_agg(g.name ORDER BY g.name) FILTER (WHERE g.name IS NOT NULL), \
                '{}'::text[]) AS groups \
     FROM users u \
     LEFT JOIN user_group_members m ON m.user_id = u.id \
     LEFT JOIN groups g ON g.id = m.group_id \
     WHERE NOT u.is_service_account \
       AND ($1::text IS NULL OR lower(u.username) = lower($1)) \
       AND ($2::text IS NULL OR lower(u.email) = lower($2)) \
     GROUP BY u.id ORDER BY u.username";

fn db_err(e: arsenal_store::Error) -> Response {
    tracing::error!(error = %e, "SCIM user query failed");
    scim_error(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

/// An Access/Artifactory error as a SCIM error.
pub fn from_access(e: AccessError) -> Response {
    let detail = e
        .entries
        .first()
        .map(|x| x.message.clone())
        .unwrap_or_default();
    scim_error(e.status, detail)
}

fn bad_request(detail: impl Into<String>) -> Response {
    scim_error(StatusCode::BAD_REQUEST, detail)
}

async fn query_users(
    state: &SharedState,
    name: Option<&str>,
    email: Option<&str>,
) -> ScimResult<Vec<ScimUserRow>> {
    arsenal_store::query_as::<_, ScimUserRow>(USER_QUERY)
        .bind(name)
        .bind(email)
        .fetch_all(&state.db)
        .await
        .map_err(db_err)
}

async fn find(state: &SharedState, id: &str) -> ScimResult<ScimUserRow> {
    let rows = query_users(state, Some(id), None).await?;
    pick_user(rows, id)
}

/// The user a SCIM id names among its case-insensitive matches (review m7):
/// the exact match, else the only match; several matches none of which is
/// exact are ambiguous (`409`), so `DELETE /Users/alice` never hits `Alice`
/// next to `ALICE`.
pub fn pick_user(rows: Vec<ScimUserRow>, id: &str) -> ScimResult<ScimUserRow> {
    let n = rows.len();
    let mut rows = rows.into_iter();
    match n {
        0 => Err(scim_error(
            StatusCode::NOT_FOUND,
            format!("User '{id}' not found"),
        )),
        1 => Ok(rows.next().expect("one row")),
        _ => rows.find(|r| r.username == id).ok_or_else(|| {
            scim_error(
                StatusCode::CONFLICT,
                format!("User '{id}' is ambiguous: several users differ only in case"),
            )
        }),
    }
}

fn parse_body(body: &[u8]) -> ScimResult<Map<String, Value>> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(bad_request("the request body must be a JSON object")),
    }
}

async fn apply_change(
    state: &SharedState,
    user: &CompatUser,
    row: &ScimUserRow,
    change: UserChange,
) -> ScimResult<()> {
    if let Some(e) = &change.email {
        if !is_valid_email(e) {
            return Err(bad_request(format!("invalid email '{e}'")));
        }
    }
    let email = change.email.filter(|e| *e != row.email);
    let is_active = change.active.filter(|a| *a != row.is_active);
    if email.is_none() && is_active.is_none() {
        return Ok(());
    }
    let _updated = native::update_user(
        State(state.clone()),
        Extension(user.0.clone()),
        Path(row.id),
        Json(native::UpdateUserRequest {
            email,
            display_name: None,
            is_active,
            is_admin: None,
        }),
    )
    .await
    .map_err(|e| from_access(ArtifactoryError::from(e).into()))?;
    Ok(())
}

fn resource_response(status: StatusCode, row: &ScimUserRow) -> Response {
    let doc = user_resource(row);
    let mut resp = (status, Json(doc)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/scim+json"),
    );
    resp
}

// ---------------------------------------------------------------- handlers

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub(crate) filter: Option<String>,
    #[serde(rename = "startIndex")]
    pub(crate) start_index: Option<usize>,
    pub(crate) count: Option<usize>,
}

/// The `startIndex`/`count` window (1-based, RFC 7644 §3.4.2.4) of `n` items.
pub fn window(n: usize, start_index: Option<usize>, count: Option<usize>) -> (usize, usize) {
    let start = start_index.unwrap_or(1).max(1) - 1;
    let start = start.min(n);
    let len = count.unwrap_or(n).min(n - start);
    (start, len)
}

/// Page `resources` per the query; `totalResults` stays the full count.
pub fn paged_list(
    resources: Vec<Value>,
    start_index: Option<usize>,
    count: Option<usize>,
) -> Value {
    let total = resources.len();
    let (start, len) = window(total, start_index, count);
    let page: Vec<Value> = resources.into_iter().skip(start).take(len).collect();
    let mut doc = list_response(page);
    doc["totalResults"] = json!(total);
    doc["startIndex"] = json!(start + 1);
    doc
}

async fn list(
    State(state): State<SharedState>,
    user: CompatUser,
    Query(q): Query<ListQuery>,
) -> ScimResult<Json<Value>> {
    require_scim_admin(&user)?;
    let key = match q.filter.as_deref().filter(|f| !f.trim().is_empty()) {
        None => None,
        Some(f) => Some(
            parse_filter(f)
                .and_then(|f| user_key(&f))
                .map_err(bad_request)?,
        ),
    };
    let rows = match &key {
        None => query_users(&state, None, None).await?,
        Some(UserKey::Name(n)) => query_users(&state, Some(n), None).await?,
        Some(UserKey::Email(e)) => query_users(&state, None, Some(e)).await?,
    };
    let resources = rows.iter().map(user_resource).collect();
    Ok(Json(paged_list(resources, q.start_index, q.count)))
}

async fn create(
    State(state): State<SharedState>,
    user: CompatUser,
    body: Bytes,
) -> ScimResult<Response> {
    require_scim_admin(&user)?;
    let body = parse_body(&body)?;
    let name = match body.get("userName").and_then(Value::as_str).map(str::trim) {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => return Err(bad_request("'userName' is required")),
    };
    let email = body
        .get("emails")
        .and_then(primary_email)
        .filter(|e| !e.is_empty())
        .ok_or_else(|| bad_request("'emails' with an address is required"))?;
    let active = match body.get("active") {
        None => true,
        Some(v) => scim_bool(v).ok_or_else(|| bad_request("'active' must be a boolean"))?,
    };
    if !query_users(&state, Some(&name), None).await?.is_empty() {
        return Err(scim_error(
            StatusCode::CONFLICT,
            format!("User '{name}' already exists"),
        ));
    }
    let v2 = json!({
        "username": name,
        "email": email,
        "internal_password_disabled": true,
    });
    access_users::create(
        State(state.clone()),
        CompatAdmin(user.0.clone()),
        Bytes::from(v2.to_string()),
    )
    .await
    .map_err(from_access)?;
    let row = find(&state, &name).await?;
    if !active {
        let change = UserChange {
            active: Some(false),
            email: None,
        };
        apply_change(&state, &user, &row, change).await?;
    }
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
    let change = put_change(&row.username, &body).map_err(bad_request)?;
    apply_change(&state, &user, &row, change).await?;
    let row = find(&state, &row.username).await?;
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
    let change = patch_change(&row.username, &body).map_err(bad_request)?;
    apply_change(&state, &user, &row, change).await?;
    let row = find(&state, &row.username).await?;
    Ok(resource_response(StatusCode::OK, &row))
}

async fn delete(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(id): Path<String>,
) -> ScimResult<StatusCode> {
    require_scim_admin(&user)?;
    let row = find(&state, &id).await?;
    access_users::delete(
        State(state.clone()),
        CompatAdmin(user.0.clone()),
        Path(row.username),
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

    fn row(name: &str) -> ScimUserRow {
        ScimUserRow {
            id: Uuid::new_v4(),
            username: name.into(),
            email: format!("{name}@x.test"),
            is_active: true,
            groups: vec![],
        }
    }

    #[test]
    fn a_scim_id_picks_the_exact_user_or_refuses_ambiguity() {
        assert_eq!(
            pick_user(vec![row("Alice")], "alice").unwrap().username,
            "Alice"
        );
        let both = vec![row("ALICE"), row("alice")];
        assert_eq!(pick_user(both, "alice").unwrap().username, "alice");
        let err = pick_user(vec![row("ALICE"), row("Alice")], "alice").unwrap_err();
        assert_eq!(err.status(), StatusCode::CONFLICT);
        let err = pick_user(vec![], "x").unwrap_err();
        assert_eq!(err.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn filter_parses_a_quoted_eq() {
        let f = parse_filter(r#"userName eq "alice""#).unwrap();
        assert_eq!(
            f,
            Filter {
                attr: "userName".into(),
                value: "alice".into()
            }
        );
        let f = parse_filter(r#"  displayName  EQ  "a \"b\" c"  "#).unwrap();
        assert_eq!(f.value, r#"a "b" c"#);
        assert_eq!(parse_filter("active eq true").unwrap().value, "true");
    }

    #[test]
    fn filter_refuses_other_operators_and_malformed_input() {
        assert!(parse_filter(r#"userName co "a""#).is_err());
        assert!(parse_filter("userName").is_err());
        assert!(parse_filter(r#"userName eq "a"#).is_err());
        assert!(parse_filter(r#"userName eq "a" and active eq true"#).is_err());
        assert!(parse_filter(r#"user(Name) eq "a""#).is_err());
    }

    #[test]
    fn user_key_maps_supported_attributes() {
        let f = |a: &str| Filter {
            attr: a.into(),
            value: "v".into(),
        };
        assert_eq!(user_key(&f("USERNAME")).unwrap(), UserKey::Name("v".into()));
        assert_eq!(user_key(&f("id")).unwrap(), UserKey::Name("v".into()));
        assert_eq!(
            user_key(&f("emails.value")).unwrap(),
            UserKey::Email("v".into())
        );
        assert!(user_key(&f("title")).is_err());
    }

    #[test]
    fn resource_carries_name_as_id_and_state() {
        let row = ScimUserRow {
            id: Uuid::nil(),
            username: "a b".into(),
            email: "a@x.io".into(),
            is_active: false,
            groups: vec!["g".into()],
        };
        let d = user_resource(&row);
        assert_eq!(d["id"], "a b");
        assert_eq!(d["active"], false);
        assert_eq!(d["emails"][0]["value"], "a@x.io");
        assert_eq!(d["groups"][0]["value"], "g");
        assert_eq!(d["meta"]["location"], format!("{BASE}/Users/a%20b"));
    }

    #[test]
    fn primary_email_prefers_primary() {
        let v = json!([{"value":"a@x.io"},{"value":"b@x.io","primary":true}]);
        assert_eq!(primary_email(&v).unwrap(), "b@x.io");
        assert_eq!(
            primary_email(&json!([{"value":"a@x.io"}])).unwrap(),
            "a@x.io"
        );
        assert_eq!(primary_email(&json!("c@x.io")).unwrap(), "c@x.io");
        assert!(primary_email(&json!([])).is_none());
    }

    #[test]
    fn scim_bool_accepts_strings() {
        assert_eq!(scim_bool(&json!("False")), Some(false));
        assert_eq!(scim_bool(&json!(true)), Some(true));
        assert_eq!(scim_bool(&json!(1)), None);
    }

    #[test]
    fn patch_replace_active_with_path() {
        let b = obj(json!({"schemas":[PATCH_SCHEMA],
            "Operations":[{"op":"replace","path":"active","value":false}]}));
        assert_eq!(
            patch_change("u", &b).unwrap(),
            UserChange {
                active: Some(false),
                email: None
            }
        );
    }

    #[test]
    fn patch_without_path_and_ignored_attributes() {
        let b = obj(json!({"Operations":[{"op":"Replace","value":
            {"active":"True","displayName":"U","name.givenName":"x",
             "emails":[{"value":"n@x.io","primary":true}]}}]}));
        assert_eq!(
            patch_change("u", &b).unwrap(),
            UserChange {
                active: Some(true),
                email: Some("n@x.io".into())
            }
        );
    }

    #[test]
    fn patch_refuses_rename_remove_and_unknown_paths() {
        let op = |o: Value| obj(json!({ "Operations": [o] }));
        assert!(patch_change(
            "u",
            &op(json!({"op":"replace","path":"userName","value":"v"}))
        )
        .is_err());
        assert!(patch_change(
            "u",
            &op(json!({"op":"replace","path":"userName","value":"U"}))
        )
        .is_ok());
        assert!(patch_change("u", &op(json!({"op":"remove","path":"active"}))).is_err());
        assert!(patch_change("u", &op(json!({"op":"add","path":"title","value":"x"}))).is_err());
        assert!(patch_change("u", &obj(json!({"Operations":[]}))).is_err());
        assert!(patch_change(
            "u",
            &obj(json!({"schemas":["x"],
            "Operations":[{"op":"replace","path":"active","value":true}]}))
        )
        .is_err());
    }

    #[test]
    fn put_refuses_rename_and_takes_active_and_email() {
        let b = obj(json!({"userName":"u-renamed","active":true}));
        assert!(put_change("u", &b).unwrap_err().contains("immutable"));
        assert!(put_change("u", &obj(json!({"active":true}))).is_err());
        let b = obj(json!({"userName":"U","active":false,"emails":[{"value":"x@x.io"}]}));
        assert_eq!(
            put_change("u", &b).unwrap(),
            UserChange {
                active: Some(false),
                email: Some("x@x.io".into())
            }
        );
    }

    #[test]
    fn window_and_paging() {
        assert_eq!(window(5, None, None), (0, 5));
        assert_eq!(window(5, Some(2), Some(2)), (1, 2));
        assert_eq!(window(5, Some(0), Some(10)), (0, 5));
        assert_eq!(window(5, Some(9), None), (5, 0));
        let d = paged_list(vec![json!(1), json!(2), json!(3)], Some(2), Some(1));
        assert_eq!(d["totalResults"], 3);
        assert_eq!(d["itemsPerPage"], 1);
        assert_eq!(d["startIndex"], 2);
        assert_eq!(d["Resources"], json!([2]));
    }

    #[test]
    fn access_errors_become_scim_errors() {
        let r = from_access(AccessError::new(StatusCode::CONFLICT, "taken"));
        assert_eq!(r.status(), StatusCode::CONFLICT);
    }
}
