//! Access LDAP settings and LDAP group settings (PLAN-tools 3.7, REQ-TF-113;
//! ported from `arsenal/wave-access` 4a60b95e, PLAN-access 5.2,
//! REQ-ACCESS-041/042), admin only:
//!
//! - `GET/POST/PUT /access/api/v1/ldap/settings`, `GET/DELETE
//!   .../ldap/settings/<key>`: an LDAP setting is a native `ldap_configs` row
//!   (name = `key`, `ldap_url` split into the server URL and the base DN,
//!   `search.search_filter` the user filter, `search.manager_dn` /
//!   `manager_password` the bind credentials). The JFrog fields without a
//!   native column are kept in `compat_ax_ldap_settings` (migration 1010).
//!   The manager password is write-only: it is stored only encrypted by the
//!   native service and never answered.
//! - The `jfrog/artifactory` provider's `ldap_setting_v2` /
//!   `ldap_group_setting_v2` create with `POST .../settings/` (trailing
//!   slash) and update with a full `PUT .../settings/`; `PATCH`/`PUT
//!   .../settings/<key>` merge a partial body over the stored document.
//! - `POST .../ldap/settings/test`: probes the server of a submitted
//!   setting through the native SSRF-vetted probe (resolved IP re-checked at
//!   connect time) and, with manager credentials, a real bind. Any failure is
//!   a `400`.
//! - `GET/POST/PUT /access/api/v1/ldap/groups`, `GET/DELETE
//!   .../ldap/groups/<name>`, `GET .../ldap/groups/strategy`: LDAP group
//!   settings in `compat_ax_ldap_groups`, each bound to an existing setting.
//!
//! An enabled setting gets the native write-time outbound check
//! (`validate_outbound_ldap_url`), exactly like the native admin API. A
//! disabled one is never dialled by the login path, so only its syntax is
//! checked; the test endpoint vets its target on its own.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::compat::security::{opt_bool, opt_str, parse_object};
use crate::error::AppError;
use crate::services::audit_service::{
    audit_fire_and_forget, AuditAction, AuditEntry, ResourceType,
};
use crate::services::auth_config_service::{
    AuthConfigService, CreateLdapConfigRequest, UpdateLdapConfigRequest,
};

use super::common::validate_name;

type AccessResult<T> = Result<T, AccessError>;

pub const SETTINGS_ENDPOINT: &str = "/access/api/v1/ldap/settings";
pub const SETTINGS_TEST_ENDPOINT: &str = "/access/api/v1/ldap/settings/test";
pub const GROUPS_ENDPOINT: &str = "/access/api/v1/ldap/groups";
pub const GROUPS_STRATEGY_ENDPOINT: &str = "/access/api/v1/ldap/groups/strategy";

/// The LDAP group strategies.
pub const STRATEGIES: [&str; 3] = ["STATIC", "DYNAMIC", "HIERARCHICAL"];

/// The native user filter when a setting names none.
const DEFAULT_USER_FILTER: &str = "(uid={0})";

fn bad_request(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

fn setting_not_found(key: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Ldap setting not found. key: {key}"),
    )
}

fn group_not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Ldap group not found. name: {name}"),
    )
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

fn body_object(body: &[u8]) -> AccessResult<Map<String, Value>> {
    parse_object(body).map_err(AccessError::from)
}

// ---------------------------------------------------------------------------
// Settings: pure parsing
// ---------------------------------------------------------------------------

/// A parsed LDAP setting.
#[derive(Debug, Clone, PartialEq)]
pub struct LdapSetting {
    pub key: String,
    pub enabled: bool,
    /// `ldap[s]://host[:port]`, the native `server_url`.
    pub server_url: String,
    /// The base DN of the URL path (may be empty), the native `user_base_dn`.
    pub base_dn: String,
    pub user_filter: String,
    pub email_attribute: Option<String>,
    pub manager_dn: Option<String>,
    pub manager_password: Option<String>,
    /// The submitted document without the manager password.
    pub doc: Map<String, Value>,
}

/// Split `ldap[s]://host[:port][/base dn]` into the server URL and base DN.
pub fn split_ldap_url(url: &str) -> AccessResult<(String, String)> {
    let url = url.trim();
    let (scheme, rest) = if let Some(rest) = url.strip_prefix("ldaps://") {
        ("ldaps://", rest)
    } else if let Some(rest) = url.strip_prefix("ldap://") {
        ("ldap://", rest)
    } else {
        return Err(bad_request("'ldap_url' must use ldap:// or ldaps://"));
    };
    let (authority, base) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty() || authority.contains(['?', '#', '@', ' ']) {
        return Err(bad_request("'ldap_url' must name a host"));
    }
    Ok((format!("{scheme}{authority}"), base.to_string()))
}

/// Parse an LDAP setting document (`POST`, `PUT` and the test).
pub fn parse_setting(body: &Map<String, Value>) -> AccessResult<LdapSetting> {
    let key = opt_str(body, "key")?
        .map(str::trim)
        .ok_or_else(|| bad_request("'key' is required"))?;
    validate_name("Ldap setting", key)?;
    let url = opt_str(body, "ldap_url")?.ok_or_else(|| bad_request("'ldap_url' is required"))?;
    let (server_url, base_dn) = split_ldap_url(url)?;
    let enabled = opt_bool(body, "enabled")?.unwrap_or(true);
    let email_attribute = opt_str(body, "email_attribute")?
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let empty = Map::new();
    let search = match body.get("search") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(m)) => m,
        Some(_) => return Err(bad_request("'search' must be an object")),
    };
    let user_filter = opt_str(search, "search_filter")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_USER_FILTER)
        .to_string();
    let manager_dn = opt_str(search, "manager_dn")?
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let manager_password = opt_str(search, "manager_password")?
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    opt_bool(search, "search_sub_tree")?;
    opt_str(search, "search_base")?;

    Ok(LdapSetting {
        key: key.to_string(),
        enabled,
        server_url,
        base_dn,
        user_filter,
        email_attribute,
        manager_dn,
        manager_password,
        doc: strip_secrets(body),
    })
}

/// The document without the manager password (and the test credentials).
pub fn strip_secrets(body: &Map<String, Value>) -> Map<String, Value> {
    let mut doc = body.clone();
    doc.remove("test_password");
    if let Some(Value::Object(search)) = doc.get_mut("search") {
        search.remove("manager_password");
    }
    doc
}

/// The stored native values of one setting.
#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct SettingRow {
    pub id: Uuid,
    pub name: String,
    pub server_url: String,
    pub user_base_dn: String,
    pub user_filter: String,
    pub email_attribute: String,
    pub bind_dn: Option<String>,
    pub is_enabled: bool,
    pub doc: Option<Value>,
}

/// The wire document of a stored setting: the stored extras with the native
/// values on top, never the manager password.
pub fn setting_document(row: &SettingRow) -> Value {
    let mut doc = match &row.doc {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    let native_url = if row.user_base_dn.is_empty() {
        row.server_url.clone()
    } else {
        format!("{}/{}", row.server_url, row.user_base_dn)
    };
    doc.insert("key".into(), json!(row.name));
    doc.insert("enabled".into(), json!(row.is_enabled));
    doc.insert("ldap_url".into(), json!(native_url));
    doc.insert("email_attribute".into(), json!(row.email_attribute));
    let mut search = match doc.remove("search") {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    search.remove("manager_password");
    // The native row needs a filter, so an omitted or empty one was stored
    // as the default: answer what was submitted then (the provider compares
    // `search_filter` with its own empty value), the native filter otherwise.
    let submitted_blank = search
        .get("search_filter")
        .and_then(Value::as_str)
        .is_none_or(|f| f.trim().is_empty());
    if !(submitted_blank && row.user_filter == DEFAULT_USER_FILTER) {
        search.insert("search_filter".into(), json!(row.user_filter));
    }
    match &row.bind_dn {
        Some(dn) => search.insert("manager_dn".into(), json!(dn)),
        None => search.remove("manager_dn"),
    };
    doc.insert("search".into(), Value::Object(search));
    doc.remove("test_password");
    Value::Object(doc)
}

/// `patch` merged over `base` (objects one level deep, so a partial
/// `search` keeps the stored search fields), with `id_field` forced to the
/// path's `id`.
pub fn merge_patch(
    base: Value,
    patch: Map<String, Value>,
    id_field: &str,
    id: &str,
) -> Map<String, Value> {
    let mut out = match base {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    for (k, v) in patch {
        match (out.get_mut(&k), v) {
            (Some(Value::Object(cur)), Value::Object(new)) => cur.extend(new),
            (_, v) => {
                out.insert(k, v);
            }
        }
    }
    out.insert(id_field.into(), json!(id));
    out
}

// ---------------------------------------------------------------------------
// Settings: handlers
// ---------------------------------------------------------------------------

macro_rules! setting_select {
    () => {
        "SELECT l.id, l.name, l.server_url, l.user_base_dn, l.user_filter, \
            l.email_attribute, l.bind_dn, l.is_enabled, s.doc \
     FROM ldap_configs l LEFT JOIN compat_ax_ldap_settings s ON s.ldap_config_id = l.id"
    };
}

async fn find_setting(state: &SharedState, key: &str) -> AccessResult<Option<SettingRow>> {
    arsenal_store::query_as::<_, SettingRow>(concat!(setting_select!(), " WHERE l.name = $1"))
        .bind(key)
        .fetch_optional(&state.db)
        .await
        .map_err(db_err)
}

async fn store_doc(state: &SharedState, id: Uuid, doc: &Map<String, Value>) -> AccessResult<()> {
    arsenal_store::query(
        "INSERT INTO compat_ax_ldap_settings (ldap_config_id, doc) VALUES ($1, $2) \
         ON CONFLICT (ldap_config_id) DO UPDATE SET doc = EXCLUDED.doc",
    )
    .bind(id)
    .bind(Value::Object(doc.clone()))
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// The native outbound check for a setting the login path may dial.
fn check_outbound(setting: &LdapSetting) -> AccessResult<()> {
    if setting.enabled {
        crate::api::validation::validate_outbound_ldap_url(&setting.server_url, "LDAP server URL")?;
    }
    Ok(())
}

async fn audit(
    state: &SharedState,
    auth: &AuthExtension,
    action: AuditAction,
    id: Uuid,
    name: &str,
    extra: Value,
) {
    sso_audit(state, auth, "ldap", action, id, name, extra).await;
}

/// Audit an SSO provider change made through the Access API (LDAP, SAML).
pub(super) async fn sso_audit(
    state: &SharedState,
    auth: &AuthExtension,
    provider_type: &str,
    action: AuditAction,
    id: Uuid,
    name: &str,
    extra: Value,
) {
    let mut details = json!({ "provider_type": provider_type, "name": name, "via": "access-api" });
    if let (Some(map), Value::Object(extra)) = (details.as_object_mut(), extra) {
        map.extend(extra);
    }
    audit_fire_and_forget(
        state.db.clone(),
        AuditEntry::for_principal(action, ResourceType::SsoProvider, auth)
            .resource(id)
            .resource_name(name)
            .details(details),
    )
    .await;
}

pub(crate) async fn list_settings(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let rows = arsenal_store::query_as::<_, SettingRow>(concat!(
        setting_select!(),
        " ORDER BY l.priority, l.name"
    ))
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(Value::Array(
        rows.iter().map(setting_document).collect(),
    )))
}

pub(crate) async fn get_setting(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<Json<Value>> {
    let row = find_setting(&state, &key)
        .await?
        .ok_or_else(|| setting_not_found(&key))?;
    Ok(Json(setting_document(&row)))
}

async fn create_setting(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    body: Bytes,
) -> AccessResult<Response> {
    let setting = parse_setting(&body_object(&body)?)?;
    check_outbound(&setting)?;
    if find_setting(&state, &setting.key).await?.is_some() {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Ldap setting already exists. key: {}", setting.key),
        ));
    }
    let created = AuthConfigService::create_ldap(
        &state.db,
        CreateLdapConfigRequest {
            name: setting.key.clone(),
            server_url: setting.server_url.clone(),
            bind_dn: setting.manager_dn.clone(),
            bind_password: setting.manager_password.clone(),
            user_base_dn: setting.base_dn.clone(),
            user_filter: Some(setting.user_filter.clone()),
            group_base_dn: None,
            group_filter: None,
            email_attribute: setting.email_attribute.clone(),
            display_name_attribute: None,
            username_attribute: None,
            groups_attribute: None,
            admin_group_dn: None,
            use_starttls: None,
            insecure_skip_verify: None,
            ca_certificate: None,
            is_enabled: Some(setting.enabled),
            priority: None,
        },
    )
    .await?;
    if let Err(e) = store_doc(&state, created.id, &setting.doc).await {
        let _ = AuthConfigService::delete_ldap(&state.db, created.id).await;
        return Err(e);
    }
    audit(
        &state,
        &auth,
        AuditAction::SsoProviderCreated,
        created.id,
        &setting.key,
        json!({ "is_enabled": setting.enabled }),
    )
    .await;
    let row = find_setting(&state, &setting.key)
        .await?
        .ok_or_else(|| setting_not_found(&setting.key))?;
    Ok((StatusCode::CREATED, Json(setting_document(&row))).into_response())
}

async fn update_setting(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let setting = parse_setting(&body_object(&body)?)?;
    apply_setting_update(&state, &auth, setting).await
}

/// `PATCH`/`PUT .../ldap/settings/<key>`: the body merged over the stored
/// document (the path names the setting).
async fn patch_setting(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(key): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let existing = find_setting(&state, &key)
        .await?
        .ok_or_else(|| setting_not_found(&key))?;
    let merged = merge_patch(
        setting_document(&existing),
        body_object(&body)?,
        "key",
        &key,
    );
    apply_setting_update(&state, &auth, parse_setting(&merged)?).await
}

async fn apply_setting_update(
    state: &SharedState,
    auth: &AuthExtension,
    setting: LdapSetting,
) -> AccessResult<Json<Value>> {
    check_outbound(&setting)?;
    let existing = find_setting(state, &setting.key)
        .await?
        .ok_or_else(|| setting_not_found(&setting.key))?;
    // An omitted manager DN or password keeps the stored one (write-only),
    // but a kept password never follows the setting to another server
    // (review 2026-12-06, finding 15): it is dropped below instead.
    let drop_password = setting.manager_password.is_none()
        && !same_server(&existing.server_url, &setting.server_url);
    AuthConfigService::update_ldap(
        &state.db,
        existing.id,
        UpdateLdapConfigRequest {
            name: None,
            server_url: Some(setting.server_url.clone()),
            bind_dn: setting.manager_dn.clone(),
            bind_password: setting.manager_password.clone(),
            user_base_dn: Some(setting.base_dn.clone()),
            user_filter: Some(setting.user_filter.clone()),
            group_base_dn: None,
            group_filter: None,
            email_attribute: setting.email_attribute.clone(),
            display_name_attribute: None,
            username_attribute: None,
            groups_attribute: None,
            admin_group_dn: None,
            use_starttls: None,
            insecure_skip_verify: None,
            ca_certificate: None,
            is_enabled: Some(setting.enabled),
            priority: None,
        },
    )
    .await?;
    if drop_password {
        arsenal_store::query(
            "UPDATE ldap_configs SET bind_password_encrypted = NULL WHERE id = $1",
        )
        .bind(existing.id)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    }
    store_doc(state, existing.id, &setting.doc).await?;
    audit(
        state,
        auth,
        AuditAction::SsoProviderUpdated,
        existing.id,
        &setting.key,
        json!({ "credential_replaced": setting.manager_password.is_some() }),
    )
    .await;
    let row = find_setting(state, &setting.key)
        .await?
        .ok_or_else(|| setting_not_found(&setting.key))?;
    Ok(Json(setting_document(&row)))
}

async fn delete_setting(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<StatusCode> {
    let row = find_setting(&state, &key)
        .await?
        .ok_or_else(|| setting_not_found(&key))?;
    AuthConfigService::delete_ldap(&state.db, row.id).await?;
    audit(
        &state,
        &auth,
        AuditAction::SsoProviderDeleted,
        row.id,
        &key,
        json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST .../ldap/settings/test`: an unreachable, refused or rejecting
/// server is a `400` with a generic message.
/// Whether two LDAP server URLs name the same scheme, host and port.
fn same_server(a: &str, b: &str) -> bool {
    let key = |u: &str| {
        let (scheme, _) = u.split_once("://")?;
        let (host, port) = AuthConfigService::parse_ldap_url(u).ok()?;
        Some((scheme.to_ascii_lowercase(), host.to_ascii_lowercase(), port))
    };
    matches!((key(a), key(b)), (Some(x), Some(y)) if x == y)
}

async fn test_setting(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let setting = parse_setting(&body_object(&body)?)?;
    // The test binds without StartTLS: over `ldap://` that would send the
    // manager password in clear (review 2026-12-06, finding 15).
    if setting.manager_password.is_some()
        && setting
            .server_url
            .to_ascii_lowercase()
            .starts_with("ldap://")
    {
        return Err(bad_request(
            "Refusing to test a manager bind over ldap://: the password would be sent in clear; use ldaps://",
        ));
    }
    let (host, port) = AuthConfigService::parse_ldap_url(&setting.server_url)?;
    let probe = AuthConfigService::probe_ldap_endpoint(&host, port).await?;
    if !probe.success {
        return Err(bad_request(format!(
            "LDAP connection test failed: {}",
            probe.message
        )));
    }
    let result = match (&setting.manager_dn, &setting.manager_password) {
        (Some(dn), Some(pw)) => {
            let svc = crate::services::ldap_service::LdapService::from_db_config(
                state.db.clone(),
                &setting.key,
                &setting.server_url,
                Some(dn),
                Some(pw),
                &setting.base_dn,
                &setting.user_filter,
                None,
                None,
                crate::services::ldap_env_bootstrap::DEFAULT_USERNAME_ATTRIBUTE,
                setting
                    .email_attribute
                    .as_deref()
                    .unwrap_or(crate::services::ldap_env_bootstrap::DEFAULT_EMAIL_ATTRIBUTE),
                crate::services::ldap_env_bootstrap::DEFAULT_DISPLAY_NAME_ATTRIBUTE,
                crate::services::ldap_env_bootstrap::DEFAULT_GROUPS_ATTRIBUTE,
                None,
                false,
                false,
                None,
            );
            AuthConfigService::bind_result_to_test_result(
                svc.verify_bind().await,
                probe.response_time_ms,
            )
        }
        _ => probe,
    };
    if !result.success {
        return Err(bad_request(format!(
            "LDAP connection test failed: {}",
            result.message
        )));
    }
    Ok(Json(json!({ "message": result.message })))
}

// ---------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------

/// A parsed LDAP group setting.
#[derive(Debug, Clone, PartialEq)]
pub struct LdapGroup {
    pub name: String,
    pub enabled_ldap: String,
    pub strategy: String,
    pub doc: Map<String, Value>,
}

/// Parse an LDAP group setting document.
pub fn parse_group(body: &Map<String, Value>) -> AccessResult<LdapGroup> {
    let name = opt_str(body, "name")?
        .map(str::trim)
        .ok_or_else(|| bad_request("'name' is required"))?;
    validate_name("Ldap group", name)?;
    let enabled_ldap = opt_str(body, "enabled_ldap")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad_request("'enabled_ldap' is required"))?;
    let strategy = opt_str(body, "strategy")?
        .unwrap_or("STATIC")
        .to_ascii_uppercase();
    if !STRATEGIES.contains(&strategy.as_str()) {
        return Err(bad_request(format!(
            "'strategy' must be one of {}",
            STRATEGIES.join(", ")
        )));
    }
    for field in [
        "group_base_dn",
        "group_name_attribute",
        "group_member_attribute",
        "filter",
        "description_attribute",
    ] {
        opt_str(body, field)?;
    }
    opt_bool(body, "sub_tree")?;
    Ok(LdapGroup {
        name: name.to_string(),
        enabled_ldap: enabled_ldap.to_string(),
        strategy,
        doc: body.clone(),
    })
}

#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct GroupRow {
    pub name: String,
    pub enabled_ldap: String,
    pub strategy: String,
    pub doc: Value,
}

/// The wire document of a stored LDAP group setting.
pub fn group_document(row: &GroupRow) -> Value {
    let mut doc = match &row.doc {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    doc.insert("name".into(), json!(row.name));
    doc.insert("enabled_ldap".into(), json!(row.enabled_ldap));
    doc.insert("strategy".into(), json!(row.strategy));
    Value::Object(doc)
}

/// The group-mapping strategy defaults (`GET .../ldap/groups/strategy`).
pub fn strategy_document() -> Value {
    json!({
        "groupKeyMember": "uniqueMember",
        "filter": "(objectClass=groupOfNames)",
        "groupNameAttribute": "cn",
        "description": "description",
        "strategies": STRATEGIES,
    })
}

macro_rules! group_select {
    () => {
        "SELECT name, enabled_ldap, strategy, doc FROM compat_ax_ldap_groups"
    };
}

async fn find_group(state: &SharedState, name: &str) -> AccessResult<Option<GroupRow>> {
    arsenal_store::query_as::<_, GroupRow>(concat!(group_select!(), " WHERE name = $1"))
        .bind(name)
        .fetch_optional(&state.db)
        .await
        .map_err(db_err)
}

async fn require_setting(state: &SharedState, key: &str) -> AccessResult<()> {
    match find_setting(state, key).await? {
        Some(_) => Ok(()),
        None => Err(bad_request(format!("Ldap setting not found. key: {key}"))),
    }
}

pub(crate) async fn list_groups(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let rows = arsenal_store::query_as::<_, GroupRow>(concat!(group_select!(), " ORDER BY name"))
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?;
    Ok(Json(Value::Array(
        rows.iter().map(group_document).collect(),
    )))
}

pub(crate) async fn get_group(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    let row = find_group(&state, &name)
        .await?
        .ok_or_else(|| group_not_found(&name))?;
    Ok(Json(group_document(&row)))
}

pub(crate) async fn strategy(CompatAdmin(_): CompatAdmin) -> Json<Value> {
    Json(strategy_document())
}

async fn create_group(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    body: Bytes,
) -> AccessResult<Response> {
    let group = parse_group(&body_object(&body)?)?;
    require_setting(&state, &group.enabled_ldap).await?;
    let row = arsenal_store::query_as::<_, GroupRow>(
        "INSERT INTO compat_ax_ldap_groups (name, enabled_ldap, strategy, doc) \
         VALUES ($1, $2, $3, $4) RETURNING name, enabled_ldap, strategy, doc",
    )
    .bind(&group.name)
    .bind(&group.enabled_ldap)
    .bind(&group.strategy)
    .bind(Value::Object(group.doc.clone()))
    .fetch_one(&state.db)
    .await
    .map_err(|e| match e {
        arsenal_store::Error::Database(d) if d.is_unique_violation() => AccessError::new(
            StatusCode::CONFLICT,
            format!("Ldap group already exists. name: {}", group.name),
        ),
        arsenal_store::Error::Database(d) if d.is_foreign_key_violation() => bad_request(format!(
            "Ldap setting not found. key: {}",
            group.enabled_ldap
        )),
        e => db_err(e),
    })?;
    Ok((StatusCode::CREATED, Json(group_document(&row))).into_response())
}

async fn update_group(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    apply_group_update(&state, parse_group(&body_object(&body)?)?).await
}

/// `PATCH`/`PUT .../ldap/groups/<name>`: the body merged over the stored one.
async fn patch_group(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> AccessResult<Json<Value>> {
    let existing = find_group(&state, &name)
        .await?
        .ok_or_else(|| group_not_found(&name))?;
    let merged = merge_patch(
        group_document(&existing),
        body_object(&body)?,
        "name",
        &name,
    );
    apply_group_update(&state, parse_group(&merged)?).await
}

async fn apply_group_update(state: &SharedState, group: LdapGroup) -> AccessResult<Json<Value>> {
    require_setting(state, &group.enabled_ldap).await?;
    let row = arsenal_store::query_as::<_, GroupRow>(
        "UPDATE compat_ax_ldap_groups SET enabled_ldap = $2, strategy = $3, doc = $4 \
         WHERE name = $1 RETURNING name, enabled_ldap, strategy, doc",
    )
    .bind(&group.name)
    .bind(&group.enabled_ldap)
    .bind(&group.strategy)
    .bind(Value::Object(group.doc.clone()))
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?
    .ok_or_else(|| group_not_found(&group.name))?;
    Ok(Json(group_document(&row)))
}

async fn delete_group(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<StatusCode> {
    let done = arsenal_store::query("DELETE FROM compat_ax_ldap_groups WHERE name = $1")
        .bind(&name)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    if done.rows_affected() == 0 {
        return Err(group_not_found(&name));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            SETTINGS_ENDPOINT,
            get(list_settings).post(create_setting).put(update_setting),
        )
        .route(
            "/access/api/v1/ldap/settings/",
            post(create_setting).put(update_setting),
        )
        .route(SETTINGS_TEST_ENDPOINT, post(test_setting))
        .route(
            "/access/api/v1/ldap/settings/{key}",
            get(get_setting)
                .patch(patch_setting)
                .put(patch_setting)
                .delete(delete_setting),
        )
        .route(
            GROUPS_ENDPOINT,
            get(list_groups).post(create_group).put(update_group),
        )
        .route(
            "/access/api/v1/ldap/groups/",
            post(create_group).put(update_group),
        )
        .route(GROUPS_STRATEGY_ENDPOINT, get(strategy))
        .route(
            "/access/api/v1/ldap/groups/{name}",
            get(get_group)
                .patch(patch_group)
                .put(patch_group)
                .delete(delete_group),
        )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn setting_body() -> Map<String, Value> {
        obj(json!({
            "key": "corp", "enabled": false,
            "ldap_url": "ldap://ldap.example.com:389/dc=example,dc=com",
            "user_dn_pattern": "uid={0},ou=people", "auto_create_user": true,
            "email_attribute": "mail",
            "search": {"search_filter": "uid={0}", "search_base": "", "search_sub_tree": true,
                       "manager_dn": "cn=admin", "manager_password": "s3cret"}
        }))
    }

    #[test]
    fn same_server_compares_scheme_host_and_port() {
        assert!(same_server("ldap://H:389", "ldap://h:389"));
        assert!(same_server("ldap://h", "ldap://h:389"));
        assert!(!same_server("ldap://h:389", "ldap://h2:389"));
        assert!(!same_server("ldap://h:389", "ldaps://h:389"));
        assert!(!same_server("ldap://h:389", "ldap://h:1389"));
    }

    #[test]
    fn ldap_url_splits_into_server_and_base_dn() {
        assert_eq!(
            split_ldap_url("ldap://h:389/dc=a,dc=b").unwrap(),
            ("ldap://h:389".to_string(), "dc=a,dc=b".to_string())
        );
        assert_eq!(
            split_ldap_url("ldaps://h").unwrap(),
            ("ldaps://h".to_string(), String::new())
        );
        for bad in ["http://h/dc=a", "ldap:///dc=a", "ldap://u@h", "h:389"] {
            assert_eq!(
                split_ldap_url(bad).unwrap_err().status,
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }
    }

    #[test]
    fn setting_parse_maps_the_native_fields_and_drops_the_password() {
        let s = parse_setting(&setting_body()).unwrap();
        assert_eq!(s.key, "corp");
        assert!(!s.enabled);
        assert_eq!(s.server_url, "ldap://ldap.example.com:389");
        assert_eq!(s.base_dn, "dc=example,dc=com");
        assert_eq!(s.user_filter, "uid={0}");
        assert_eq!(s.manager_dn.as_deref(), Some("cn=admin"));
        assert_eq!(s.manager_password.as_deref(), Some("s3cret"));
        assert!(!Value::Object(s.doc.clone()).to_string().contains("s3cret"));
        assert_eq!(s.doc["user_dn_pattern"], json!("uid={0},ou=people"));
    }

    #[test]
    fn setting_parse_requires_key_and_url() {
        let mut b = setting_body();
        b.remove("key");
        assert_eq!(
            parse_setting(&b).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        let mut b = setting_body();
        b.remove("ldap_url");
        assert_eq!(
            parse_setting(&b).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        let mut b = setting_body();
        b.insert("search".into(), json!("x"));
        assert_eq!(
            parse_setting(&b).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn setting_defaults() {
        let s = parse_setting(&obj(json!({"key": "k", "ldap_url": "ldap://h"}))).unwrap();
        assert!(s.enabled);
        assert_eq!(s.user_filter, DEFAULT_USER_FILTER);
        assert!(s.manager_dn.is_none() && s.manager_password.is_none());
    }

    #[test]
    fn an_enabled_setting_gets_the_outbound_check_a_disabled_one_does_not() {
        let mut s =
            parse_setting(&obj(json!({"key": "k", "ldap_url": "ldap://127.0.0.1:1"}))).unwrap();
        assert_eq!(
            check_outbound(&s).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        s.enabled = false;
        assert!(check_outbound(&s).is_ok());
    }

    #[test]
    fn setting_document_never_answers_the_password() {
        let mut doc = setting_body();
        if let Some(Value::Object(s)) = doc.get_mut("search") {
            s.insert("manager_password".into(), json!("leaked"));
        }
        let row = SettingRow {
            id: Uuid::nil(),
            name: "corp".into(),
            server_url: "ldap://h:389".into(),
            user_base_dn: "dc=a".into(),
            user_filter: "uid={0}".into(),
            email_attribute: "mail".into(),
            bind_dn: Some("cn=admin".into()),
            is_enabled: true,
            doc: Some(Value::Object(doc)),
        };
        let d = setting_document(&row);
        assert!(!d.to_string().contains("leaked"));
        assert_eq!(d["key"], json!("corp"));
        assert_eq!(d["enabled"], json!(true));
        assert_eq!(d["ldap_url"], json!("ldap://h:389/dc=a"));
        assert_eq!(d["search"]["manager_dn"], json!("cn=admin"));
        assert_eq!(d["search"]["search_filter"], json!("uid={0}"));
        assert_eq!(d["user_dn_pattern"], json!("uid={0},ou=people"));
    }

    #[test]
    fn setting_document_without_extras() {
        let row = SettingRow {
            id: Uuid::nil(),
            name: "native".into(),
            server_url: "ldaps://h".into(),
            user_base_dn: String::new(),
            user_filter: "(uid={0})".into(),
            email_attribute: "mail".into(),
            bind_dn: None,
            is_enabled: false,
            doc: None,
        };
        let d = setting_document(&row);
        assert_eq!(d["ldap_url"], json!("ldaps://h"));
        assert!(d["search"].get("manager_dn").is_none());
    }

    #[test]
    fn strip_secrets_removes_test_and_manager_passwords() {
        let mut b = setting_body();
        b.insert("test_password".into(), json!("tp"));
        let s = Value::Object(strip_secrets(&b)).to_string();
        assert!(!s.contains("s3cret") && !s.contains("\"tp\""));
    }

    #[test]
    fn group_parse_validates_strategy_and_required_fields() {
        let g = parse_group(&obj(
            json!({"name": "g", "enabled_ldap": "corp", "strategy": "dynamic"}),
        ))
        .unwrap();
        assert_eq!(g.strategy, "DYNAMIC");
        let g = parse_group(&obj(json!({"name": "g", "enabled_ldap": "corp"}))).unwrap();
        assert_eq!(g.strategy, "STATIC");
        for bad in [
            json!({"enabled_ldap": "corp"}),
            json!({"name": "g"}),
            json!({"name": "g", "enabled_ldap": "corp", "strategy": "FLAT"}),
            json!({"name": "g", "enabled_ldap": "corp", "sub_tree": "yes"}),
        ] {
            assert_eq!(
                parse_group(&obj(bad.clone())).unwrap_err().status,
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }
    }

    #[test]
    fn group_document_overlays_the_columns() {
        let row = GroupRow {
            name: "g".into(),
            enabled_ldap: "corp".into(),
            strategy: "STATIC".into(),
            doc: json!({"name": "old", "group_base_dn": "ou=groups"}),
        };
        let d = group_document(&row);
        assert_eq!(d["name"], json!("g"));
        assert_eq!(d["enabled_ldap"], json!("corp"));
        assert_eq!(d["group_base_dn"], json!("ou=groups"));
    }

    #[test]
    fn strategy_document_has_the_spec_fields() {
        let d = strategy_document();
        for f in [
            "groupKeyMember",
            "filter",
            "groupNameAttribute",
            "description",
        ] {
            assert!(d.get(f).is_some(), "{f}");
        }
    }

    #[test]
    fn routes_are_under_the_access_v1_ldap_prefix() {
        for p in [
            SETTINGS_ENDPOINT,
            SETTINGS_TEST_ENDPOINT,
            GROUPS_ENDPOINT,
            GROUPS_STRATEGY_ENDPOINT,
        ] {
            assert!(p.starts_with("/access/api/v1/ldap/"), "{p}");
        }
    }

    #[test]
    fn merge_patch_overlays_fields_and_nested_search_and_pins_the_id() {
        let base = json!({"key": "k", "enabled": false, "email_attribute": "mail",
            "search": {"search_filter": "(uid={0})", "search_sub_tree": true}});
        let patch = obj(json!({"key": "other", "email_attribute": "email",
            "search": {"search_base": "ou=people"}}));
        let m = merge_patch(base, patch, "key", "k");
        assert_eq!(m["key"], json!("k"));
        assert_eq!(m["enabled"], json!(false));
        assert_eq!(m["email_attribute"], json!("email"));
        assert_eq!(
            m["search"],
            json!({"search_filter": "(uid={0})", "search_sub_tree": true, "search_base": "ou=people"})
        );
        // a scalar replaces an object and a non-object base starts empty
        let m = merge_patch(json!(null), obj(json!({"search": 1})), "name", "g");
        assert_eq!(Value::Object(m), json!({"search": 1, "name": "g"}));
    }

    #[test]
    fn a_patched_setting_still_parses_and_keeps_the_stored_url() {
        let stored = setting_document(&SettingRow {
            id: Uuid::nil(),
            name: "k".into(),
            server_url: "ldap://ldap.example.com:389".into(),
            user_base_dn: "dc=example,dc=com".into(),
            user_filter: "(uid={0})".into(),
            email_attribute: "mail".into(),
            bind_dn: None,
            is_enabled: false,
            doc: Some(json!({"user_dn_pattern": "uid={0},ou=people"})),
        });
        let merged = merge_patch(stored, obj(json!({"email_attribute": "email"})), "key", "k");
        let s = parse_setting(&merged).unwrap();
        assert_eq!(s.server_url, "ldap://ldap.example.com:389");
        assert_eq!(s.base_dn, "dc=example,dc=com");
        assert_eq!(s.email_attribute.as_deref(), Some("email"));
        assert!(!s.enabled);
        assert_eq!(s.doc["user_dn_pattern"], json!("uid={0},ou=people"));
    }

    #[test]
    fn the_router_builds_with_the_provider_routes() {
        // axum panics at build time on overlapping or malformed routes
        let _ = routes();
    }

    #[test]
    fn a_blank_submitted_filter_is_not_answered_as_the_native_default() {
        let mut row = SettingRow {
            id: Uuid::nil(),
            name: "k".into(),
            server_url: "ldap://h".into(),
            user_base_dn: String::new(),
            user_filter: DEFAULT_USER_FILTER.into(),
            email_attribute: "mail".into(),
            bind_dn: None,
            is_enabled: false,
            doc: Some(json!({"search": {"search_filter": "", "search_sub_tree": true}})),
        };
        assert_eq!(setting_document(&row)["search"]["search_filter"], json!(""));
        row.doc = Some(json!({"search": {"search_sub_tree": true}}));
        assert!(setting_document(&row)["search"]
            .get("search_filter")
            .is_none());
        // a filter set natively later is answered
        row.user_filter = "(cn={0})".into();
        assert_eq!(
            setting_document(&row)["search"]["search_filter"],
            json!("(cn={0})")
        );
    }
}
