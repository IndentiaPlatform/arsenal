//! `/v1/security/users` over the native `users` table
//! (REQ-NEXUS-SECURITY-001..007, REQ-NEXUS-SMOKE-002).
//!
//! A Nexus user is a native `users` row: username, password hash, the admin
//! flag (= the `nx-admin` role) and the active flag (`disabled`/`locked` ⇒
//! inactive ⇒ every credential answers 401). Role membership is the native
//! `user_roles` table by role name. Names, the four-valued status and the
//! e-mail address as sent live in `nexus_user_config` (migration 640),
//! because native e-mail addresses are unique and Nexus's are not. A native
//! user without a side row is rendered from the native columns.
//!
//! Permissions (`nexus:users:*`, `nexus:userschangepw:create`) are enforced
//! by the static gates of [`crate::compat::nexus::authz::ENDPOINTS`]; this
//! module validates, writes and renders.

use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, put},
    Router,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::authz::NX_ADMIN;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{self, NexusJson, Violations};
use crate::services::auth_service::{
    invalidate_user_token_cache_entries, invalidate_user_tokens, AuthService,
};

pub const USERS: &str = "/service/rest/v1/security/users";
pub const USER: &str = "/service/rest/v1/security/users/{user_id}";
pub const CHANGE_PASSWORD: &str = "/service/rest/v1/security/users/{user_id}/change-password";

/// The local user source.
pub const SOURCE_DEFAULT: &str = "default";
/// The LDAP user source.
pub const SOURCE_LDAP: &str = "LDAP";
/// The built-in anonymous user id.
pub const ANONYMOUS_ID: &str = "anonymous";
/// The built-in anonymous role.
pub const NX_ANONYMOUS: &str = "nx-anonymous";
/// Nexus's only password rule.
pub const MIN_PASSWORD_CHARS: usize = 8;
const PASSWORD_TOO_SHORT: &str = "Password must be at least 8 characters";

crate::nexus_enum! {
    /// `ApiUserStatus`.
    pub enum UserStatus: "org.sonatype.nexus.security.internal.rest.ApiUserStatus" {
        Active = "active",
        Locked = "locked",
        Disabled = "disabled",
        ChangePassword = "changepassword",
    }
}

impl UserStatus {
    /// Whether the native account may authenticate.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Active | Self::ChangePassword)
    }
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(USERS, get(list_users).post(create_user))
        .route(USER, put(update_user).delete(delete_user))
        .route(CHANGE_PASSWORD, put(change_password))
}

/// `ApiUser`: exactly the fields Nexus renders, in its order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiUser {
    pub user_id: String,
    pub first_name: String,
    pub last_name: String,
    pub email_address: String,
    pub source: String,
    pub status: String,
    pub read_only: bool,
    pub roles: Vec<String>,
    pub external_roles: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    pub user_id: Option<String>,
    pub source: Option<String>,
}

/// One native user row, with its native role names and its Nexus side row
/// (`nexus_user_config`, absent for users created natively).
#[derive(Debug, Clone, Default, arsenal_store::FromRow)]
pub struct NativeUser {
    pub username: String,
    pub email: String,
    pub display_name: Option<String>,
    pub auth_provider: String,
    pub is_active: bool,
    pub is_admin: bool,
    pub must_change_password: bool,
    pub roles: Vec<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub nexus_email: Option<String>,
    pub nexus_status: Option<String>,
}

/// The Nexus user source a native auth provider belongs to; `None` for
/// principals Nexus has no user source for (SSO, CI identities).
pub fn source_of(auth_provider: &str) -> Option<&'static str> {
    match auth_provider {
        "local" => Some(SOURCE_DEFAULT),
        "ldap" => Some(SOURCE_LDAP),
        _ => None,
    }
}

/// The Nexus status. The side row's status wins while it agrees with the
/// native active flag (an admin may have flipped that natively); otherwise
/// `active|disabled|changepassword` from the native flags.
pub fn status_of(is_active: bool, must_change_password: bool, side: Option<&str>) -> &'static str {
    if let Some(s) = side.and_then(<UserStatus as json::NexusEnum>::from_constant) {
        if s.is_active() == is_active {
            return json::NexusEnum::as_constant(&s);
        }
    }
    match (is_active, must_change_password) {
        (false, _) => "disabled",
        (true, true) => "changepassword",
        (true, false) => "active",
    }
}

/// First / last name: the built-in admin is `Administrator User` as on a
/// fresh Nexus; otherwise the native display name split at its first space,
/// falling back to the user id.
pub fn names_of(username: &str, is_admin: bool, display_name: Option<&str>) -> (String, String) {
    if is_admin && username == "admin" {
        return ("Administrator".into(), "User".into());
    }
    match display_name.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => match d.split_once(' ') {
            Some((first, last)) => (first.to_string(), last.trim().to_string()),
            None => (d.to_string(), String::new()),
        },
        None => (username.to_string(), String::new()),
    }
}

/// The native `display_name` for Nexus names.
pub fn display_name_of(first: &str, last: &str) -> Option<String> {
    let d = format!("{} {}", first.trim(), last.trim());
    let d = d.trim();
    (!d.is_empty()).then(|| d.to_string())
}

impl NativeUser {
    /// The Nexus view, or `None` when the user belongs to no Nexus source.
    pub fn to_api(&self) -> Option<ApiUser> {
        let source = source_of(&self.auth_provider)?;
        let (first_name, last_name) = match (&self.first_name, &self.last_name) {
            (Some(f), Some(l)) => (f.clone(), l.clone()),
            _ => names_of(&self.username, self.is_admin, self.display_name.as_deref()),
        };
        let mut roles = self.roles.clone();
        if self.is_admin && !roles.iter().any(|r| r == NX_ADMIN) {
            roles.insert(0, NX_ADMIN.into());
        }
        Some(ApiUser {
            user_id: self.username.clone(),
            first_name,
            last_name,
            email_address: self
                .nexus_email
                .clone()
                .unwrap_or_else(|| self.email.clone()),
            source: source.into(),
            status: status_of(
                self.is_active,
                self.must_change_password,
                self.nexus_status.as_deref(),
            )
            .into(),
            read_only: source != SOURCE_DEFAULT,
            roles,
            external_roles: Vec::new(),
        })
    }
}

/// The built-in anonymous user, listed while no native row carries it.
pub fn builtin_anonymous() -> ApiUser {
    ApiUser {
        user_id: ANONYMOUS_ID.into(),
        first_name: "Anonymous".into(),
        last_name: "User".into(),
        email_address: "anonymous@example.org".into(),
        source: SOURCE_DEFAULT.into(),
        status: "active".into(),
        read_only: false,
        roles: vec![NX_ANONYMOUS.into()],
        external_roles: Vec::new(),
    }
}

/// Filter and order the listing like Nexus: `userId` is a case-insensitive
/// prefix, `source` an exact source name (unknown → empty), built-in
/// anonymous added when the default source is listed.
pub fn select(users: Vec<NativeUser>, query: &ListQuery) -> Vec<ApiUser> {
    let mut out: Vec<ApiUser> = users.iter().filter_map(NativeUser::to_api).collect();
    if !out.iter().any(|u| u.user_id == ANONYMOUS_ID) {
        out.push(builtin_anonymous());
    }
    if let Some(source) = query.source.as_deref().filter(|s| !s.is_empty()) {
        out.retain(|u| u.source == source);
    }
    if let Some(prefix) = query.user_id.as_deref().filter(|p| !p.is_empty()) {
        let prefix = prefix.to_lowercase();
        out.retain(|u| u.user_id.to_lowercase().starts_with(&prefix));
    }
    out.sort_by(|a, b| a.user_id.cmp(&b.user_id));
    out
}

/// Native users with their roles and side row; `$1` restricts to one
/// username (NULL = all).
const USER_SELECT: &str = "SELECT u.username, u.email, u.display_name, \
        u.auth_provider::text AS auth_provider, u.is_active, u.is_admin, u.must_change_password, \
        COALESCE(ARRAY_AGG(r.name ORDER BY r.name) FILTER (WHERE r.name IS NOT NULL), '{}') \
            AS roles, \
        MAX(c.first_name) AS first_name, MAX(c.last_name) AS last_name, \
        MAX(c.email_address) AS nexus_email, MAX(c.status) AS nexus_status \
     FROM users u \
     LEFT JOIN nexus_user_config c ON c.user_id = u.id \
     LEFT JOIN user_roles ur ON ur.user_id = u.id \
     LEFT JOIN roles r ON r.id = ur.role_id \
     WHERE ($1::text IS NULL OR u.username = $1) \
     GROUP BY u.id ORDER BY u.username";

pub(crate) async fn load(
    db: &arsenal_store::StorePool,
    user_id: Option<&str>,
) -> Result<Vec<NativeUser>, arsenal_store::Error> {
    arsenal_store::query_as::<_, NativeUser>(USER_SELECT)
        .bind(user_id)
        .fetch_all(db)
        .await
}

async fn list_users(State(state): State<SharedState>, Query(query): Query<ListQuery>) -> Response {
    match load(&state.db, None).await {
        Ok(users) => json::pretty(&select(users, &query)),
        Err(err) => NexusError::server_text(err.to_string()).into_response(),
    }
}

// --------------------------------------------------------------- validation

/// `@Email` as Hibernate Validator applies it: one `@`, a non-empty local
/// part and a dotted-or-plain domain of non-empty labels, no whitespace.
pub fn is_well_formed_email(email: &str) -> bool {
    let Some((local, domain)) = email.rsplit_once('@') else {
        return false;
    };
    !local.is_empty()
        && !local.contains('@')
        && !domain.is_empty()
        && domain.split('.').all(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_alphanumeric() || c == '-')
        })
        && !email.chars().any(char::is_whitespace)
}

/// `[{"id":"*","message":"Password must be at least 8 characters"}]`.
pub fn check_password_length(password: &str) -> NexusResult<()> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(NexusError::validation([("*", PASSWORD_TOO_SHORT)]));
    }
    Ok(())
}

fn not_found(user_id: &str) -> NexusError {
    NexusError::star(
        StatusCode::NOT_FOUND,
        format!("User '{user_id}' not found."),
    )
}

fn db_err(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

/// `ApiCreateUser`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateUser {
    pub user_id: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email_address: Option<String>,
    pub password: Option<String>,
    pub status: Option<UserStatus>,
    pub roles: Option<Vec<String>>,
}

impl CreateUser {
    /// Bean validation (`ApiCreateUser.createUser.arg0.<field>`), then the
    /// password rule.
    pub fn validate(&self) -> NexusResult<()> {
        let mut v = Violations::new("ApiCreateUser.createUser.arg0");
        v.not_empty("userId", self.user_id.as_deref())
            .not_null("status", &self.status)
            .not_empty("password", self.password.as_deref());
        email_violation(&mut v, self.email_address.as_deref(), true);
        v.finish()?;
        check_password_length(self.password.as_deref().unwrap_or_default())
    }
}

/// `ApiUser` as a request body (`PUT /users/{userId}`).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateUser {
    pub user_id: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email_address: Option<String>,
    pub source: Option<String>,
    pub status: Option<UserStatus>,
    pub roles: Option<Vec<String>>,
}

impl UpdateUser {
    /// Bean validation (`ApiUser.updateUser.arg1.<field>`).
    pub fn validate(&self) -> NexusResult<()> {
        let mut v = Violations::new("ApiUser.updateUser.arg1");
        for (field, value) in [("userId", &self.user_id), ("source", &self.source)] {
            if value.as_deref().is_none_or(|s| s.trim().is_empty()) {
                v.add(field, "must not be blank");
            }
        }
        v.not_null("status", &self.status);
        email_violation(&mut v, self.email_address.as_deref(), false);
        v.finish()
    }
}

/// `@NotEmpty @Email emailAddress` (on update an absent address keeps the
/// stored one).
fn email_violation(v: &mut Violations, email: Option<&str>, required: bool) {
    match email {
        None | Some("") if required => {
            v.add("emailAddress", "must not be empty");
        }
        Some(e) if !e.is_empty() && !is_well_formed_email(e) => {
            v.add("emailAddress", "must be a well-formed email address");
        }
        _ => {}
    }
}

/// The native role ids of `names`, or the Nexus error for the first unknown.
async fn resolve_roles(db: &arsenal_store::StorePool, names: &[String]) -> NexusResult<Vec<Uuid>> {
    let rows: Vec<(Uuid, String)> =
        arsenal_store::query_as("SELECT id, name FROM roles WHERE name = ANY($1)")
            .bind(names)
            .fetch_all(db)
            .await
            .map_err(db_err)?;
    let mut ids = Vec::new();
    for name in names {
        match rows.iter().find(|(_, n)| n == name) {
            Some((id, _)) if !ids.contains(id) => ids.push(*id),
            Some(_) => {}
            None => {
                return Err(NexusError::validation([(
                    "roles",
                    format!("Unable to locate roleId: {name}"),
                )]))
            }
        }
    }
    Ok(ids)
}

/// The address the native row can carry: the Nexus one unless another
/// native user already has it (native addresses are unique, Nexus's are not).
async fn native_email(
    tx: &mut arsenal_store::StoreConnection,
    email: &str,
    except: Option<Uuid>,
) -> NexusResult<String> {
    let taken: bool = arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users WHERE lower(email) = lower($1) \
         AND ($2::uuid IS NULL OR id <> $2))",
    )
    .bind(email)
    .bind(except)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    Ok(if taken {
        format!("nexus-{}@users.invalid", Uuid::new_v4().simple())
    } else {
        email.to_string()
    })
}

async fn upsert_side(
    tx: &mut arsenal_store::StoreConnection,
    id: Uuid,
    first: &str,
    last: &str,
    email: &str,
    status: UserStatus,
) -> NexusResult<()> {
    arsenal_store::query(
        "INSERT INTO nexus_user_config (user_id, first_name, last_name, email_address, status) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (user_id) DO UPDATE SET first_name = $2, last_name = $3, \
             email_address = $4, status = $5, updated_at = NOW()",
    )
    .bind(id)
    .bind(first)
    .bind(last)
    .bind(email)
    .bind(json::NexusEnum::as_constant(&status))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

async fn replace_roles(
    tx: &mut arsenal_store::StoreConnection,
    id: Uuid,
    roles: &[Uuid],
) -> NexusResult<()> {
    arsenal_store::query("DELETE FROM user_roles WHERE user_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    arsenal_store::query(
        "INSERT INTO user_roles (user_id, role_id) SELECT $1, unnest($2::uuid[]) \
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(roles)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Every cached credential of `id` stops working on the next request
/// (deactivation, deletion, password or admin change), like the native
/// user handlers do.
async fn revoke_sessions(state: &SharedState, id: Uuid) {
    invalidate_user_token_cache_entries(id);
    invalidate_user_tokens(id);
    let auth = AuthService::new(state.db.clone(), Arc::new(state.config.clone()));
    if let Err(e) = auth.revoke_all_refresh_token_families(id).await {
        tracing::warn!(user_id = %id, error = %e, "nexus: refresh-token revocation failed");
    }
}

/// `(id, is_admin, is_active, auth_provider)` of a native user by name.
async fn find(
    db: &arsenal_store::StorePool,
    user_id: &str,
) -> NexusResult<Option<(Uuid, bool, bool, String)>> {
    arsenal_store::query_as(
        "SELECT id, is_admin, is_active, auth_provider::text FROM users WHERE username = $1",
    )
    .bind(user_id)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// Give the built-in anonymous user ([`builtin_anonymous`]) its native row,
/// with the built-in's fields and role. It cannot log in: its password is a
/// random value nobody holds. A concurrent first edit inserts nothing twice.
async fn materialize_anonymous(db: &arsenal_store::StorePool) -> NexusResult<()> {
    let builtin = builtin_anonymous();
    let role_ids = resolve_roles(db, &builtin.roles).await?;
    let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let hash = AuthService::hash_password(&secret).await?;
    let mut tx = db.begin().await.map_err(db_err)?;
    let native = native_email(&mut tx, &builtin.email_address, None).await?;
    let id: Option<Uuid> = arsenal_store::query_scalar(
        "INSERT INTO users (username, email, password_hash, display_name, auth_provider, \
             is_admin, is_active, is_service_account, must_change_password) \
         VALUES ($1, $2, $3, $4, 'local', false, true, false, false) \
         ON CONFLICT (username) DO NOTHING RETURNING id",
    )
    .bind(ANONYMOUS_ID)
    .bind(&native)
    .bind(&hash)
    .bind(display_name_of(&builtin.first_name, &builtin.last_name))
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    if let Some(id) = id {
        upsert_side(
            &mut tx,
            id,
            &builtin.first_name,
            &builtin.last_name,
            &builtin.email_address,
            UserStatus::Active,
        )
        .await?;
        replace_roles(&mut tx, id, &role_ids).await?;
    }
    tx.commit().await.map_err(db_err)?;
    Ok(())
}

fn wants_admin(roles: &[String]) -> bool {
    roles.iter().any(|r| r == NX_ADMIN)
}

// ----------------------------------------------------------------- handlers

async fn create_user(
    State(state): State<SharedState>,
    NexusJson(body): NexusJson<CreateUser>,
) -> NexusResult<Response> {
    body.validate()?;
    let user_id = body.user_id.clone().unwrap_or_default();
    let password = body.password.clone().unwrap_or_default();
    let email = body.email_address.clone().unwrap_or_default();
    let status = body.status.unwrap_or(UserStatus::Active);
    let first = body.first_name.clone().unwrap_or_default();
    let last = body.last_name.clone().unwrap_or_default();
    let role_names = body.roles.clone().unwrap_or_default();

    if find(&state.db, &user_id).await?.is_some() {
        return Err(NexusError::validation([(
            "userId",
            format!("User '{user_id}' already exists."),
        )]));
    }
    let role_ids = resolve_roles(&state.db, &role_names).await?;
    let hash = AuthService::hash_password(&password).await?;

    let mut tx = state.db.begin().await.map_err(db_err)?;
    let native = native_email(&mut tx, &email, None).await?;
    let id: Uuid = arsenal_store::query_scalar(
        "INSERT INTO users (username, email, password_hash, display_name, auth_provider, \
             is_admin, is_active, is_service_account, must_change_password) \
         VALUES ($1, $2, $3, $4, 'local', $5, $6, false, false) RETURNING id",
    )
    .bind(&user_id)
    .bind(&native)
    .bind(&hash)
    .bind(display_name_of(&first, &last))
    .bind(wants_admin(&role_names))
    .bind(status.is_active())
    .fetch_one(&mut *tx)
    .await
    .map_err(
        |e| match e.as_database_error().and_then(|d| d.constraint()) {
            Some(c) if c.contains("username") => {
                NexusError::validation([("userId", format!("User '{user_id}' already exists."))])
            }
            _ => db_err(e),
        },
    )?;
    upsert_side(&mut tx, id, &first, &last, &email, status).await?;
    replace_roles(&mut tx, id, &role_ids).await?;
    tx.commit().await.map_err(db_err)?;
    state
        .event_bus
        .emit("user.created", id, Some("nexus".to_string()));
    super::reproject(&state).await;

    let user = load(&state.db, Some(&user_id))
        .await
        .map_err(db_err)?
        .first()
        .and_then(NativeUser::to_api)
        .ok_or_else(|| not_found(&user_id))?;
    Ok(json::pretty(&user))
}

async fn update_user(
    State(state): State<SharedState>,
    Path(path_id): Path<String>,
    NexusJson(body): NexusJson<UpdateUser>,
) -> NexusResult<Response> {
    body.validate()?;
    if body.user_id.as_deref() != Some(path_id.as_str()) {
        return Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            "The path's userId does not match the body",
        ));
    }
    let found = match find(&state.db, &path_id).await? {
        // The built-in anonymous user has no native row until it is first
        // edited (Nexus stores it like any other user, so it can be edited).
        None if path_id == ANONYMOUS_ID => {
            materialize_anonymous(&state.db).await?;
            find(&state.db, &path_id).await?
        }
        found => found,
    };
    let Some((id, was_admin, was_active, _)) = found else {
        return Err(not_found(&path_id));
    };
    let role_names = body.roles.clone().unwrap_or_default();
    let role_ids = resolve_roles(&state.db, &role_names).await?;
    let status = body.status.unwrap_or(UserStatus::Active);
    let admin = wants_admin(&role_names);
    let first = body.first_name.clone().unwrap_or_default();
    let last = body.last_name.clone().unwrap_or_default();

    // Pre-mark before the write (fail-secure, as the native handlers do).
    let revoke = (was_active && !status.is_active()) || admin != was_admin;
    if revoke {
        invalidate_user_token_cache_entries(id);
        invalidate_user_tokens(id);
    }

    let mut tx = state.db.begin().await.map_err(db_err)?;
    let current: String = arsenal_store::query_scalar(
        "SELECT COALESCE(c.email_address, u.email) FROM users u \
         LEFT JOIN nexus_user_config c ON c.user_id = u.id WHERE u.id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    let email = body
        .email_address
        .clone()
        .filter(|e| !e.is_empty())
        .unwrap_or(current);
    let native = native_email(&mut tx, &email, Some(id)).await?;
    arsenal_store::query(
        "UPDATE users SET email = $2, display_name = $3, is_active = $4, is_admin = $5, \
             privileges_changed_at = CASE WHEN $6 THEN NOW() ELSE privileges_changed_at END, \
             updated_at = NOW() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(&native)
    .bind(display_name_of(&first, &last))
    .bind(status.is_active())
    .bind(admin)
    .bind(admin != was_admin)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    upsert_side(&mut tx, id, &first, &last, &email, status).await?;
    replace_roles(&mut tx, id, &role_ids).await?;
    tx.commit().await.map_err(db_err)?;
    if revoke {
        revoke_sessions(&state, id).await;
    }
    state
        .event_bus
        .emit("user.updated", id, Some("nexus".to_string()));
    super::reproject(&state).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The new password of `PUT .../change-password` (a `text/plain` body).
pub fn new_password(body: &[u8]) -> NexusResult<String> {
    let password = String::from_utf8_lossy(body).to_string();
    if password.is_empty() {
        return Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            "Password must be supplied.",
        ));
    }
    check_password_length(&password)?;
    Ok(password)
}

async fn change_password(
    State(state): State<SharedState>,
    Path(user_id): Path<String>,
    body: Bytes,
) -> NexusResult<Response> {
    let password = new_password(&body)?;
    let Some((id, ..)) = find(&state.db, &user_id).await? else {
        return Err(not_found(&user_id));
    };
    let hash = AuthService::hash_password(&password).await?;
    invalidate_user_token_cache_entries(id);
    invalidate_user_tokens(id);
    arsenal_store::query(
        "UPDATE users SET password_hash = $2, must_change_password = false, \
             password_changed_at = NOW(), updated_at = NOW() WHERE id = $1",
    )
    .bind(id)
    .bind(&hash)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    revoke_sessions(&state, id).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete_user(
    State(state): State<SharedState>,
    Path(user_id): Path<String>,
) -> NexusResult<Response> {
    let Some((id, ..)) = find(&state.db, &user_id).await? else {
        return Err(not_found(&user_id));
    };
    revoke_sessions(&state, id).await;
    let deleted = arsenal_store::query("DELETE FROM users WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(db_err)?
        .rows_affected();
    if deleted == 0 {
        return Err(not_found(&user_id));
    }
    state
        .event_bus
        .emit("user.deleted", id, Some("nexus".to_string()));
    super::reproject(&state).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn native(username: &str, provider: &str, admin: bool, roles: &[&str]) -> NativeUser {
        NativeUser {
            username: username.into(),
            email: format!("{username}@example.org"),
            display_name: None,
            auth_provider: provider.into(),
            is_active: true,
            is_admin: admin,
            must_change_password: false,
            roles: roles.iter().map(|r| r.to_string()).collect(),
            ..Default::default()
        }
    }

    fn ids(users: &[ApiUser]) -> Vec<&str> {
        users.iter().map(|u| u.user_id.as_str()).collect()
    }

    fn q(user_id: Option<&str>, source: Option<&str>) -> ListQuery {
        ListQuery {
            user_id: user_id.map(Into::into),
            source: source.map(Into::into),
        }
    }

    #[test]
    fn user_object_has_exactly_the_nexus_fields() {
        let v = serde_json::to_value(builtin_anonymous()).unwrap();
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "emailAddress",
                "externalRoles",
                "firstName",
                "lastName",
                "readOnly",
                "roles",
                "source",
                "status",
                "userId"
            ]
        );
    }

    #[test]
    fn admin_is_administrator_user_with_nx_admin() {
        let u = native("admin", "local", true, &[]).to_api().unwrap();
        assert_eq!(
            (u.first_name.as_str(), u.last_name.as_str()),
            ("Administrator", "User")
        );
        assert_eq!(u.roles, [NX_ADMIN]);
        assert_eq!(u.source, SOURCE_DEFAULT);
        assert!(!u.read_only);
        let u = native("root", "local", true, &[NX_ADMIN, "dev"])
            .to_api()
            .unwrap();
        assert_eq!(u.roles, [NX_ADMIN, "dev"]);
    }

    #[test]
    fn names_split_the_display_name() {
        assert_eq!(
            names_of("jd", false, Some(" Jane  van Dam ")),
            ("Jane".into(), "van Dam".into())
        );
        assert_eq!(
            names_of("jd", false, Some("Jane")),
            ("Jane".into(), String::new())
        );
        assert_eq!(
            names_of("jd", false, Some("  ")),
            ("jd".into(), String::new())
        );
        assert_eq!(names_of("jd", false, None), ("jd".into(), String::new()));
    }

    #[test]
    fn status_follows_the_native_flags() {
        assert_eq!(status_of(true, false, None), "active");
        assert_eq!(status_of(true, true, None), "changepassword");
        assert_eq!(status_of(false, true, None), "disabled");
        // the side row wins while it agrees with the native active flag
        assert_eq!(status_of(false, false, Some("locked")), "locked");
        assert_eq!(
            status_of(true, false, Some("changepassword")),
            "changepassword"
        );
        // a native re-activation of a locked user shows as active
        assert_eq!(status_of(true, false, Some("locked")), "active");
        assert_eq!(status_of(false, false, Some("active")), "disabled");
        assert_eq!(status_of(true, false, Some("bogus")), "active");
    }

    #[test]
    fn sso_and_ci_principals_have_no_source() {
        assert!(native("x", "oidc", false, &[]).to_api().is_none());
        assert!(native("x", "ci", false, &[]).to_api().is_none());
        let l = native("x", "ldap", false, &[]).to_api().unwrap();
        assert_eq!(l.source, SOURCE_LDAP);
        assert!(l.read_only);
    }

    #[test]
    fn listing_filters_by_case_insensitive_prefix_and_source() {
        let users = || {
            vec![
                native("admin", "local", true, &[]),
                native("ep-alice", "local", false, &[]),
                native("ep-bob", "ldap", false, &[]),
                native("sso", "oidc", false, &[]),
            ]
        };
        assert_eq!(
            ids(&select(users(), &q(None, None))),
            ["admin", "anonymous", "ep-alice", "ep-bob"]
        );
        assert_eq!(
            ids(&select(users(), &q(Some("EP-"), None))),
            ["ep-alice", "ep-bob"]
        );
        assert_eq!(ids(&select(users(), &q(Some("admin"), None))), ["admin"]);
        assert_eq!(
            ids(&select(users(), &q(None, Some("default")))),
            ["admin", "anonymous", "ep-alice"]
        );
        assert_eq!(ids(&select(users(), &q(None, Some("LDAP")))), ["ep-bob"]);
        assert!(select(users(), &q(None, Some("nope"))).is_empty());
    }

    #[test]
    fn a_native_anonymous_row_replaces_the_builtin() {
        let mut anon = native("anonymous", "local", false, &[NX_ANONYMOUS]);
        anon.is_active = false;
        let out = select(vec![anon], &q(Some("anon"), None));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].status, "disabled");
    }

    #[test]
    fn side_row_names_and_email_win() {
        let mut u = native("ep", "local", false, &[]);
        u.email = "nexus-x@users.invalid".into();
        u.first_name = Some("Ep".into());
        u.last_name = Some("Test".into());
        u.nexus_email = Some("ep@example.org".into());
        u.nexus_status = Some("locked".into());
        u.is_active = false;
        let a = u.to_api().unwrap();
        assert_eq!(
            (
                a.first_name.as_str(),
                a.last_name.as_str(),
                a.email_address.as_str()
            ),
            ("Ep", "Test", "ep@example.org")
        );
        assert_eq!(a.status, "locked");
    }

    #[test]
    fn email_shapes() {
        for ok in ["ep@example.org", "a.b+c@x", "x@sub.example.org"] {
            assert!(is_well_formed_email(ok), "{ok}");
        }
        for bad in [
            "not-an-email",
            "@x.org",
            "a@",
            "a@@b",
            "a b@x.org",
            "a@x..org",
            "a@-x.org",
        ] {
            assert!(!is_well_formed_email(bad), "{bad}");
        }
    }

    fn entries(err: NexusError) -> Vec<(String, String)> {
        err.into_entries()
            .into_iter()
            .map(|e| (e.id, e.message))
            .collect()
    }

    fn create(f: impl FnOnce(&mut CreateUser)) -> NexusResult<()> {
        let mut c = CreateUser {
            user_id: Some("u".into()),
            email_address: Some("ep@example.org".into()),
            password: Some("Long-enough-1".into()),
            status: Some(UserStatus::Active),
            ..Default::default()
        };
        f(&mut c);
        c.validate()
    }

    #[test]
    fn create_validation_texts() {
        assert!(create(|_| {}).is_ok());
        let p = "ApiCreateUser.createUser.arg0";
        assert_eq!(
            entries(create(|c| c.email_address = None).unwrap_err()),
            [(format!("{p}.emailAddress"), "must not be empty".to_string())]
        );
        assert_eq!(
            entries(create(|c| c.email_address = Some(String::new())).unwrap_err()),
            [(format!("{p}.emailAddress"), "must not be empty".to_string())]
        );
        assert_eq!(
            entries(create(|c| c.email_address = Some("not-an-email".into())).unwrap_err()),
            [(
                format!("{p}.emailAddress"),
                "must be a well-formed email address".to_string()
            )]
        );
        assert_eq!(
            entries(create(|c| c.password = None).unwrap_err()),
            [(format!("{p}.password"), "must not be empty".to_string())]
        );
        assert_eq!(
            entries(create(|c| c.password = Some("short".into())).unwrap_err()),
            [("*".to_string(), PASSWORD_TOO_SHORT.to_string())]
        );
    }

    #[test]
    fn bad_status_is_a_jackson_enum_error_on_status() {
        let err = json::parse::<CreateUser>(br#"{"userId":"u","status":"bogus"}"#).unwrap_err();
        let e = entries(err);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].0, "status");
        assert!(e[0].1.starts_with(
            "Cannot deserialize value of type `org.sonatype.nexus.security.internal.rest.ApiUserStatus` from String \"bogus\""
        ));
        assert!(e[0]
            .1
            .ends_with("[active, locked, disabled, changepassword]"));
    }

    #[test]
    fn update_validation_texts() {
        let p = "ApiUser.updateUser.arg1";
        let mut e = entries(UpdateUser::default().validate().unwrap_err());
        e.sort();
        assert_eq!(
            e,
            [
                (format!("{p}.source"), "must not be blank".to_string()),
                (format!("{p}.status"), "must not be null".to_string()),
                (format!("{p}.userId"), "must not be blank".to_string()),
            ]
        );
        let ok = UpdateUser {
            user_id: Some("u".into()),
            source: Some("default".into()),
            status: Some(UserStatus::Disabled),
            ..Default::default()
        };
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn change_password_body_rules() {
        assert_eq!(
            new_password(b"").unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            entries(new_password(b"short").unwrap_err()),
            [("*".to_string(), PASSWORD_TOO_SHORT.to_string())]
        );
        assert_eq!(new_password(b"Long-enough").unwrap(), "Long-enough");
    }

    #[test]
    fn status_activity_and_names() {
        assert!(UserStatus::Active.is_active());
        assert!(UserStatus::ChangePassword.is_active());
        assert!(!UserStatus::Locked.is_active());
        assert!(!UserStatus::Disabled.is_active());
        assert_eq!(display_name_of(" Ep ", "Test"), Some("Ep Test".into()));
        assert_eq!(display_name_of("", ""), None);
        assert!(wants_admin(&["x".into(), NX_ADMIN.into()]));
        assert!(!wants_admin(&[]));
    }
}
