//! `/v1/security/ldap/...` (REQ-NEXUS-SECURITY-035..039): LDAP servers.
//!
//! A Nexus LDAP server is a native `ldap_configs` row, so the fork's own LDAP
//! login and directory reconcile use it: URL, bind account, encrypted bind
//! password, user base DN, a user filter built from the object class, id
//! attribute and extra filter, and the attribute names. Migration 645
//! (`nexus_ldap_config`, keyed by the native id) keeps the server object as
//! the client sent it (never the password) and its position in the Nexus
//! order. A native row without one (created through the native API or the
//! `LDAP_*` bootstrap) is adopted on the next read: its Nexus object is
//! derived from the native columns and appended to the order.
//!
//! The native `priority` follows the Nexus order, so both try servers in the
//! same sequence.

use std::time::Duration;

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Extension, Json, Router,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::{NexusError, NexusResult, ValidationEntry};
use crate::compat::nexus::json::{self as nexus_json, NexusEnum};
use crate::nexus_enum;
use crate::services::auth_config_service::{encryption_key, AuthConfigService};
use crate::services::encryption::encrypt_credentials;

pub const LDAP: &str = "/service/rest/v1/security/ldap";
pub const LDAP_NAME: &str = "/service/rest/v1/security/ldap/{name}";
pub const CHANGE_ORDER: &str = "/service/rest/v1/security/ldap/change-order";
pub const CACHE: &str = "/service/rest/v1/security/ldap/cache";
pub const TEMPLATES: &str = "/service/rest/v1/security/ldap/templates";
pub const VERIFY_CONNECTION: &str = "/service/rest/v1/security/ldap/verify-connection";
pub const VERIFY_USER_MAPPING: &str = "/service/rest/v1/security/ldap/verify-user-mapping";
pub const VERIFY_LOGIN: &str = "/service/rest/v1/security/ldap/verify-login";

/// Upper bound on one verification, whatever the server's own timeout says.
const VERIFY_CAP: Duration = Duration::from_secs(30);

/// Users a mapping check lists at most.
const MAPPING_LIMIT: usize = 20;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(LDAP, get(list).post(create))
        .route(LDAP_NAME, get(read).put(update).delete(remove))
        .route(CHANGE_ORDER, post(change_order))
        .route(CACHE, delete(clear_cache))
        .route(TEMPLATES, get(templates))
        .route(VERIFY_CONNECTION, post(verify_connection))
        .route(VERIFY_USER_MAPPING, post(verify_user_mapping))
        .route(VERIFY_LOGIN, post(verify_login))
}

nexus_enum! {
    pub enum LdapProtocol: "com.sonatype.nexus.ldap.model.LdapProtocol" {
        Ldaps = "LDAPS",
        Ldap = "LDAP",
    }
}

nexus_enum! {
    pub enum AuthScheme: "com.sonatype.nexus.ldap.model.LdapAuthScheme" {
        None = "NONE",
        Simple = "SIMPLE",
        DigestMd5 = "DIGEST_MD5",
        CramMd5 = "CRAM_MD5",
    }
}

nexus_enum! {
    pub enum GroupType: "com.sonatype.nexus.ldap.model.LdapGroupType" {
        Static = "STATIC",
        Dynamic = "DYNAMIC",
    }
}

// ------------------------------------------------------------------ models

/// A server object as a request carries it (create, update, verify).
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerXo {
    id: Option<String>,
    name: Option<String>,
    protocol: Option<LdapProtocol>,
    use_trust_store: Option<bool>,
    host: Option<String>,
    port: Option<i32>,
    search_base: Option<String>,
    auth_scheme: Option<AuthScheme>,
    auth_realm: Option<String>,
    auth_username: Option<String>,
    auth_password: Option<String>,
    connection_timeout_seconds: Option<i32>,
    connection_retry_delay_seconds: Option<i32>,
    max_incidents_count: Option<i32>,
    user_base_dn: Option<String>,
    user_subtree: Option<bool>,
    user_object_class: Option<String>,
    user_ldap_filter: Option<String>,
    user_id_attribute: Option<String>,
    user_real_name_attribute: Option<String>,
    user_email_address_attribute: Option<String>,
    user_password_attribute: Option<String>,
    ldap_groups_as_roles: Option<bool>,
    group_type: Option<GroupType>,
    group_base_dn: Option<String>,
    group_subtree: Option<bool>,
    group_object_class: Option<String>,
    group_id_attribute: Option<String>,
    group_member_attribute: Option<String>,
    group_member_format: Option<String>,
    user_member_of_attribute: Option<String>,
}

/// The stored server object (everything but id, name, order and password).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stored {
    protocol: String,
    use_trust_store: bool,
    host: String,
    port: i32,
    search_base: String,
    auth_scheme: String,
    auth_realm: Option<String>,
    auth_username: Option<String>,
    connection_timeout_seconds: i32,
    connection_retry_delay_seconds: i32,
    max_incidents_count: i32,
    user_base_dn: Option<String>,
    user_subtree: bool,
    user_object_class: String,
    user_ldap_filter: Option<String>,
    user_id_attribute: String,
    user_real_name_attribute: String,
    user_email_address_attribute: String,
    user_password_attribute: Option<String>,
    ldap_groups_as_roles: bool,
    group_type: Option<String>,
    group_base_dn: Option<String>,
    group_subtree: bool,
    group_object_class: Option<String>,
    group_id_attribute: Option<String>,
    group_member_attribute: Option<String>,
    group_member_format: Option<String>,
    user_member_of_attribute: Option<String>,
}

/// The response object: 31 fields in Nexus's order. `authPassword` is
/// never sent (clients read it as null).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ServerOut<'a> {
    name: &'a str,
    protocol: &'a str,
    use_trust_store: bool,
    host: &'a str,
    port: i32,
    search_base: &'a str,
    auth_scheme: &'a str,
    auth_realm: Option<&'a str>,
    auth_username: Option<&'a str>,
    connection_timeout_seconds: i32,
    connection_retry_delay_seconds: i32,
    max_incidents_count: i32,
    user_base_dn: Option<&'a str>,
    user_subtree: bool,
    user_object_class: &'a str,
    user_ldap_filter: Option<&'a str>,
    user_id_attribute: &'a str,
    user_real_name_attribute: &'a str,
    user_email_address_attribute: &'a str,
    user_password_attribute: Option<&'a str>,
    ldap_groups_as_roles: bool,
    group_type: Option<&'a str>,
    group_base_dn: Option<&'a str>,
    group_subtree: bool,
    group_object_class: Option<&'a str>,
    group_id_attribute: Option<&'a str>,
    group_member_attribute: Option<&'a str>,
    group_member_format: Option<&'a str>,
    user_member_of_attribute: Option<&'a str>,
    id: String,
    order: Option<usize>,
}

/// A server as loaded: native id and name, the stored object, its position.
#[derive(Debug, Clone)]
struct Server {
    id: Uuid,
    name: String,
    stored: Stored,
}

impl Server {
    fn render(&self, order: Option<usize>) -> ServerOut<'_> {
        let s = &self.stored;
        ServerOut {
            name: &self.name,
            protocol: &s.protocol,
            use_trust_store: s.use_trust_store,
            host: &s.host,
            port: s.port,
            search_base: &s.search_base,
            auth_scheme: &s.auth_scheme,
            auth_realm: s.auth_realm.as_deref(),
            auth_username: s.auth_username.as_deref(),
            connection_timeout_seconds: s.connection_timeout_seconds,
            connection_retry_delay_seconds: s.connection_retry_delay_seconds,
            max_incidents_count: s.max_incidents_count,
            user_base_dn: s.user_base_dn.as_deref(),
            user_subtree: s.user_subtree,
            user_object_class: &s.user_object_class,
            user_ldap_filter: s.user_ldap_filter.as_deref(),
            user_id_attribute: &s.user_id_attribute,
            user_real_name_attribute: &s.user_real_name_attribute,
            user_email_address_attribute: &s.user_email_address_attribute,
            user_password_attribute: s.user_password_attribute.as_deref(),
            ldap_groups_as_roles: s.ldap_groups_as_roles,
            group_type: s.group_type.as_deref(),
            group_base_dn: s.group_base_dn.as_deref(),
            group_subtree: s.group_subtree,
            group_object_class: s.group_object_class.as_deref(),
            group_id_attribute: s.group_id_attribute.as_deref(),
            group_member_attribute: s.group_member_attribute.as_deref(),
            group_member_format: s.group_member_format.as_deref(),
            user_member_of_attribute: s.user_member_of_attribute.as_deref(),
            id: self.id.to_string(),
            order,
        }
    }
}

// -------------------------------------------------------------- validation

/// Bean validation of a server object: the required fields under
/// `prefix`, and (unless `stored_password`) the class-level credential rule
/// of an authenticating scheme under `class`.
fn violations(
    xo: &ServerXo,
    prefix: &str,
    class: &str,
    stored_password: bool,
) -> Vec<ValidationEntry> {
    let mut out = Vec::new();
    let mut add = |field: &str, msg: &str| {
        out.push(ValidationEntry::new(format!("{prefix}.{field}"), msg));
    };
    let empty = |v: &Option<String>| v.as_deref().is_none_or(str::is_empty);
    for (field, value) in [
        ("name", &xo.name),
        ("host", &xo.host),
        ("searchBase", &xo.search_base),
        ("userObjectClass", &xo.user_object_class),
        ("userIdAttribute", &xo.user_id_attribute),
        ("userRealNameAttribute", &xo.user_real_name_attribute),
        (
            "userEmailAddressAttribute",
            &xo.user_email_address_attribute,
        ),
    ] {
        if empty(value) {
            add(field, "must not be empty");
        }
    }
    for (field, missing) in [
        ("protocol", xo.protocol.is_none()),
        ("port", xo.port.is_none()),
        ("authScheme", xo.auth_scheme.is_none()),
        (
            "connectionTimeoutSeconds",
            xo.connection_timeout_seconds.is_none(),
        ),
        (
            "connectionRetryDelaySeconds",
            xo.connection_retry_delay_seconds.is_none(),
        ),
        ("maxIncidentsCount", xo.max_incidents_count.is_none()),
    ] {
        if missing {
            add(field, "must not be null");
        }
    }
    if matches!(xo.auth_scheme, Some(s) if s != AuthScheme::None) {
        if empty(&xo.auth_username) {
            out.push(ValidationEntry::new(
                format!("{class}.authUsername"),
                "must not be empty",
            ));
        }
        if xo.auth_password.is_none() && !stored_password {
            out.push(ValidationEntry::new(
                format!("{class}.authPassword"),
                "must not be null",
            ));
        }
    }
    out
}

fn check(entries: Vec<ValidationEntry>) -> NexusResult<()> {
    if entries.is_empty() {
        Ok(())
    } else {
        Err(NexusError::validation_entries(entries))
    }
}

/// The stored object of a validated request.
fn to_stored(xo: &ServerXo) -> Stored {
    let scheme = xo.auth_scheme.unwrap_or(AuthScheme::None);
    Stored {
        protocol: xo
            .protocol
            .unwrap_or(LdapProtocol::Ldap)
            .as_constant()
            .into(),
        use_trust_store: xo.use_trust_store.unwrap_or(false),
        host: xo.host.clone().unwrap_or_default(),
        port: xo.port.unwrap_or_default(),
        search_base: xo.search_base.clone().unwrap_or_default(),
        auth_scheme: scheme.as_constant().into(),
        auth_realm: xo.auth_realm.clone(),
        auth_username: xo.auth_username.clone(),
        connection_timeout_seconds: xo.connection_timeout_seconds.unwrap_or_default(),
        connection_retry_delay_seconds: xo.connection_retry_delay_seconds.unwrap_or_default(),
        max_incidents_count: xo.max_incidents_count.unwrap_or_default(),
        user_base_dn: xo.user_base_dn.clone(),
        user_subtree: xo.user_subtree.unwrap_or(false),
        user_object_class: xo.user_object_class.clone().unwrap_or_default(),
        user_ldap_filter: xo.user_ldap_filter.clone(),
        user_id_attribute: xo.user_id_attribute.clone().unwrap_or_default(),
        user_real_name_attribute: xo.user_real_name_attribute.clone().unwrap_or_default(),
        user_email_address_attribute: xo.user_email_address_attribute.clone().unwrap_or_default(),
        user_password_attribute: xo.user_password_attribute.clone(),
        ldap_groups_as_roles: xo.ldap_groups_as_roles.unwrap_or(false),
        group_type: xo.group_type.map(|g| g.as_constant().into()),
        group_base_dn: xo.group_base_dn.clone(),
        group_subtree: xo.group_subtree.unwrap_or(false),
        group_object_class: xo.group_object_class.clone(),
        group_id_attribute: xo.group_id_attribute.clone(),
        group_member_attribute: xo.group_member_attribute.clone(),
        group_member_format: xo.group_member_format.clone(),
        user_member_of_attribute: xo.user_member_of_attribute.clone(),
    }
}

// ---------------------------------------------------------- native mapping

/// The native `ldap_configs` columns a Nexus server object maps onto.
#[derive(Debug, PartialEq, Eq)]
struct NativeCols {
    server_url: String,
    bind_dn: Option<String>,
    user_base_dn: String,
    user_filter: String,
    group_base_dn: Option<String>,
    email_attribute: String,
    display_name_attribute: String,
    username_attribute: String,
    groups_attribute: String,
}

/// `rel,base`, or whichever of the two is non-empty.
fn join_dn(rel: Option<&str>, base: &str) -> String {
    match rel.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) if base.is_empty() => r.to_string(),
        Some(r) => format!("{r},{base}"),
        None => base.to_string(),
    }
}

fn url_of(s: &Stored) -> String {
    let scheme = if s.protocol == "LDAPS" {
        "ldaps"
    } else {
        "ldap"
    };
    let host = if s.host.contains(':') && !s.host.starts_with('[') {
        format!("[{}]", s.host)
    } else {
        s.host.clone()
    };
    format!("{scheme}://{host}:{}", s.port)
}

/// The native user filter: object class, `<id attribute>={0}` and the
/// server's extra filter (with or without its parentheses).
fn user_filter(s: &Stored) -> String {
    let extra = s
        .user_ldap_filter
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(|f| {
            if f.starts_with('(') {
                f.to_string()
            } else {
                format!("({f})")
            }
        })
        .unwrap_or_default();
    format!(
        "(&(objectClass={})({}={{0}}){extra})",
        s.user_object_class, s.user_id_attribute
    )
}

fn native_cols(s: &Stored) -> NativeCols {
    let static_groups = s.ldap_groups_as_roles && s.group_type.as_deref() == Some("STATIC");
    NativeCols {
        server_url: url_of(s),
        bind_dn: (s.auth_scheme != "NONE")
            .then(|| s.auth_username.clone())
            .flatten()
            .filter(|d| !d.is_empty()),
        user_base_dn: join_dn(s.user_base_dn.as_deref(), &s.search_base),
        user_filter: user_filter(s),
        group_base_dn: static_groups.then(|| join_dn(s.group_base_dn.as_deref(), &s.search_base)),
        email_attribute: s.user_email_address_attribute.clone(),
        display_name_attribute: s.user_real_name_attribute.clone(),
        username_attribute: s.user_id_attribute.clone(),
        groups_attribute: s
            .user_member_of_attribute
            .clone()
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "memberOf".into()),
    }
}

/// `(protocol, host, port)` of a native server URL.
fn parse_url(url: &str) -> (&'static str, String, i32) {
    let (protocol, rest, default_port) = match url.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("ldaps") => ("LDAPS", r, 636),
        Some((_, r)) => ("LDAP", r, 389),
        None => ("LDAP", url, 389),
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, tail) = bracketed.split_once(']').unwrap_or((bracketed, ""));
        (
            h.to_string(),
            tail.strip_prefix(':').and_then(|p| p.parse().ok()),
        )
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().ok()),
            None => (authority.to_string(), None),
        }
    };
    (protocol, host, port.unwrap_or(default_port))
}

/// The Nexus object of a native row that has none yet.
#[allow(clippy::too_many_arguments)]
fn adopt(
    server_url: &str,
    bind_dn: Option<String>,
    user_base_dn: &str,
    user_filter: &str,
    group_base_dn: Option<String>,
    email: &str,
    display: &str,
    username: &str,
    groups: &str,
) -> Stored {
    let (protocol, host, port) = parse_url(server_url);
    let has_bind = bind_dn.as_deref().is_some_and(|d| !d.is_empty());
    Stored {
        protocol: protocol.into(),
        host,
        port,
        search_base: user_base_dn.into(),
        auth_scheme: if has_bind { "SIMPLE" } else { "NONE" }.into(),
        auth_username: bind_dn.filter(|_| has_bind),
        connection_timeout_seconds: 30,
        connection_retry_delay_seconds: 300,
        max_incidents_count: 3,
        user_subtree: true,
        user_object_class: "inetOrgPerson".into(),
        user_ldap_filter: Some(user_filter.to_string()).filter(|f| !f.is_empty()),
        user_id_attribute: username.into(),
        user_real_name_attribute: display.into(),
        user_email_address_attribute: email.into(),
        ldap_groups_as_roles: true,
        group_type: Some(
            if group_base_dn.is_some() {
                "STATIC"
            } else {
                "DYNAMIC"
            }
            .into(),
        ),
        group_base_dn,
        user_member_of_attribute: Some(groups.into()),
        ..Stored::default()
    }
}

// --------------------------------------------------------------------- DB

fn db_err(err: impl std::fmt::Display) -> NexusError {
    NexusError::server_text(err.to_string())
}

fn not_found(name: &str) -> NexusError {
    NexusError::star(
        StatusCode::NOT_FOUND,
        format!("LDAP server named '{name}' was not found"),
    )
}

fn duplicate() -> NexusError {
    NexusError::star(StatusCode::BAD_REQUEST, "Duplicate key")
}

fn is_unique_violation(err: &arsenal_store::Error) -> bool {
    matches!(err, arsenal_store::Error::Database(d) if d.code().as_deref() == Some("23505"))
}

type NativeRow = (
    Uuid,
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    String,
);

/// Every server in Nexus order, adopting native rows that have no Nexus
/// object yet (appended in native priority order).
async fn load_all(db: &StorePool) -> Result<Vec<Server>, arsenal_store::Error> {
    let orphans: Vec<NativeRow> = arsenal_store::query_as(
        "SELECT c.id, c.name, c.server_url, c.bind_dn, c.user_base_dn, c.user_filter, \
                c.group_base_dn, c.email_attribute, c.display_name_attribute, \
                c.username_attribute, c.groups_attribute \
         FROM ldap_configs c LEFT JOIN nexus_ldap_config n ON n.ldap_id = c.id \
         WHERE n.ldap_id IS NULL ORDER BY c.priority, c.name",
    )
    .fetch_all(db)
    .await?;
    for (id, _, url, bind, base, filter, gbase, email, display, user, groups) in orphans {
        let stored = adopt(
            &url, bind, &base, &filter, gbase, &email, &display, &user, &groups,
        );
        arsenal_store::query(
            "INSERT INTO nexus_ldap_config (ldap_id, position, config) \
             SELECT $1, COALESCE(MAX(position), 0) + 1, $2 FROM nexus_ldap_config \
             ON CONFLICT (ldap_id) DO NOTHING",
        )
        .bind(id)
        .bind(serde_json::to_value(&stored).unwrap_or_default())
        .execute(db)
        .await?;
    }
    let rows: Vec<(Uuid, String, serde_json::Value)> = arsenal_store::query_as(
        "SELECT c.id, c.name, n.config FROM ldap_configs c \
         JOIN nexus_ldap_config n ON n.ldap_id = c.id ORDER BY n.position, c.name",
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, config)| Server {
            id,
            name,
            stored: serde_json::from_value(config).unwrap_or_default(),
        })
        .collect())
}

async fn find(db: &StorePool, name: &str) -> NexusResult<Server> {
    load_all(db)
        .await
        .map_err(db_err)?
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| not_found(name))
}

fn encrypted(password: &str) -> String {
    hex::encode(encrypt_credentials(password, &encryption_key()))
}

async fn insert(db: &StorePool, name: &str, xo: &ServerXo) -> NexusResult<()> {
    let stored = to_stored(xo);
    let cols = native_cols(&stored);
    let password = xo
        .auth_password
        .as_deref()
        .filter(|_| cols.bind_dn.is_some())
        .map(encrypted);
    let mut tx = db.begin().await.map_err(db_err)?;
    let position: i32 =
        arsenal_store::query_scalar("SELECT COALESCE(MAX(position), 0) + 1 FROM nexus_ldap_config")
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
    let id = Uuid::new_v4();
    arsenal_store::query(
        "INSERT INTO ldap_configs (id, name, server_url, bind_dn, bind_password_encrypted, \
            user_base_dn, user_filter, group_base_dn, email_attribute, display_name_attribute, \
            username_attribute, groups_attribute, is_enabled, priority) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, true, $13)",
    )
    .bind(id)
    .bind(name)
    .bind(&cols.server_url)
    .bind(&cols.bind_dn)
    .bind(&password)
    .bind(&cols.user_base_dn)
    .bind(&cols.user_filter)
    .bind(&cols.group_base_dn)
    .bind(&cols.email_attribute)
    .bind(&cols.display_name_attribute)
    .bind(&cols.username_attribute)
    .bind(&cols.groups_attribute)
    .bind(position)
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        if is_unique_violation(&e) {
            duplicate()
        } else {
            db_err(e)
        }
    })?;
    arsenal_store::query(
        "INSERT INTO nexus_ldap_config (ldap_id, position, config) VALUES ($1, $2, $3)",
    )
    .bind(id)
    .bind(position)
    .bind(serde_json::to_value(&stored).map_err(db_err)?)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)
}

/// Rewrites a server (name included). A missing password keeps the stored
/// one; a scheme without credentials clears it.
async fn rewrite(db: &StorePool, id: Uuid, name: &str, xo: &ServerXo) -> NexusResult<()> {
    let stored = to_stored(xo);
    let cols = native_cols(&stored);
    let password = xo.auth_password.as_deref().map(encrypted);
    let mut tx = db.begin().await.map_err(db_err)?;
    arsenal_store::query(
        "UPDATE ldap_configs SET name = $2, server_url = $3, bind_dn = $4, \
            bind_password_encrypted = CASE WHEN $4::text IS NULL THEN NULL \
                ELSE COALESCE($5, bind_password_encrypted) END, \
            user_base_dn = $6, user_filter = $7, group_base_dn = $8, email_attribute = $9, \
            display_name_attribute = $10, username_attribute = $11, groups_attribute = $12, \
            updated_at = NOW() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(name)
    .bind(&cols.server_url)
    .bind(&cols.bind_dn)
    .bind(&password)
    .bind(&cols.user_base_dn)
    .bind(&cols.user_filter)
    .bind(&cols.group_base_dn)
    .bind(&cols.email_attribute)
    .bind(&cols.display_name_attribute)
    .bind(&cols.username_attribute)
    .bind(&cols.groups_attribute)
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        if is_unique_violation(&e) {
            duplicate()
        } else {
            db_err(e)
        }
    })?;
    arsenal_store::query(
        "UPDATE nexus_ldap_config SET config = $2, updated_at = NOW() WHERE ldap_id = $1",
    )
    .bind(id)
    .bind(serde_json::to_value(&stored).map_err(db_err)?)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)
}

/// The order `names` asks for, as ids, when it names every server exactly
/// once: `Err(Some(name))` for an unknown name, `Err(None)` for an
/// incomplete or repeating list.
fn reorder(servers: &[Server], names: &[String]) -> Result<Vec<Uuid>, Option<String>> {
    let mut ids = Vec::with_capacity(names.len());
    for n in names {
        match servers.iter().find(|s| &s.name == n) {
            Some(s) if !ids.contains(&s.id) => ids.push(s.id),
            Some(_) => return Err(None),
            None => return Err(Some(n.clone())),
        }
    }
    if ids.len() == servers.len() {
        Ok(ids)
    } else {
        Err(None)
    }
}

// ---------------------------------------------------------------- handlers

async fn require(authz: &Authz, user: &NexusUser, action: &str, uri: &Uri) -> Result<(), Response> {
    authz
        .require(
            &NexusPrincipal::User(user.0.clone()),
            &format!("nexus:ldap:{action}"),
            uri.path(),
        )
        .await
}

const CREATE: (&str, &str) = (
    "CreateLdapServerXo.createLdapServer.arg0",
    "CreateLdapServerXo",
);
const UPDATE: (&str, &str) = (
    "UpdateLdapServerXo.updateLdapServer.arg1",
    "UpdateLdapServerXo",
);

async fn list(State(state): State<SharedState>) -> NexusResult<Response> {
    let all = load_all(&state.db).await.map_err(db_err)?;
    let out: Vec<_> = all
        .iter()
        .enumerate()
        .map(|(i, s)| s.render(Some(i + 1)))
        .collect();
    Ok(Json(out).into_response())
}

async fn read(State(state): State<SharedState>, Path(name): Path<String>) -> NexusResult<Response> {
    let server = find(&state.db, &name).await?;
    Ok(Json(server.render(None)).into_response())
}

async fn create(State(state): State<SharedState>, body: Bytes) -> NexusResult<Response> {
    let xo: ServerXo = nexus_json::parse(&body)?;
    check(violations(&xo, CREATE.0, CREATE.1, false))?;
    let name = xo.name.clone().unwrap_or_default();
    let all = load_all(&state.db).await.map_err(db_err)?;
    if all.iter().any(|s| s.name == name) {
        return Err(duplicate());
    }
    insert(&state.db, &name, &xo).await?;
    Ok(StatusCode::CREATED.into_response())
}

async fn update(
    State(state): State<SharedState>,
    Path(name): Path<String>,
    body: Bytes,
) -> NexusResult<Response> {
    let xo: ServerXo = nexus_json::parse(&body)?;
    let mut entries = violations(&xo, UPDATE.0, UPDATE.1, false);
    if xo.id.as_deref().is_none_or(str::is_empty) {
        entries.push(ValidationEntry::new(
            format!("{}.id", UPDATE.0),
            "must not be empty",
        ));
    }
    check(entries)?;
    let all = load_all(&state.db).await.map_err(db_err)?;
    let current = all
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| not_found(&name))?;
    let new_name = xo.name.clone().unwrap_or_default();
    if all.iter().any(|s| s.name == new_name && s.id != current.id) {
        return Err(duplicate());
    }
    rewrite(&state.db, current.id, &new_name, &xo).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn remove(
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> NexusResult<Response> {
    let server = find(&state.db, &name).await?;
    AuthConfigService::delete_ldap(&state.db, server.id)
        .await
        .map_err(|_| not_found(&name))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn change_order(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Err(denied) = require(&authz, &user, "update", &uri).await {
        return denied;
    }
    apply_order(&state.db, &body).await.into_response()
}

async fn apply_order(db: &StorePool, body: &[u8]) -> NexusResult<Response> {
    let names: Vec<String> = nexus_json::parse(body)?;
    let all = load_all(db).await.map_err(db_err)?;
    let ids = match reorder(&all, &names) {
        Ok(ids) => ids,
        Err(Some(unknown)) => return Err(not_found(&unknown)),
        Err(None) => return Err(NexusError::server_text("ID ordering mismatch")),
    };
    let mut tx = db.begin().await.map_err(db_err)?;
    for (i, id) in ids.iter().enumerate() {
        let position = i32::try_from(i + 1).unwrap_or(i32::MAX);
        arsenal_store::query("UPDATE nexus_ldap_config SET position = $2 WHERE ldap_id = $1")
            .bind(id)
            .bind(position)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        arsenal_store::query("UPDATE ldap_configs SET priority = $2 WHERE id = $1")
            .bind(id)
            .bind(position)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
    }
    tx.commit().await.map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Nexus drops its cached LDAP lookups; the native login caches by
/// credential tag only and expires on its own, so there is nothing to drop.
async fn clear_cache() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

// --------------------------------------------------------------- templates

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Template {
    name: &'static str,
    user_base_dn: Option<&'static str>,
    user_subtree: bool,
    user_object_class: &'static str,
    user_ldap_filter: Option<&'static str>,
    user_id_attribute: &'static str,
    user_real_name_attribute: &'static str,
    user_email_address_attribute: &'static str,
    user_password_attribute: Option<&'static str>,
    ldap_groups_as_roles: bool,
    group_type: &'static str,
    group_base_dn: Option<&'static str>,
    group_subtree: bool,
    group_object_class: Option<&'static str>,
    group_id_attribute: Option<&'static str>,
    group_member_attribute: Option<&'static str>,
    group_member_format: Option<&'static str>,
    user_member_of_attribute: Option<&'static str>,
}

const DYNAMIC: Template = Template {
    name: "",
    user_base_dn: None,
    user_subtree: false,
    user_object_class: "",
    user_ldap_filter: None,
    user_id_attribute: "uid",
    user_real_name_attribute: "cn",
    user_email_address_attribute: "mail",
    user_password_attribute: None,
    ldap_groups_as_roles: true,
    group_type: "dynamic",
    group_base_dn: None,
    group_subtree: false,
    group_object_class: None,
    group_id_attribute: None,
    group_member_attribute: None,
    group_member_format: None,
    user_member_of_attribute: Some("memberOf"),
};

fn template_list() -> [Template; 4] {
    [
        Template {
            name: "Active Directory",
            user_base_dn: Some("cn=users"),
            user_subtree: true,
            user_object_class: "user",
            user_id_attribute: "sAMAccountName",
            ..DYNAMIC
        },
        Template {
            name: "Posix with Static Groups",
            user_base_dn: Some("ou=people"),
            user_object_class: "posixAccount",
            group_type: "static",
            group_base_dn: Some("ou=groups"),
            group_object_class: Some("posixGroup"),
            group_id_attribute: Some("cn"),
            group_member_attribute: Some("memberUid"),
            group_member_format: Some("${username}"),
            user_member_of_attribute: None,
            ..DYNAMIC
        },
        Template {
            name: "Posix with Dynamic Groups",
            user_base_dn: Some("ou=people"),
            user_object_class: "posixAccount",
            ..DYNAMIC
        },
        Template {
            name: "Generic Ldap Server",
            user_object_class: "inetOrgPerson",
            ..DYNAMIC
        },
    ]
}

async fn templates() -> Response {
    Json(template_list()).into_response()
}

// ------------------------------------------------------------ verification

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExistingQuery {
    existing_server_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginXo {
    base64_username: Option<String>,
    base64_password: Option<String>,
    ldap_server: Option<ServerXo>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MappedUser {
    username: String,
    real_name: Option<String>,
    email: Option<String>,
    membership: Vec<String>,
}

/// The stored bind password of `existing` (verify calls that reuse it),
/// only while the body still names that server's protocol, host and port:
/// the secret is never sent to a host the caller picks.
async fn stored_password(db: &StorePool, existing: Option<&str>, xo: &ServerXo) -> Option<String> {
    let server = find(db, existing?).await.ok()?;
    if !same_endpoint(&server.stored, &to_stored(xo)) {
        return None;
    }
    AuthConfigService::get_ldap_decrypted(db, server.id)
        .await
        .ok()?
        .1
}

/// Whether `a` and `b` reach the same directory server.
fn same_endpoint(a: &Stored, b: &Stored) -> bool {
    a.protocol.eq_ignore_ascii_case(&b.protocol)
        && a.host.eq_ignore_ascii_case(&b.host)
        && a.port == b.port
}

/// A server to verify against and the password its account binds with.
#[derive(Debug, Clone)]
struct Target {
    stored: Stored,
    password: Option<String>,
}

/// Validates a verify body under `op` and fills the stored password in.
async fn verify_target(
    db: &StorePool,
    xo: ServerXo,
    op: &str,
    existing: Option<&str>,
) -> NexusResult<Target> {
    let password = match xo.auth_password.clone() {
        Some(pw) => Some(pw),
        None => stored_password(db, existing, &xo).await,
    };
    let prefix = format!("CreateLdapServerXo.{op}.ldapServerXo");
    check(violations(
        &xo,
        &prefix,
        "CreateLdapServerXo",
        password.is_some(),
    ))?;
    Ok(Target {
        stored: to_stored(&xo),
        password,
    })
}

/// Connects and binds as `bind` (`None`: anonymous). The host passes the
/// SSRF check first; a refused host reads like an unreachable one.
async fn connect(
    db: &StorePool,
    s: &Stored,
    bind: Option<(&str, &str)>,
) -> Result<ldap3::Ldap, String> {
    if let Err(block) = crate::compat::nexus::ssrf::check_host(db, &s.host).await {
        return Err(format!("refused by SSRF protection: {block:?}"));
    }
    let secs = u64::try_from(s.connection_timeout_seconds.max(1)).unwrap_or(30);
    let timeout = Duration::from_secs(secs).min(VERIFY_CAP);
    let settings = ldap3::LdapConnSettings::new().set_conn_timeout(timeout);
    let url = url_of(s);
    let run = async {
        let (conn, mut ldap) = ldap3::LdapConnAsync::with_settings(settings, &url)
            .await
            .map_err(|e| e.to_string())?;
        ldap3::drive!(conn);
        if let Some((dn, pw)) = bind {
            ldap.simple_bind(dn, pw)
                .await
                .and_then(|r| r.success())
                .map_err(|e| e.to_string())?;
        }
        Ok::<_, String>(ldap)
    };
    tokio::time::timeout(VERIFY_CAP, run)
        .await
        .map_err(|_| "timed out".to_string())?
}

/// Connects with the server's service account (anonymous for `NONE`).
async fn connect_service(db: &StorePool, t: &Target) -> Result<ldap3::Ldap, String> {
    let bind = (t.stored.auth_scheme != "NONE").then(|| {
        (
            t.stored.auth_username.as_deref().unwrap_or_default(),
            t.password.as_deref().unwrap_or_default(),
        )
    });
    connect(db, &t.stored, bind).await
}

/// `(dn, user)` of the users the mapping finds (`uid` narrows to one).
async fn search_users(
    ldap: &mut ldap3::Ldap,
    s: &Stored,
    uid: Option<&str>,
) -> Result<Vec<(String, MappedUser)>, String> {
    let base = join_dn(s.user_base_dn.as_deref(), &s.search_base);
    let scope = if s.user_subtree {
        ldap3::Scope::Subtree
    } else {
        ldap3::Scope::OneLevel
    };
    let filter = match uid {
        Some(u) => user_filter(s).replace("{0}", &ldap3::ldap_escape(u)),
        None => user_filter(s).replace("{0}", "*"),
    };
    let mut attrs = vec![
        s.user_id_attribute.as_str(),
        s.user_real_name_attribute.as_str(),
        s.user_email_address_attribute.as_str(),
    ];
    if let Some(m) = s.user_member_of_attribute.as_deref() {
        attrs.push(m);
    }
    let (entries, _) = ldap
        .search(&base, scope, &filter, attrs)
        .await
        .and_then(|r| r.success())
        .map_err(|e| e.to_string())?;
    Ok(entries
        .into_iter()
        .take(MAPPING_LIMIT)
        .map(ldap3::SearchEntry::construct)
        .map(|e| {
            let first = |a: &str| e.attrs.get(a).and_then(|v| v.first().cloned());
            let user = MappedUser {
                username: first(&s.user_id_attribute).unwrap_or_default(),
                real_name: first(&s.user_real_name_attribute),
                email: first(&s.user_email_address_attribute),
                membership: s
                    .user_member_of_attribute
                    .as_deref()
                    .and_then(|m| e.attrs.get(m).cloned())
                    .unwrap_or_default(),
            };
            (e.dn.clone(), user)
        })
        .collect())
}

fn verify_failed(msg: String) -> NexusError {
    NexusError::star(StatusCode::BAD_REQUEST, msg)
}

#[derive(Clone, Copy)]
enum Verify {
    Connection,
    UserMapping,
    Login,
}

/// The three verify routes: gate on `nexus:ldap:update`, then run.
async fn verify(
    kind: Verify,
    state: SharedState,
    user: NexusUser,
    authz: Authz,
    uri: Uri,
    existing: Option<String>,
    body: Bytes,
) -> Response {
    // Verifying binds with the stored service-account secret and connects
    // where the body says: that is configuring the server, not reading it.
    if let Err(denied) = require(&authz, &user, "update", &uri).await {
        return denied;
    }
    let db = &state.db;
    let existing = existing.as_deref();
    match kind {
        Verify::Connection => check_connection(db, &body, existing).await,
        Verify::UserMapping => check_user_mapping(db, &body, existing).await,
        Verify::Login => check_login(db, &body, existing).await,
    }
    .into_response()
}

async fn check_connection(
    db: &StorePool,
    body: &[u8],
    existing: Option<&str>,
) -> NexusResult<Response> {
    let xo: ServerXo = nexus_json::parse(body)?;
    let t = verify_target(db, xo, "verifyConnection", existing).await?;
    match connect_service(db, &t).await {
        Ok(mut ldap) => {
            ldap.unbind().await.ok();
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Err(err) => {
            tracing::debug!(error = %err, "nexus ldap verify-connection failed");
            Err(verify_failed(format!(
                "Failed to connect to LDAP Server: {}:{}",
                t.stored.host, t.stored.port
            )))
        }
    }
}

async fn check_user_mapping(
    db: &StorePool,
    body: &[u8],
    existing: Option<&str>,
) -> NexusResult<Response> {
    let xo: ServerXo = nexus_json::parse(body)?;
    let t = verify_target(db, xo, "verifyUserMapping", existing).await?;
    let found = async {
        let mut ldap = connect_service(db, &t).await?;
        let users = search_users(&mut ldap, &t.stored, None).await;
        ldap.unbind().await.ok();
        users
    }
    .await;
    match found {
        Ok(users) => {
            let users: Vec<MappedUser> = users.into_iter().map(|(_, u)| u).collect();
            Ok(Json(users).into_response())
        }
        Err(err) => {
            tracing::debug!(error = %err, "nexus ldap verify-user-mapping failed");
            Err(verify_failed(format!(
                "Failed to verify user mapping: {}:{}",
                t.stored.host, t.stored.port
            )))
        }
    }
}

fn b64(v: Option<&str>) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(v?.trim())
        .ok()?;
    String::from_utf8(bytes).ok()
}

async fn check_login(db: &StorePool, body: &[u8], existing: Option<&str>) -> NexusResult<Response> {
    let login: LoginXo = nexus_json::parse(body)?;
    let xo = login.ldap_server.unwrap_or_default();
    let name = xo.name.clone().unwrap_or_default();
    let t = verify_target(db, xo, "verifyLogin", existing).await?;
    let username = b64(login.base64_username.as_deref()).unwrap_or_default();
    let password = b64(login.base64_password.as_deref()).unwrap_or_default();
    let inaccessible = || {
        verify_failed(format!(
            "Failed to verify login: Server: {name}, could not be accessed: \
             Failed to retrieve ldap information for user."
        ))
    };
    let found = async {
        let mut ldap = connect_service(db, &t).await?;
        let users = search_users(&mut ldap, &t.stored, Some(&username)).await;
        ldap.unbind().await.ok();
        users
    }
    .await
    .map_err(|err| {
        tracing::debug!(error = %err, "nexus ldap verify-login lookup failed");
        inaccessible()
    })?;
    let Some((dn, _)) = found.into_iter().next() else {
        return Err(inaccessible());
    };
    match connect(db, &t.stored, Some((&dn, &password))).await {
        Ok(mut ldap) => {
            ldap.unbind().await.ok();
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Err(_) => Err(verify_failed(format!(
            "Failed to verify login: Server: {name}, could not be accessed: \
             Login failed for user '{username}'."
        ))),
    }
}

async fn verify_connection(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    uri: Uri,
    Query(q): Query<ExistingQuery>,
    body: Bytes,
) -> Response {
    let existing = q.existing_server_name;
    verify(Verify::Connection, state, user, authz, uri, existing, body).await
}

async fn verify_user_mapping(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    uri: Uri,
    Query(q): Query<ExistingQuery>,
    body: Bytes,
) -> Response {
    let existing = q.existing_server_name;
    verify(Verify::UserMapping, state, user, authz, uri, existing, body).await
}

async fn verify_login(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    uri: Uri,
    Query(q): Query<ExistingQuery>,
    body: Bytes,
) -> Response {
    let existing = q.existing_server_name;
    verify(Verify::Login, state, user, authz, uri, existing, body).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> ServerXo {
        nexus_json::parse(
            br#"{"name":"l","protocol":"LDAP","useTrustStore":false,"host":"127.0.0.1",
                "port":10389,"searchBase":"dc=example,dc=org","authScheme":"NONE",
                "connectionTimeoutSeconds":5,"connectionRetryDelaySeconds":30,
                "maxIncidentsCount":3,"userBaseDn":"ou=people","userSubtree":false,
                "userObjectClass":"inetOrgPerson","userIdAttribute":"uid",
                "userRealNameAttribute":"cn","userEmailAddressAttribute":"mail",
                "ldapGroupsAsRoles":false}"#,
        )
        .unwrap()
    }

    /// C2: the stored bind secret is reused only for the stored server.
    #[test]
    fn stored_secret_only_for_the_same_endpoint() {
        let stored = to_stored(&body());
        assert!(same_endpoint(&stored, &to_stored(&body())));
        let mut other = body();
        other.host = Some("attacker.example".into());
        assert!(!same_endpoint(&stored, &to_stored(&other)));
        let mut port = body();
        port.port = Some(636);
        assert!(!same_endpoint(&stored, &to_stored(&port)));
        let mut proto = body();
        proto.protocol = Some(LdapProtocol::Ldaps);
        assert!(!same_endpoint(&stored, &to_stored(&proto)));
    }

    fn ids(entries: &[ValidationEntry]) -> Vec<String> {
        let v = serde_json::to_value(entries).unwrap();
        let mut out: Vec<String> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                format!(
                    "{}={}",
                    e["id"].as_str().unwrap(),
                    e["message"].as_str().unwrap()
                )
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn a_complete_body_validates() {
        assert!(violations(&body(), CREATE.0, CREATE.1, false).is_empty());
    }

    #[test]
    fn an_empty_body_reports_the_thirteen_required_fields() {
        let v = violations(&ServerXo::default(), "P", "C", false);
        assert_eq!(v.len(), 13);
        let got = ids(&v);
        assert!(got.contains(&"P.host=must not be empty".to_string()));
        assert!(got.contains(&"P.maxIncidentsCount=must not be null".to_string()));
    }

    #[test]
    fn simple_needs_username_and_password_on_the_class() {
        let mut xo = body();
        xo.auth_scheme = Some(AuthScheme::Simple);
        assert_eq!(
            ids(&violations(&xo, CREATE.0, CREATE.1, false)),
            [
                "CreateLdapServerXo.authPassword=must not be null",
                "CreateLdapServerXo.authUsername=must not be empty"
            ]
        );
        // a verify that reuses the stored password needs only the username
        assert_eq!(violations(&xo, "P", "C", true).len(), 1);
    }

    #[test]
    fn a_bad_protocol_is_the_jackson_enum_text() {
        let err = nexus_json::parse::<ServerXo>(br#"{"protocol":"FTP"}"#).unwrap_err();
        let entries = err.into_entries();
        assert_eq!(entries.len(), 1);
        let v = serde_json::to_value(&entries).unwrap();
        assert_eq!(v[0]["id"], "protocol");
        assert_eq!(
            v[0]["message"],
            "Cannot deserialize value of type `com.sonatype.nexus.ldap.model.LdapProtocol` from String \"FTP\": not one of the values accepted for Enum class: [LDAPS, LDAP]"
        );
    }

    #[test]
    fn native_columns_of_a_server() {
        let mut s = to_stored(&body());
        let c = native_cols(&s);
        assert_eq!(c.server_url, "ldap://127.0.0.1:10389");
        assert_eq!(c.bind_dn, None);
        assert_eq!(c.user_base_dn, "ou=people,dc=example,dc=org");
        assert_eq!(c.user_filter, "(&(objectClass=inetOrgPerson)(uid={0}))");
        assert_eq!(c.group_base_dn, None);
        assert_eq!(c.groups_attribute, "memberOf");

        s.protocol = "LDAPS".into();
        s.auth_scheme = "SIMPLE".into();
        s.auth_username = Some("cn=admin".into());
        s.user_ldap_filter = Some("memberOf=cn=dev".into());
        s.ldap_groups_as_roles = true;
        s.group_type = Some("STATIC".into());
        s.group_base_dn = Some("ou=groups".into());
        s.user_base_dn = None;
        let c = native_cols(&s);
        assert_eq!(c.server_url, "ldaps://127.0.0.1:10389");
        assert_eq!(c.bind_dn.as_deref(), Some("cn=admin"));
        assert_eq!(c.user_base_dn, "dc=example,dc=org");
        assert_eq!(
            c.user_filter,
            "(&(objectClass=inetOrgPerson)(uid={0})(memberOf=cn=dev))"
        );
        assert_eq!(
            c.group_base_dn.as_deref(),
            Some("ou=groups,dc=example,dc=org")
        );
    }

    #[test]
    fn native_urls_parse_back() {
        assert_eq!(
            parse_url("ldaps://dc.example.org"),
            ("LDAPS", "dc.example.org".into(), 636)
        );
        assert_eq!(
            parse_url("ldap://dc.example.org:3268/"),
            ("LDAP", "dc.example.org".into(), 3268)
        );
        assert_eq!(parse_url("ldap://[::1]:389"), ("LDAP", "::1".into(), 389));
        let mut s = Stored {
            host: "::1".into(),
            port: 389,
            protocol: "LDAP".into(),
            ..Stored::default()
        };
        assert_eq!(url_of(&s), "ldap://[::1]:389");
        s.host = "h".into();
        assert_eq!(url_of(&s), "ldap://h:389");
    }

    #[test]
    fn adopting_a_native_row() {
        let s = adopt(
            "ldaps://ad.corp:636",
            Some("cn=svc".into()),
            "dc=corp",
            "(uid={0})",
            None,
            "mail",
            "cn",
            "sAMAccountName",
            "memberOf",
        );
        assert_eq!(s.protocol, "LDAPS");
        assert_eq!(s.auth_scheme, "SIMPLE");
        assert_eq!(s.search_base, "dc=corp");
        assert_eq!(s.user_id_attribute, "sAMAccountName");
        assert_eq!(s.group_type.as_deref(), Some("DYNAMIC"));
        let anon = adopt("ldap://h", None, "dc=x", "", None, "m", "c", "u", "g");
        assert_eq!(anon.auth_scheme, "NONE");
        assert_eq!(anon.user_ldap_filter, None);
    }

    fn server(name: &str) -> Server {
        Server {
            id: Uuid::new_v4(),
            name: name.into(),
            stored: Stored::default(),
        }
    }

    #[test]
    fn reorder_needs_every_server_once() {
        let all = [server("a"), server("b")];
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            reorder(&all, &names(&["b", "a"])),
            Ok(vec![all[1].id, all[0].id])
        );
        assert_eq!(
            reorder(&all, &names(&["a", "zz"])),
            Err(Some("zz".to_string()))
        );
        assert_eq!(reorder(&all, &names(&["a"])), Err(None));
        assert_eq!(reorder(&all, &names(&["a", "a"])), Err(None));
    }

    #[test]
    fn rendering_hides_the_password_and_keeps_the_order_field() {
        let s = Server {
            id: Uuid::nil(),
            name: "l".into(),
            stored: to_stored(&body()),
        };
        let v = serde_json::to_value(s.render(None)).unwrap();
        let obj = v.as_object().unwrap();
        assert_eq!(obj.len(), 31);
        assert!(!obj.contains_key("authPassword"));
        assert!(obj["order"].is_null());
        assert_eq!(obj["groupSubtree"], false);
        assert_eq!(serde_json::to_value(s.render(Some(2))).unwrap()["order"], 2);
    }

    #[test]
    fn the_four_templates() {
        let v = serde_json::to_value(template_list()).unwrap();
        let names: Vec<_> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Active Directory",
                "Posix with Static Groups",
                "Posix with Dynamic Groups",
                "Generic Ldap Server"
            ]
        );
        for t in v.as_array().unwrap() {
            assert_eq!(t.as_object().unwrap().len(), 18);
        }
        assert_eq!(v[1]["groupMemberFormat"], "${username}");
        assert!(v[1]["userMemberOfAttribute"].is_null());
        assert!(v[3]["userBaseDn"].is_null());
    }

    #[test]
    fn join_dn_cases() {
        assert_eq!(join_dn(Some("ou=p"), "dc=x"), "ou=p,dc=x");
        assert_eq!(join_dn(Some(" "), "dc=x"), "dc=x");
        assert_eq!(join_dn(None, "dc=x"), "dc=x");
        assert_eq!(join_dn(Some("ou=p"), ""), "ou=p");
    }

    #[test]
    fn base64_fields_decode() {
        assert_eq!(b64(Some("dQ==")).as_deref(), Some("u"));
        assert_eq!(b64(Some("!!")), None);
        assert_eq!(b64(None), None);
    }
}
