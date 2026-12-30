//! `/artifactory/api/security/users[/<name>]` (REQ-SECURITY-007..013).
//!
//! - `PUT <name>` creates the user (`201`) through the fork's
//!   `create_user`, or replaces an existing one (`201`, as the original
//!   answers). A new user joins every `autoJoin` group in addition to the
//!   `groups` it names (REQ-SECURITY-009, DEEP-REPO-058).
//! - `POST <name>` updates only the given fields (`200`; `404` for an unknown
//!   user). `groups` replaces the user's group set. Omitted booleans keep
//!   their value (spec open question 7).
//! - `GET <name>` never returns the password; `GET` lists
//!   `{name, uri, realm}` including the built-in `anonymous` principal.
//! - `DELETE <name>` goes through the fork's `delete_user`, which evicts the
//!   user's cached credentials, so a later login answers `401`.
//!
//! A malformed `email` is a `400` and nothing is written (REQ-SECURITY-010).

use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    Extension, Json,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::handlers::users as native;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::handlers::artifactory_base;
use crate::services::auth_service::AuthService;

use super::{
    db_err, group_ids, opt_bool, opt_names, opt_str, parse_object, replace_user_groups,
    security_uri, text_ok, ApiResult, INTERNAL_REALM,
};

/// Name of the built-in anonymous principal (DEEP-REPO-059).
pub const ANONYMOUS: &str = "anonymous";

/// A user row with what the Artifactory document needs.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct UserRow {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub is_admin: bool,
    pub auth_provider: String,
    pub password_hash: Option<String>,
    pub last_login_at: Option<chrono::DateTime<chrono::Utc>>,
    pub profile_updatable: Option<bool>,
    pub disable_ui_access: Option<bool>,
    pub internal_password_disabled: Option<bool>,
}

/// The Artifactory per-user flags (`compat_user_config`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flags {
    pub profile_updatable: bool,
    pub disable_ui_access: bool,
    pub internal_password_disabled: bool,
}

impl Default for Flags {
    fn default() -> Self {
        Self {
            profile_updatable: true,
            disable_ui_access: false,
            internal_password_disabled: false,
        }
    }
}

impl Flags {
    pub(crate) fn of(row: &UserRow) -> Self {
        let d = Self::default();
        Self {
            profile_updatable: row.profile_updatable.unwrap_or(d.profile_updatable),
            disable_ui_access: row.disable_ui_access.unwrap_or(d.disable_ui_access),
            internal_password_disabled: row
                .internal_password_disabled
                .unwrap_or(d.internal_password_disabled),
        }
    }

    /// `self` with every flag present in `body` applied.
    fn apply(self, body: &Map<String, Value>) -> ApiResult<Self> {
        Ok(Self {
            profile_updatable: opt_bool(body, "profileUpdatable")?
                .unwrap_or(self.profile_updatable),
            disable_ui_access: opt_bool(body, "disableUIAccess")?.unwrap_or(self.disable_ui_access),
            internal_password_disabled: opt_bool(body, "internalPasswordDisabled")?
                .unwrap_or(self.internal_password_disabled),
        })
    }
}

/// The validated fields of a user create/update body.
#[derive(Debug, Default)]
struct UserInput {
    email: Option<String>,
    password: Option<String>,
    admin: Option<bool>,
    groups: Option<Vec<String>>,
}

impl UserInput {
    fn parse(body: &Map<String, Value>) -> ApiResult<Self> {
        let email = opt_str(body, "email")?.map(str::trim).map(str::to_string);
        if let Some(e) = &email {
            if !is_valid_email(e) {
                return Err(ArtifactoryError::bad_request(format!(
                    "invalid email '{e}'"
                )));
            }
        }
        Ok(Self {
            email,
            password: opt_str(body, "password")?.map(str::to_string),
            admin: opt_bool(body, "admin")?,
            groups: opt_names(body, "groups")?,
        })
    }
}

/// A plausible address: one `@`, a non-empty local part, a dotted domain,
/// no whitespace.
pub fn is_valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && !email.chars().any(char::is_whitespace)
}

/// The Artifactory realm of a fork auth provider.
pub fn realm_of(auth_provider: &str) -> String {
    match auth_provider {
        "local" | "" => INTERNAL_REALM.to_string(),
        other => other.to_string(),
    }
}

/// The Artifactory user document. Never carries the password.
pub fn user_document(row: &UserRow, groups: &[String]) -> Value {
    let flags = Flags::of(row);
    let mut doc = json!({
        "name": row.username,
        "email": row.email,
        "admin": row.is_admin,
        "profileUpdatable": flags.profile_updatable,
        "disableUIAccess": flags.disable_ui_access,
        "internalPasswordDisabled": flags.internal_password_disabled,
        "realm": realm_of(&row.auth_provider),
        "groups": groups,
    });
    if let Some(at) = row.last_login_at {
        doc["lastLoggedIn"] = json!(at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
    doc
}

/// The document of the built-in anonymous principal when no row backs it.
fn anonymous_document() -> Value {
    json!({
        "name": ANONYMOUS,
        "email": "",
        "admin": false,
        "profileUpdatable": false,
        "disableUIAccess": true,
        "internalPasswordDisabled": true,
        "realm": INTERNAL_REALM,
        "groups": [],
    })
}

const USER_SELECT: &str = "SELECT u.id, u.username, u.email, u.is_admin, \
     u.auth_provider::text AS auth_provider, u.password_hash, u.last_login_at, \
     c.profile_updatable, c.disable_ui_access, c.internal_password_disabled \
     FROM users u LEFT JOIN compat_user_config c ON c.user_id = u.id \
     WHERE u.username = $1";

pub(crate) async fn find_user(state: &SharedState, name: &str) -> ApiResult<Option<UserRow>> {
    arsenal_store::query_as::<_, UserRow>(USER_SELECT)
        .bind(name)
        .fetch_optional(&state.db)
        .await
        .map_err(db_err)
}

pub(crate) fn unknown_user(name: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("User '{name}' does not exist"))
}

pub(super) async fn group_names_of(state: &SharedState, user_id: Uuid) -> ApiResult<Vec<String>> {
    arsenal_store::query_scalar(
        "SELECT g.name FROM user_group_members m JOIN groups g ON g.id = m.group_id \
         WHERE m.user_id = $1 ORDER BY g.name",
    )
    .bind(user_id)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

async fn save_flags(state: &SharedState, user_id: Uuid, flags: Flags) -> ApiResult<()> {
    arsenal_store::query(
        "INSERT INTO compat_user_config \
           (user_id, profile_updatable, disable_ui_access, internal_password_disabled) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_id) DO UPDATE SET profile_updatable = $2, \
           disable_ui_access = $3, internal_password_disabled = $4, updated_at = now()",
    )
    .bind(user_id)
    .bind(flags.profile_updatable)
    .bind(flags.disable_ui_access)
    .bind(flags.internal_password_disabled)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Every `autoJoin` group (REQ-SECURITY-009).
async fn auto_join_groups(state: &SharedState) -> ApiResult<Vec<Uuid>> {
    arsenal_store::query_scalar(
        "SELECT group_id FROM compat_group_config \
         WHERE auto_join AND NOT admin_privileges",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

/// Email and admin flag through the fork's `update_user` (which handles the
/// privilege-change token invalidation), skipped when nothing changes.
async fn update_core(
    state: &SharedState,
    auth: &AuthExtension,
    row: &UserRow,
    email: Option<String>,
    admin: Option<bool>,
) -> ApiResult<()> {
    let email = email.filter(|e| *e != row.email);
    let admin = admin.filter(|a| *a != row.is_admin);
    if email.is_none() && admin.is_none() {
        return Ok(());
    }
    let _updated = native::update_user(
        State(state.clone()),
        Extension(auth.clone()),
        Path(row.id),
        Json(native::UpdateUserRequest {
            email,
            display_name: None,
            is_active: None,
            is_admin: admin,
        }),
    )
    .await?;
    Ok(())
}

/// Set a new password when it differs from the current one, through the
/// native password change: policy, password history, the `PASSWORD_CHANGED`
/// audit entry, credential invalidation, and refusal for SSO users (no local
/// password). Resending the current password is a no-op, as the original
/// answers a `PUT` that repeats the user document.
async fn set_password(
    state: &SharedState,
    auth: &AuthExtension,
    row: &UserRow,
    password: &str,
) -> ApiResult<()> {
    if let Some(hash) = &row.password_hash {
        if AuthService::verify_password(password, hash)
            .await
            .unwrap_or(false)
        {
            return Ok(());
        }
    }
    native::change_password_inner(
        state,
        auth,
        row.id,
        native::ChangePasswordRequest {
            current_password: None,
            new_password: password.to_string(),
        },
    )
    .await?;
    Ok(())
}

/// `GET /artifactory/api/security/users`.
pub async fn list(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> ApiResult<Json<Value>> {
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT username, auth_provider::text FROM users \
         WHERE NOT is_service_account ORDER BY username",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let base = artifactory_base(&headers, &uri);
    Ok(Json(list_body(&base, rows)))
}

/// The list body: `{name, uri, realm}` per user, plus `anonymous` when no
/// row backs it (REQ-SECURITY-012).
pub fn list_body(base: &str, rows: Vec<(String, String)>) -> Value {
    let mut entries: Vec<Value> = rows
        .iter()
        .map(|(name, provider)| {
            json!({
                "name": name,
                "uri": security_uri(base, "users", name),
                "realm": realm_of(provider),
            })
        })
        .collect();
    if !rows.iter().any(|(n, _)| n == ANONYMOUS) {
        entries.push(json!({
            "name": ANONYMOUS,
            "uri": security_uri(base, "users", ANONYMOUS),
            "realm": INTERNAL_REALM,
        }));
    }
    Value::Array(entries)
}

/// `GET /artifactory/api/security/users/<name>`.
pub async fn get_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    match find_user(&state, &name).await? {
        Some(row) => {
            let groups = group_names_of(&state, row.id).await?;
            Ok(Json(user_document(&row, &groups)))
        }
        None if name == ANONYMOUS => Ok(Json(anonymous_document())),
        None => Err(unknown_user(&name)),
    }
}

/// `PUT /artifactory/api/security/users/<name>`: create or replace.
pub async fn create_or_replace(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_object(&body)?;
    match find_user(&state, &name).await? {
        Some(row) => apply_update(&state, &auth, &row, &body, Flags::default()).await?,
        None => create_from(&state, &auth, name, &body).await?,
    }
    Ok(text_ok(StatusCode::CREATED, String::new()))
}

/// Create a user from an Artifactory-keyed body: `email` is required, and
/// `password` too unless `internalPasswordDisabled`. The user joins the
/// `groups` it names plus every `autoJoin` group.
pub(super) async fn create_from(
    state: &SharedState,
    auth: &AuthExtension,
    name: String,
    body: &Map<String, Value>,
) -> ApiResult<()> {
    let input = UserInput::parse(body)?;
    let flags = Flags::default().apply(body)?;
    let explicit_groups = match &input.groups {
        Some(names) => Some(group_ids(&state.db, names).await?),
        None => None,
    };
    let email = input
        .email
        .ok_or_else(|| ArtifactoryError::bad_request("'email' is required"))?;
    if input.password.is_none() && !flags.internal_password_disabled {
        return Err(ArtifactoryError::bad_request("'password' is required"));
    }
    let created = native::create_user(
        State(state.clone()),
        Extension(auth.clone()),
        Json(native::CreateUserRequest {
            username: name,
            email,
            password: input.password,
            display_name: None,
            is_admin: input.admin,
        }),
    )
    .await?;
    let user_id = created.0.user.id;
    save_flags(state, user_id, flags).await?;
    let mut groups = explicit_groups.unwrap_or_default();
    for g in auto_join_groups(state).await? {
        if !groups.contains(&g) {
            groups.push(g);
        }
    }
    replace_user_groups(state, user_id, &groups).await
}

/// Apply an Artifactory-keyed body to an existing user: the given fields
/// change, omitted flags take their value from `base`, and `groups` (when
/// given) replaces the user's group set.
pub(crate) async fn apply_update(
    state: &SharedState,
    auth: &AuthExtension,
    row: &UserRow,
    body: &Map<String, Value>,
    base: Flags,
) -> ApiResult<()> {
    let input = UserInput::parse(body)?;
    let flags = base.apply(body)?;
    let explicit_groups = match &input.groups {
        Some(names) => Some(group_ids(&state.db, names).await?),
        None => None,
    };
    // The password first: a refused one (policy, history, SSO user) leaves
    // the rest of the user untouched.
    if let Some(pw) = &input.password {
        set_password(state, auth, row, pw).await?;
    }
    update_core(state, auth, row, input.email, input.admin).await?;
    save_flags(state, row.id, flags).await?;
    if let Some(ids) = &explicit_groups {
        replace_user_groups(state, row.id, ids).await?;
    }
    Ok(())
}

/// `POST /artifactory/api/security/users/<name>`: partial update.
pub async fn update(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_object(&body)?;
    let row = find_user(&state, &name)
        .await?
        .ok_or_else(|| unknown_user(&name))?;
    apply_update(&state, &auth, &row, &body, Flags::of(&row)).await?;
    Ok(text_ok(StatusCode::OK, String::new()))
}

/// `DELETE /artifactory/api/security/users/<name>`.
pub async fn delete(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    delete_named(&state, auth, &name).await?;
    Ok(text_ok(
        StatusCode::OK,
        format!("User '{name}' has been removed successfully."),
    ))
}

/// Delete a user by name through the fork's `delete_user`; `404` if unknown.
pub(super) async fn delete_named(
    state: &SharedState,
    auth: AuthExtension,
    name: &str,
) -> ApiResult<()> {
    let row = find_user(state, name)
        .await?
        .ok_or_else(|| unknown_user(name))?;
    native::delete_user(State(state.clone()), Extension(auth), Path(row.id)).await?;
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> UserRow {
        UserRow {
            id: Uuid::nil(),
            username: "alice".into(),
            email: "alice@example.com".into(),
            is_admin: false,
            auth_provider: "local".into(),
            password_hash: Some("$argon2id$secret-hash".into()),
            last_login_at: None,
            profile_updatable: None,
            disable_ui_access: Some(true),
            internal_password_disabled: None,
        }
    }

    #[test]
    fn email_validation() {
        for ok in ["a@example.com", "first.last+tag@sub.example.org"] {
            assert!(is_valid_email(ok), "{ok}");
        }
        for bad in [
            "not-an-email",
            "@example.com",
            "a@",
            "a@b",
            "a@@b.com",
            "a@.com",
            "a@b.com.",
            "a@b..com",
            "a b@c.com",
        ] {
            assert!(!is_valid_email(bad), "{bad}");
        }
    }

    #[test]
    fn document_has_the_artifactory_fields_and_no_password() {
        let doc = user_document(&row(), &["readers".to_string()]);
        assert_eq!(doc["name"], "alice");
        assert_eq!(doc["email"], "alice@example.com");
        assert_eq!(doc["admin"], false);
        assert_eq!(doc["profileUpdatable"], true);
        assert_eq!(doc["disableUIAccess"], true);
        assert_eq!(doc["realm"], "internal");
        assert_eq!(doc["groups"], json!(["readers"]));
        assert!(doc.get("password").is_none());
        assert!(doc.get("lastLoggedIn").is_none());
        assert!(!doc.to_string().contains("secret-hash"));

        let mut r = row();
        r.last_login_at = Some(chrono::DateTime::from_timestamp(0, 0).unwrap());
        r.auth_provider = "ldap".into();
        let doc = user_document(&r, &[]);
        assert_eq!(doc["lastLoggedIn"], "1970-01-01T00:00:00.000Z");
        assert_eq!(doc["realm"], "ldap");
        assert_eq!(doc["groups"], json!([]));
    }

    #[test]
    fn flags_keep_omitted_values_and_reject_non_booleans() {
        let base = Flags::of(&row());
        assert!(base.disable_ui_access && base.profile_updatable);
        let body = parse_object(br#"{"profileUpdatable": false}"#).unwrap();
        let f = base.apply(&body).unwrap();
        assert!(!f.profile_updatable);
        assert!(f.disable_ui_access, "omitted flag keeps its value");
        let bad = parse_object(br#"{"disableUIAccess": "yes"}"#).unwrap();
        assert!(base.apply(&bad).is_err());
    }

    #[test]
    fn input_rejects_a_malformed_email() {
        let body = parse_object(br#"{"email":"not-an-email","password":"x"}"#).unwrap();
        let err = UserInput::parse(&body).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(err.messages[0].contains("invalid email"));

        let body = parse_object(br#"{"email":" a@b.com ","admin":true,"groups":["g"]}"#).unwrap();
        let input = UserInput::parse(&body).unwrap();
        assert_eq!(input.email.as_deref(), Some("a@b.com"));
        assert_eq!(input.admin, Some(true));
        assert_eq!(input.groups, Some(vec!["g".to_string()]));
        assert!(input.password.is_none());
    }

    #[test]
    fn list_includes_anonymous_once() {
        let v = list_body(
            "http://h/artifactory",
            vec![
                ("admin".into(), "local".into()),
                ("bob".into(), "saml".into()),
            ],
        );
        let names: Vec<&str> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["admin", "bob", "anonymous"]);
        assert_eq!(v[1]["realm"], "saml");
        assert_eq!(v[0]["uri"], "http://h/artifactory/api/security/users/admin");

        let v = list_body("b", vec![("anonymous".into(), "local".into())]);
        assert_eq!(v.as_array().unwrap().len(), 1);
    }

    #[test]
    fn anonymous_document_is_a_passwordless_internal_user() {
        let doc = anonymous_document();
        assert_eq!(doc["name"], ANONYMOUS);
        assert_eq!(doc["realm"], INTERNAL_REALM);
        assert_eq!(doc["internalPasswordDisabled"], true);
    }
}
