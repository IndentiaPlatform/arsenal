//! Access OIDC integrations (plan task 5.4, REQ-ACCESS-044, 045, 046):
//!
//! - `GET/POST /access/api/v1/oidc`, `GET/PUT/DELETE .../oidc/<name>`
//!   (admin only): providers on native `ci_oidc_providers`.
//! - `GET/POST .../oidc/<name>/identity_mappings`,
//!   `GET/PUT/DELETE .../identity_mappings/<mapping>` (admin only): identity
//!   mappings on native `ci_oidc_identity_mappings`.
//! - `POST /access/api/v1/oidc/token` (anonymous, plan 0.3): the token
//!   exchange, which runs the native CI exchange (`ci_auth::exchange_assertion`:
//!   signature, `iss`, `aud`, `exp`, mapping, service account).
//!
//! Writes go through `CiOidcService`, so every native check applies (audience,
//! claim-filter keys, service-account provisioning, deactivation and refresh
//! revocation on delete). The JFrog fields without a native column are kept
//! in `compat_ax_oidc_providers` / `compat_ax_oidc_mappings` (migration 1012).
//!
//! JFrog's `organization` of a GitHub provider restricts it to that
//! organisation's workflows. The native rows have no such column, so it is
//! enforced as a `repository_owner` claim filter on every mapping this API
//! writes under the provider (and rewritten when the provider changes); the
//! claims are answered as submitted.
//!
//! A mapping's `token_spec` is stored and answered but not applied: the
//! exchange authenticates as the mapping's native service account, which
//! holds only the access granted to it natively, and lives for the provider's
//! native token lifetime. Nothing is widened by a `token_spec` scope.

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::handlers::ci_auth::exchange_assertion;
use crate::api::handlers::ci_auth_admin::revoke_refresh_tokens;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::compat::security::{opt_str, parse_object};
use crate::error::AppError;
use crate::services::audit_service::AuditAction;
use crate::services::ci_oidc_service::{
    log_key_source_change, log_provider_type_change, CiOidcService, CreateCiOidcMappingRequest,
    CreateCiOidcProviderRequest, UpdateCiOidcMappingRequest, UpdateCiOidcProviderRequest,
};

use super::common::validate_name;
use super::ldap::sso_audit;

type AccessResult<T> = Result<T, AccessError>;

/// The OIDC integration envelope: `{"errors":[{"code","message"}]}`, with no
/// `detail` key unless one was attached (REQ-INTEGRATIONS-012, 014).
#[derive(Debug)]
pub struct OidcError(pub AccessError);

impl From<AccessError> for OidcError {
    fn from(e: AccessError) -> Self {
        Self(e)
    }
}

impl From<crate::compat::error::ArtifactoryError> for OidcError {
    fn from(e: crate::compat::error::ArtifactoryError) -> Self {
        Self(e.into())
    }
}

impl From<AppError> for OidcError {
    fn from(e: AppError) -> Self {
        Self(e.into())
    }
}

/// `body` without the `detail: null` entries.
pub fn without_null_detail(mut body: Value) -> Value {
    if let Some(errors) = body.get_mut("errors").and_then(Value::as_array_mut) {
        for e in errors.iter_mut().filter_map(Value::as_object_mut) {
            if e.get("detail").is_some_and(Value::is_null) {
                e.remove("detail");
            }
        }
    }
    body
}

impl IntoResponse for OidcError {
    fn into_response(self) -> Response {
        let body = without_null_detail(self.0.body());
        let (mut parts, _) = self.0.into_response().into_parts();
        parts.headers.remove(axum::http::header::CONTENT_LENGTH);
        Response::from_parts(parts, axum::body::Body::from(body.to_string()))
    }
}

type OidcResult<T> = Result<T, OidcError>;

/// A refused static `token_spec.scope` (REQ-INTEGRATIONS-014).
pub const INVALID_SCOPE: &str = "token_spec Invalid scope";
/// An unknown integration at the token exchange (REQ-INTEGRATIONS-016, 018).
pub const NO_INTEGRATION: &str = "oidc integration doesn't exist";
/// An ID token signed with a key the issuer does not publish.
pub const UNKNOWN_KID: &str = "Failed to find public key matching the kid";
/// A GitHub integration without an organisation (REQ-INTEGRATIONS-012).
pub const GITHUB_NEEDS_ORG: &str = "oidc_setting Organization is not valid";

/// Provider flags answered with their defaults when never set
/// (REQ-INTEGRATIONS-012).
const PROVIDER_FLAGS: [(&str, bool); 2] = [
    ("enable_permissive_configuration", true),
    ("use_default_proxy", false),
];

/// `token_spec` keys kept (snake case only: REQ-INTEGRATIONS-035).
const TOKEN_SPEC_KEYS: [&str; 9] = [
    "username",
    "scope",
    "audience",
    "expires_in",
    "self_revocable",
    "resource_scope_pattern",
    "refreshable",
    "include_reference_token",
    "groups",
];

pub const ENDPOINT: &str = "/access/api/v1/oidc";
pub const TOKEN_PATH: &str = "/access/api/v1/oidc/token";

/// The claim GitHub Actions puts the organisation (repository owner) in.
pub const GITHUB_ORG_CLAIM: &str = "repository_owner";

const TOKEN_EXCHANGE_GRANT: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const ID_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:id_token";
const JWT_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:jwt";
const ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";

/// Provider fields answered from the native row; never kept in the sidecar.
const PROVIDER_NATIVE_FIELDS: [&str; 3] = ["name", "issuer_url", "audience"];
/// Mapping fields answered from the native row; never kept in the sidecar.
const MAPPING_NATIVE_FIELDS: [&str; 2] = ["name", "priority"];

fn bad_request(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

fn provider_not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("OIDC integration not found. name: {name}"),
    )
}

fn mapping_not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Identity mapping not found. name: {name}"),
    )
}

fn db_err(e: arsenal_store::Error) -> AccessError {
    AppError::Database(e.to_string()).into()
}

fn required_str<'a>(body: &'a Map<String, Value>, key: &str) -> AccessResult<&'a str> {
    opt_str(body, key)?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad_request(format!("{key} must not be blank")))
}

/// A path `name` the document must agree with (`PUT` may not rename).
fn pin_name(doc: &mut Map<String, Value>, name: &str) -> AccessResult<()> {
    match doc.get("name") {
        None | Some(Value::Null) => {
            doc.insert("name".into(), json!(name));
            Ok(())
        }
        Some(Value::String(n)) if n.trim() == name => Ok(()),
        Some(_) => Err(bad_request("'name' cannot be changed")),
    }
}

fn sidecar(body: &Map<String, Value>, native: &[&str]) -> Map<String, Value> {
    let mut extras = body.clone();
    for k in native {
        extras.remove(*k);
    }
    extras
}

fn object_doc(doc: &Option<Value>) -> Map<String, Value> {
    match doc {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    }
}

// ---------------------------------------------------------------------------
// Pure parsing: providers
// ---------------------------------------------------------------------------

/// A parsed provider document.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderSetting {
    pub name: String,
    pub issuer_url: String,
    /// The native type: `github`, `gitlab` or `generic`.
    pub native_type: String,
    pub audience: Option<String>,
    /// The GitHub organisation the provider is restricted to.
    pub organization: Option<String>,
    /// Everything else, the JFrog `provider_type` spelling included.
    pub extras: Map<String, Value>,
}

/// The native type of a JFrog provider type (`GitHub`, `Generic OpenID
/// Connect`, `Azure`, ...). Never `kubernetes`, which JFrog does not have.
pub fn native_provider_type(jfrog: &str) -> &'static str {
    let t = jfrog.to_ascii_lowercase();
    if t.contains("github") {
        "github"
    } else if t.contains("gitlab") {
        "gitlab"
    } else {
        "generic"
    }
}

/// Parse a provider document (`POST` and `PUT`).
pub fn parse_provider(body: &Map<String, Value>) -> AccessResult<ProviderSetting> {
    let name = required_str(body, "name")?;
    validate_name("OIDC integration", name)?;
    if name == "token" {
        return Err(bad_request("'token' is a reserved name"));
    }
    let issuer_url = required_str(body, "issuer_url")?;
    match url::Url::parse(issuer_url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {}
        _ => return Err(bad_request("'issuer_url' must be an http(s) URL")),
    }
    let jfrog_type = required_str(body, "provider_type")?;
    let native_type = native_provider_type(jfrog_type).to_string();
    let audience = opt_str(body, "audience")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let organization = opt_str(body, "organization")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if native_type == "github" && organization.is_none() {
        return Err(bad_request(GITHUB_NEEDS_ORG));
    }
    if native_type == "github" && audience.is_none() {
        return Err(bad_request("'audience' is required for a GitHub provider"));
    }
    let mut extras = sidecar(body, &PROVIDER_NATIVE_FIELDS);
    extras.insert("provider_type".into(), json!(jfrog_type));
    Ok(ProviderSetting {
        name: name.to_string(),
        issuer_url: issuer_url.to_string(),
        native_type,
        audience,
        organization,
        extras,
    })
}

/// The organisation restriction a provider puts on its mappings.
pub fn org_restriction(native_type: &str, doc: &Map<String, Value>) -> Option<String> {
    (native_type == "github")
        .then(|| doc.get("organization").and_then(Value::as_str))
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

// ---------------------------------------------------------------------------
// Pure parsing: identity mappings
// ---------------------------------------------------------------------------

/// A parsed identity mapping document.
#[derive(Debug, Clone, PartialEq)]
pub struct MappingSetting {
    pub name: String,
    pub priority: i32,
    /// The claims as submitted (answered back).
    pub claims: Map<String, Value>,
    /// Everything else: `claims`, `token_spec`, `description`, ...
    pub extras: Map<String, Value>,
}

/// Parse an identity mapping document (`POST` and `PUT`).
pub fn parse_mapping(body: &Map<String, Value>) -> AccessResult<MappingSetting> {
    let name = required_str(body, "name")?;
    validate_name("Identity mapping", name)?;
    let priority = match body.get("priority") {
        None | Some(Value::Null) => 1,
        Some(v) => v
            .as_i64()
            .and_then(|p| i32::try_from(p).ok())
            .filter(|p| *p >= 0)
            .ok_or_else(|| bad_request("'priority' must be a non-negative integer"))?,
    };
    let claims = match body.get("claims") {
        Some(Value::Object(m)) => m.clone(),
        None | Some(Value::Null) => return Err(bad_request("'claims' is required")),
        Some(_) => return Err(bad_request("'claims' must be an object")),
    };
    // Values are kept as submitted: lists, wildcards and nested objects
    // (REQ-INTEGRATIONS-013). The native matcher compares a value exactly, so
    // a value it cannot interpret matches nothing (fails closed).
    if claims.keys().any(|k| k.trim().is_empty()) {
        return Err(bad_request("claim names must not be blank"));
    }
    let spec_in = match body.get("token_spec") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err(bad_request("'token_spec' must be an object")),
    };
    let mut extras = sidecar(body, &MAPPING_NATIVE_FIELDS);
    extras.insert("token_spec".into(), Value::Object(token_spec(&spec_in)?));
    match body.get("project_key") {
        None | Some(Value::Null) => {
            extras.remove("project_key");
        }
        Some(Value::String(k)) if !k.trim().is_empty() => {
            extras.insert("project_key".into(), json!(k.trim()));
        }
        Some(_) => return Err(bad_request("project_key must not be blank")),
    }
    Ok(MappingSetting {
        name: name.to_string(),
        priority,
        claims,
        extras,
    })
}

/// The stored `token_spec`: the known snake-case keys as sent (a
/// `resource_scope_pattern` is not checked at configuration time,
/// REQ-INTEGRATIONS-035), the default `audience` and `self_revocable`, and a
/// static `scope` that must be valid (REQ-INTEGRATIONS-014).
pub fn token_spec(spec_in: &Map<String, Value>) -> AccessResult<Map<String, Value>> {
    if let Some(scope) = spec_in.get("scope") {
        if !scope.as_str().is_some_and(valid_scope) {
            return Err(bad_request(INVALID_SCOPE));
        }
    }
    let mut spec = Map::new();
    for key in TOKEN_SPEC_KEYS {
        if let Some(v) = spec_in.get(key) {
            spec.insert(key.into(), v.clone());
        }
    }
    spec.entry("audience").or_insert_with(|| json!("*@*"));
    spec.entry("self_revocable").or_insert(Value::Bool(false));
    Ok(spec)
}

/// Whether a static `token_spec.scope` is a valid Access scope: every
/// space-separated part a known scope form, no claim template, and not both
/// `admin` and `user` applied permissions (REQ-INTEGRATIONS-014).
pub fn valid_scope(scope: &str) -> bool {
    let (mut admin, mut user) = (false, false);
    for part in scope.split_whitespace() {
        if part.contains("{{") || part.contains("}}") {
            return false;
        }
        let ok = match part {
            "applied-permissions/admin" => {
                admin = true;
                true
            }
            "applied-permissions/user" => {
                user = true;
                true
            }
            _ => {
                if let Some(groups) = part.strip_prefix("applied-permissions/groups:") {
                    !groups.is_empty()
                } else if let Some(roles) = part.strip_prefix("applied-permissions/roles:") {
                    roles
                        .split_once(':')
                        .is_some_and(|(p, r)| !p.is_empty() && !r.is_empty())
                } else {
                    resource_scope(part)
                }
            }
        };
        if !ok {
            return false;
        }
    }
    !(admin && user)
}

/// `<type>:<target>:<actions>` (`artifact:<repo>:r`, `system:metrics:r`).
fn resource_scope(part: &str) -> bool {
    let fields: Vec<&str> = part.split(':').collect();
    fields.len() >= 3
        && fields.iter().all(|f| !f.is_empty())
        && fields[0]
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '-' || c == '_')
}

/// The native claim filters of a mapping: its claims plus the provider's
/// organisation restriction. A mapping that names another organisation could
/// never match, so it is refused.
pub fn native_filters(claims: &Map<String, Value>, org: Option<&str>) -> AccessResult<Value> {
    let mut filters = claims.clone();
    if let Some(org) = org {
        match filters.get(GITHUB_ORG_CLAIM) {
            None => {
                filters.insert(GITHUB_ORG_CLAIM.into(), json!(org));
            }
            Some(Value::String(s)) if s == org => {}
            Some(_) => {
                return Err(bad_request(format!(
                    "claim '{GITHUB_ORG_CLAIM}' must be the provider's organization '{org}'"
                )))
            }
        }
    }
    Ok(Value::Object(filters))
}

// ---------------------------------------------------------------------------
// Pure parsing: token exchange
// ---------------------------------------------------------------------------

/// A parsed token exchange request.
#[derive(Debug, Clone, PartialEq)]
pub struct ExchangeRequest {
    pub subject_token: String,
    pub provider_name: String,
}

/// Whether `token` has the shape of a JWS (three segments, a decodable
/// header). The signature is checked by the native exchange.
pub fn is_jwt_shaped(token: &str) -> bool {
    token.split('.').count() == 3 && jsonwebtoken::decode_header(token).is_ok()
}

/// Parse a token exchange body. Everything is checked before any lookup, so
/// an anonymous caller learns nothing about configured providers from a
/// malformed request.
pub fn parse_exchange(body: &[u8]) -> AccessResult<ExchangeRequest> {
    let body = parse_object(body)?;
    if let Some(grant) = opt_str(&body, "grant_type")? {
        if grant != TOKEN_EXCHANGE_GRANT {
            return Err(bad_request(format!("unsupported grant_type '{grant}'")));
        }
    }
    if let Some(t) = opt_str(&body, "subject_token_type")? {
        if t != ID_TOKEN_TYPE && t != JWT_TOKEN_TYPE {
            return Err(bad_request(format!("unsupported subject_token_type '{t}'")));
        }
    }
    let subject_token = required_str(&body, "subject_token")?;
    if !is_jwt_shaped(subject_token) {
        return Err(bad_request("'subject_token' is not a JWT"));
    }
    let provider_name = required_str(&body, "provider_name")?;
    Ok(ExchangeRequest {
        subject_token: subject_token.to_string(),
        provider_name: provider_name.to_string(),
    })
}

// ---------------------------------------------------------------------------
// Rows and documents
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct ProviderRow {
    pub id: Uuid,
    pub name: String,
    pub provider_type: String,
    pub issuer_url: String,
    pub audience: String,
    pub doc: Option<Value>,
}

pub fn provider_document(row: &ProviderRow) -> Value {
    let mut doc = object_doc(&row.doc);
    doc.entry("provider_type")
        .or_insert_with(|| json!(row.provider_type));
    doc.insert("name".into(), json!(row.name));
    doc.insert("issuer_url".into(), json!(row.issuer_url));
    doc.insert("audience".into(), json!(row.audience));
    for (key, default) in PROVIDER_FLAGS {
        let v = doc.get(key).and_then(Value::as_bool).unwrap_or(default);
        doc.insert(key.into(), Value::Bool(v));
    }
    Value::Object(doc)
}

#[derive(Debug, Clone, arsenal_store::FromRow)]
pub struct MappingRow {
    pub id: Uuid,
    pub name: String,
    pub priority: i32,
    pub claim_filters: Value,
    pub doc: Option<Value>,
}

pub fn mapping_document(row: &MappingRow, provider: &str) -> Value {
    let mut doc = object_doc(&row.doc);
    doc.entry("claims")
        .or_insert_with(|| row.claim_filters.clone());
    doc.insert("name".into(), json!(row.name));
    doc.insert("priority".into(), json!(row.priority));
    doc.insert("provider_name".into(), json!(provider));
    Value::Object(doc)
}

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

macro_rules! provider_select {
    () => {
        "SELECT p.id, p.name, p.provider_type, p.issuer_url, p.audience, \
     s.doc FROM ci_oidc_providers p \
     LEFT JOIN compat_ax_oidc_providers s ON s.provider_id = p.id "
    };
}

macro_rules! mapping_select {
    () => {
        "SELECT m.id, m.name, m.priority, m.claim_filters, s.doc \
     FROM ci_oidc_identity_mappings m \
     LEFT JOIN compat_ax_oidc_mappings s ON s.mapping_id = m.id "
    };
}

async fn find_provider(state: &SharedState, name: &str) -> AccessResult<Option<ProviderRow>> {
    arsenal_store::query_as::<_, ProviderRow>(concat!(
        provider_select!(),
        "WHERE p.name = $1 ORDER BY p.created_at LIMIT 1"
    ))
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)
}

async fn existing_provider(state: &SharedState, name: &str) -> AccessResult<ProviderRow> {
    find_provider(state, name)
        .await?
        .ok_or_else(|| provider_not_found(name))
}

async fn find_mapping(
    state: &SharedState,
    provider_id: Uuid,
    name: &str,
) -> AccessResult<Option<MappingRow>> {
    arsenal_store::query_as::<_, MappingRow>(concat!(
        mapping_select!(),
        "WHERE m.provider_id = $1 AND m.name = $2 ORDER BY m.created_at LIMIT 1"
    ))
    .bind(provider_id)
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)
}

async fn existing_mapping(
    state: &SharedState,
    provider_id: Uuid,
    name: &str,
) -> AccessResult<MappingRow> {
    find_mapping(state, provider_id, name)
        .await?
        .ok_or_else(|| mapping_not_found(name))
}

async fn store_provider_doc(
    state: &SharedState,
    id: Uuid,
    doc: &Map<String, Value>,
) -> AccessResult<()> {
    arsenal_store::query(
        "INSERT INTO compat_ax_oidc_providers (provider_id, doc) VALUES ($1, $2) \
         ON CONFLICT (provider_id) DO UPDATE SET doc = EXCLUDED.doc",
    )
    .bind(id)
    .bind(Value::Object(doc.clone()))
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(())
}

async fn store_mapping_doc(
    state: &SharedState,
    id: Uuid,
    doc: &Map<String, Value>,
) -> AccessResult<()> {
    arsenal_store::query(
        "INSERT INTO compat_ax_oidc_mappings (mapping_id, doc) VALUES ($1, $2) \
         ON CONFLICT (mapping_id) DO UPDATE SET doc = EXCLUDED.doc",
    )
    .bind(id)
    .bind(Value::Object(doc.clone()))
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// The mappings this API wrote under a provider, with their claims.
async fn sidecar_mappings(
    state: &SharedState,
    provider_id: Uuid,
) -> AccessResult<Vec<(Uuid, Map<String, Value>)>> {
    let rows: Vec<(Uuid, Value)> = arsenal_store::query_as(
        "SELECT m.id, s.doc FROM ci_oidc_identity_mappings m \
         JOIN compat_ax_oidc_mappings s ON s.mapping_id = m.id WHERE m.provider_id = $1",
    )
    .bind(provider_id)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(rows
        .into_iter()
        .map(|(id, doc)| {
            let claims = doc
                .get("claims")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            (id, claims)
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Provider handlers
// ---------------------------------------------------------------------------

async fn oidc_audit(
    state: &SharedState,
    auth: &AuthExtension,
    action: AuditAction,
    id: Uuid,
    name: &str,
    extra: Value,
) {
    sso_audit(state, auth, "oidc", action, id, name, extra).await;
}

pub(crate) async fn list_providers(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let rows =
        arsenal_store::query_as::<_, ProviderRow>(concat!(provider_select!(), "ORDER BY p.name"))
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?;
    Ok(Json(Value::Array(
        rows.iter().map(provider_document).collect(),
    )))
}

pub(crate) async fn get_provider(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    Ok(Json(provider_document(
        &existing_provider(&state, &name).await?,
    )))
}

async fn create_provider(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    body: Bytes,
) -> OidcResult<Response> {
    let setting = parse_provider(&parse_object(&body)?)?;
    if find_provider(&state, &setting.name).await?.is_some() {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("OIDC integration already exists. name: {}", setting.name),
        )
        .into());
    }
    let svc = CiOidcService::new(state.db.clone());
    let created = svc
        .create(CreateCiOidcProviderRequest {
            name: setting.name.clone(),
            provider_type: Some(setting.native_type.clone()),
            issuer_url: setting.issuer_url.clone(),
            audience: setting.audience.clone(),
            is_enabled: Some(true),
            key_source: None,
            static_jwks: None,
            token_ttl_secs: None,
        })
        .await?;
    if let Err(e) = store_provider_doc(&state, created.id, &setting.extras).await {
        let _ = svc.delete(created.id).await;
        return Err(e.into());
    }
    log_key_source_change(&created, auth.user_id, &auth.username);
    oidc_audit(
        &state,
        &auth,
        AuditAction::SsoProviderCreated,
        created.id,
        &setting.name,
        json!({ "issuer_url": setting.issuer_url }),
    )
    .await;
    // The original answers a create with 200 (REQ-INTEGRATIONS-012).
    let row = existing_provider(&state, &setting.name).await?;
    Ok(Json(provider_document(&row)).into_response())
}

async fn update_provider(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> OidcResult<Json<Value>> {
    let mut doc = parse_object(&body)?;
    pin_name(&mut doc, &name)?;
    let setting = parse_provider(&doc)?;
    let existing = existing_provider(&state, &name).await?;

    // The organisation restriction of every mapping this API wrote, computed
    // before anything is written so a conflict leaves everything unchanged.
    let org = org_restriction(&setting.native_type, &setting.extras);
    let mut refiltered = Vec::new();
    for (id, claims) in sidecar_mappings(&state, existing.id).await? {
        refiltered.push((id, native_filters(&claims, org.as_deref())?));
    }

    let svc = CiOidcService::new(state.db.clone());
    let updated = svc
        .update(
            existing.id,
            UpdateCiOidcProviderRequest {
                name: None,
                provider_type: Some(setting.native_type.clone()),
                issuer_url: Some(setting.issuer_url.clone()),
                audience: setting.audience.clone(),
                is_enabled: None,
                key_source: None,
                static_jwks: None,
                token_ttl_secs: None,
            },
        )
        .await?;
    if let Some(previous) = &updated.previous_provider_type {
        log_provider_type_change(&updated.provider, previous, auth.user_id, &auth.username);
    }
    for (mapping_id, filters) in refiltered {
        svc.update_mapping(
            existing.id,
            mapping_id,
            UpdateCiOidcMappingRequest {
                name: None,
                priority: None,
                claim_filters: Some(filters),
                allowed_repo_ids: None,
                is_enabled: None,
                group_binding_ids: None,
            },
        )
        .await?;
    }
    store_provider_doc(&state, existing.id, &setting.extras).await?;
    oidc_audit(
        &state,
        &auth,
        AuditAction::SsoProviderUpdated,
        existing.id,
        &name,
        json!({ "issuer_url": setting.issuer_url }),
    )
    .await;
    Ok(Json(provider_document(
        &existing_provider(&state, &name).await?,
    )))
}

async fn delete_provider(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<StatusCode> {
    let row = existing_provider(&state, &name).await?;
    let deactivated = CiOidcService::new(state.db.clone()).delete(row.id).await?;
    revoke_refresh_tokens(&state, &deactivated).await;
    oidc_audit(
        &state,
        &auth,
        AuditAction::SsoProviderDeleted,
        row.id,
        &name,
        json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Identity mapping handlers
// ---------------------------------------------------------------------------

#[derive(Debug, serde::Deserialize)]
struct MappingQuery {
    project_key: Option<String>,
}

/// `?project_key=` limits the list to that project's mappings
/// (REQ-INTEGRATIONS-015).
async fn list_mappings(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(provider): Path<String>,
    Query(q): Query<MappingQuery>,
) -> AccessResult<Json<Value>> {
    let p = existing_provider(&state, &provider).await?;
    let project = q
        .project_key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty());
    let rows = arsenal_store::query_as::<_, MappingRow>(concat!(
        mapping_select!(),
        "WHERE m.provider_id = $1 AND ($2::text IS NULL OR s.doc->>'project_key' = $2) \
         ORDER BY m.priority, m.name"
    ))
    .bind(p.id)
    .bind(project)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(Value::Array(
        rows.iter().map(|r| mapping_document(r, &p.name)).collect(),
    )))
}

pub(crate) async fn get_mapping(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((provider, name)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    let p = existing_provider(&state, &provider).await?;
    let row = existing_mapping(&state, p.id, &name).await?;
    Ok(Json(mapping_document(&row, &p.name)))
}

/// A mapping's `project_key` must name an existing project.
async fn check_project(state: &SharedState, setting: &MappingSetting) -> AccessResult<()> {
    let Some(key) = setting.extras.get("project_key").and_then(Value::as_str) else {
        return Ok(());
    };
    let found: Option<i32> = arsenal_store::query_scalar("SELECT 1 FROM projects WHERE key = $1")
        .bind(key)
        .fetch_optional(&state.db)
        .await
        .map_err(db_err)?;
    found
        .map(|_| ())
        .ok_or_else(|| super::projects::project_not_found(key))
}

async fn create_mapping(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path(provider): Path<String>,
    body: Bytes,
) -> OidcResult<Response> {
    let setting = parse_mapping(&parse_object(&body)?)?;
    let p = existing_provider(&state, &provider).await?;
    check_project(&state, &setting).await?;
    let org = org_restriction(&p.provider_type, &object_doc(&p.doc));
    let filters = native_filters(&setting.claims, org.as_deref())?;
    if find_mapping(&state, p.id, &setting.name).await?.is_some() {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Identity mapping already exists. name: {}", setting.name),
        )
        .into());
    }
    let svc = CiOidcService::new(state.db.clone());
    let created = svc
        .create_mapping(
            p.id,
            CreateCiOidcMappingRequest {
                name: setting.name.clone(),
                priority: Some(setting.priority),
                claim_filters: filters,
                allowed_repo_ids: None,
                is_enabled: Some(true),
                group_binding_ids: None,
            },
        )
        .await?;
    if let Err(e) = store_mapping_doc(&state, created.id, &setting.extras).await {
        if let Ok(ids) = svc.delete_mapping(p.id, created.id).await {
            revoke_refresh_tokens(&state, &ids).await;
        }
        return Err(e.into());
    }
    oidc_audit(
        &state,
        &auth,
        AuditAction::SsoProviderUpdated,
        p.id,
        &p.name,
        json!({ "identity_mapping": setting.name, "change": "created" }),
    )
    .await;
    // The original answers a create with 200 (REQ-INTEGRATIONS-035).
    let row = existing_mapping(&state, p.id, &setting.name).await?;
    Ok(Json(mapping_document(&row, &p.name)).into_response())
}

async fn update_mapping(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path((provider, name)): Path<(String, String)>,
    body: Bytes,
) -> OidcResult<Json<Value>> {
    let mut doc = parse_object(&body)?;
    pin_name(&mut doc, &name)?;
    let setting = parse_mapping(&doc)?;
    let p = existing_provider(&state, &provider).await?;
    check_project(&state, &setting).await?;
    let org = org_restriction(&p.provider_type, &object_doc(&p.doc));
    let filters = native_filters(&setting.claims, org.as_deref())?;
    let existing = existing_mapping(&state, p.id, &name).await?;
    CiOidcService::new(state.db.clone())
        .update_mapping(
            p.id,
            existing.id,
            UpdateCiOidcMappingRequest {
                name: None,
                priority: Some(setting.priority),
                claim_filters: Some(filters),
                allowed_repo_ids: None,
                is_enabled: None,
                group_binding_ids: None,
            },
        )
        .await?;
    store_mapping_doc(&state, existing.id, &setting.extras).await?;
    oidc_audit(
        &state,
        &auth,
        AuditAction::SsoProviderUpdated,
        p.id,
        &p.name,
        json!({ "identity_mapping": name, "change": "updated" }),
    )
    .await;
    let row = existing_mapping(&state, p.id, &name).await?;
    Ok(Json(mapping_document(&row, &p.name)))
}

async fn delete_mapping(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    Path((provider, name)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    let p = existing_provider(&state, &provider).await?;
    let row = existing_mapping(&state, p.id, &name).await?;
    let deactivated = CiOidcService::new(state.db.clone())
        .delete_mapping(p.id, row.id)
        .await?;
    revoke_refresh_tokens(&state, &deactivated).await;
    oidc_audit(
        &state,
        &auth,
        AuditAction::SsoProviderUpdated,
        p.id,
        &p.name,
        json!({ "identity_mapping": name, "change": "deleted" }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Token exchange (anonymous)
// ---------------------------------------------------------------------------

/// Whether a JWKS holds a key with this `kid`.
pub fn jwks_has_kid(jwks: &Value, kid: &str) -> bool {
    jwks["keys"]
        .as_array()
        .is_some_and(|keys| keys.iter().any(|k| k["kid"].as_str() == Some(kid)))
}

/// A refused ID token is a `400` (REQ-INTEGRATIONS-016, ACCESS-046); other
/// failures keep their status.
fn exchange_error(e: AppError) -> OidcError {
    match e {
        AppError::Authentication(m) | AppError::Unauthorized(m) => bad_request(m).into(),
        other => other.into(),
    }
}

async fn exchange(State(state): State<SharedState>, body: Bytes) -> OidcResult<Json<Value>> {
    let req = parse_exchange(&body)?;
    let provider = find_provider(&state, &req.provider_name)
        .await?
        .ok_or_else(|| AccessError::new(StatusCode::NOT_FOUND, NO_INTEGRATION))?;
    // A token naming a key the issuer does not publish is refused by name,
    // before the native check (which tries the first discovery key instead).
    let svc = CiOidcService::new(state.db.clone());
    let native = svc.get(provider.id).await?;
    let kid = jsonwebtoken::decode_header(&req.subject_token)
        .ok()
        .and_then(|h| h.kid);
    if let (true, Some(kid)) = (native.is_enabled, kid) {
        let jwks = svc.provider_jwks(&native).await.unwrap_or_else(|e| {
            tracing::warn!(issuer = %native.issuer_url, error = %e,
                "compat oidc: issuer keys could not be fetched");
            json!({ "keys": [] })
        });
        if !jwks_has_kid(&jwks, &kid) {
            return Err(bad_request(UNKNOWN_KID).into());
        }
    }
    let (user, tokens, _claims) = exchange_assertion(&state, &req.subject_token, Some(provider.id))
        .await
        .map_err(exchange_error)?;
    Ok(Json(json!({
        "access_token": tokens.access_token,
        "token_type": "Bearer",
        "expires_in": tokens.expires_in,
        "issued_token_type": ACCESS_TOKEN_TYPE,
        "username": user.username,
    })))
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(TOKEN_PATH, post(exchange))
        .route(ENDPOINT, get(list_providers).post(create_provider))
        .route(
            "/access/api/v1/oidc/{name}",
            get(get_provider)
                .put(update_provider)
                .delete(delete_provider),
        )
        .route(
            "/access/api/v1/oidc/{name}/identity_mappings",
            get(list_mappings).post(create_mapping),
        )
        .route(
            "/access/api/v1/oidc/{name}/identity_mappings/{mapping}",
            get(get_mapping).put(update_mapping).delete(delete_mapping),
        )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn github() -> Map<String, Value> {
        obj(json!({
            "name": "gh", "issuer_url": "https://token.actions.githubusercontent.com",
            "provider_type": "GitHub", "audience": "aud", "organization": "example",
            "description": "d"
        }))
    }

    fn mapping() -> Map<String, Value> {
        obj(json!({
            "name": "m", "priority": 2, "claims": {"repository": "example/repo"},
            "token_spec": {"scope": "applied-permissions/groups:readers", "expires_in": 300}
        }))
    }

    fn status<T: std::fmt::Debug>(r: AccessResult<T>) -> StatusCode {
        r.unwrap_err().status
    }

    #[test]
    fn provider_types_map_onto_the_native_ones_never_kubernetes() {
        assert_eq!(native_provider_type("GitHub"), "github");
        assert_eq!(native_provider_type("GitHubEnterprise"), "github");
        assert_eq!(native_provider_type("GitLab"), "gitlab");
        assert_eq!(native_provider_type("Generic OpenID Connect"), "generic");
        assert_eq!(native_provider_type("Azure"), "generic");
        assert_eq!(native_provider_type("kubernetes"), "generic");
    }

    #[test]
    fn a_github_provider_keeps_the_jfrog_fields_aside() {
        let p = parse_provider(&github()).unwrap();
        assert_eq!(p.native_type, "github");
        assert_eq!(p.audience.as_deref(), Some("aud"));
        assert_eq!(p.organization.as_deref(), Some("example"));
        assert_eq!(p.extras["provider_type"], "GitHub");
        assert_eq!(p.extras["organization"], "example");
        assert!(!p.extras.contains_key("issuer_url"));
        assert!(!p.extras.contains_key("name"));
        assert_eq!(
            org_restriction(&p.native_type, &p.extras).as_deref(),
            Some("example")
        );
        // The restriction only applies to GitHub providers.
        assert_eq!(org_restriction("generic", &p.extras), None);
    }

    #[test]
    fn provider_documents_are_checked() {
        for key in [
            "name",
            "issuer_url",
            "provider_type",
            "organization",
            "audience",
        ] {
            let mut b = github();
            b.remove(key);
            assert_eq!(status(parse_provider(&b)), StatusCode::BAD_REQUEST, "{key}");
        }
        // A generic provider needs neither organisation nor audience.
        let generic = obj(json!({"name": "g", "issuer_url": "https://idp.example.com",
            "provider_type": "Generic OpenID Connect"}));
        assert!(parse_provider(&generic).is_ok());
        for bad in ["ftp://h", "not a url", "/relative", "javascript:x"] {
            let mut b = github();
            b.insert("issuer_url".into(), json!(bad));
            assert_eq!(status(parse_provider(&b)), StatusCode::BAD_REQUEST, "{bad}");
        }
        for bad in ["token", "a/b", ""] {
            let mut b = github();
            b.insert("name".into(), json!(bad));
            assert_eq!(status(parse_provider(&b)), StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn mappings_parse_claims_priority_and_token_spec() {
        let m = parse_mapping(&mapping()).unwrap();
        assert_eq!(m.name, "m");
        assert_eq!(m.priority, 2);
        assert_eq!(m.claims["repository"], "example/repo");
        assert_eq!(
            m.extras["token_spec"]["scope"],
            "applied-permissions/groups:readers"
        );
        assert!(!m.extras.contains_key("priority"));
        for (k, v) in [
            ("claims", json!(null)),
            ("claims", json!("x")),
            ("claims", json!({"": "x"})),
            ("project_key", json!("")),
            ("project_key", json!(3)),
            ("priority", json!(-1)),
            ("priority", json!("1")),
            ("token_spec", json!("scope")),
            ("name", json!("a/b")),
        ] {
            let mut b = mapping();
            b.insert(k.into(), v.clone());
            assert_eq!(
                status(parse_mapping(&b)),
                StatusCode::BAD_REQUEST,
                "{k}={v}"
            );
        }
    }

    #[test]
    fn mappings_keep_nested_claims_and_normalise_the_token_spec() {
        let mut b = mapping();
        b.insert(
            "claims".into(),
            json!({"sub": ["a", "b:*"], "custom": {"department": {"group": "build"}}}),
        );
        b.insert("project_key".into(), json!(" p1 "));
        b.insert(
            "token_spec".into(),
            json!({"scope": "applied-permissions/groups:readers", "expires_in": 300,
                   "resource_scope_pattern": "{{jfrog_scope}}", "resourceScopePattern": "x"}),
        );
        let m = parse_mapping(&b).unwrap();
        assert_eq!(m.claims["custom"]["department"]["group"], "build");
        assert_eq!(m.extras["project_key"], "p1");
        let spec = &m.extras["token_spec"];
        assert_eq!(spec["audience"], "*@*");
        assert_eq!(spec["self_revocable"], false);
        assert_eq!(spec["resource_scope_pattern"], "{{jfrog_scope}}");
        assert!(spec.get("resourceScopePattern").is_none());
        // No token_spec at all still answers the defaults.
        let mut b = mapping();
        b.remove("token_spec");
        let spec = &parse_mapping(&b).unwrap().extras["token_spec"];
        assert_eq!(spec["audience"], "*@*");
        assert!(spec.get("scope").is_none());
    }

    #[test]
    fn invalid_static_scopes_are_refused() {
        assert!(valid_scope("applied-permissions/user"));
        assert!(valid_scope(
            "applied-permissions/admin applied-permissions/groups:readers"
        ));
        assert!(valid_scope("applied-permissions/roles:p1:Developer"));
        assert!(valid_scope("artifact:generic-local:r,w system:metrics:r"));
        for bad in [
            "applied-permissions/admin applied-permissions/user",
            "{{jfrog_scope}}",
            "applied-permissions/groups:",
            "applied-permissions/roles:p1",
            "whatever",
            "Artifact:x:r",
        ] {
            assert!(!valid_scope(bad), "{bad}");
            let mut b = mapping();
            b.insert("token_spec".into(), json!({ "scope": bad }));
            let e = parse_mapping(&b).unwrap_err();
            assert_eq!(
                without_null_detail(e.body()),
                json!({"errors":[{"code":"BAD_REQUEST","message":INVALID_SCOPE}]})
            );
        }
    }

    #[test]
    fn provider_messages_and_flag_defaults() {
        let mut b = github();
        b.remove("organization");
        let e = parse_provider(&b).unwrap_err();
        assert_eq!(e.entries[0].message, GITHUB_NEEDS_ORG);
        let mut b = github();
        b.remove("issuer_url");
        let e = parse_provider(&b).unwrap_err();
        assert_eq!(e.entries[0].message, "issuer_url must not be blank");
        let row = ProviderRow {
            id: Uuid::nil(),
            name: "g".into(),
            provider_type: "generic".into(),
            issuer_url: "https://i".into(),
            audience: "a".into(),
            doc: Some(json!({"use_default_proxy": true})),
        };
        let d = provider_document(&row);
        assert_eq!(d["enable_permissive_configuration"], true);
        assert_eq!(d["use_default_proxy"], true);
    }

    #[test]
    fn error_bodies_drop_a_null_detail_only() {
        let e = OidcError(bad_request("x").and("y").with_detail("d"));
        assert_eq!(
            without_null_detail(e.0.body()),
            json!({"errors":[{"code":"BAD_REQUEST","message":"x"},
                             {"code":"BAD_REQUEST","message":"y","detail":"d"}]})
        );
        let resp =
            OidcError(AccessError::new(StatusCode::NOT_FOUND, NO_INTEGRATION)).into_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(matches!(
            exchange_error(AppError::Authentication("bad".into()))
                .0
                .status,
            StatusCode::BAD_REQUEST
        ));
        assert_eq!(
            exchange_error(AppError::NotFound("x".into())).0.status,
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn kid_lookup() {
        let jwks = json!({"keys":[{"kid":"a","kty":"RSA"}]});
        assert!(jwks_has_kid(&jwks, "a"));
        assert!(!jwks_has_kid(&jwks, "b"));
        assert!(!jwks_has_kid(&json!({}), "a"));
    }

    #[test]
    fn the_organization_becomes_a_claim_filter() {
        let claims = obj(json!({"repository": "example/repo"}));
        let f = native_filters(&claims, Some("example")).unwrap();
        assert_eq!(f["repository_owner"], "example");
        assert_eq!(f["repository"], "example/repo");
        // No organisation: the claims as they are.
        assert_eq!(native_filters(&claims, None).unwrap(), json!(claims));
        // The same organisation named explicitly is fine; another is refused.
        let same = obj(json!({"repository_owner": "example"}));
        assert!(native_filters(&same, Some("example")).is_ok());
        let other = obj(json!({"repository_owner": "evil"}));
        assert_eq!(
            status(native_filters(&other, Some("example"))),
            StatusCode::BAD_REQUEST
        );
        let any = obj(json!({"repository_owner": ["example", "evil"]}));
        assert_eq!(
            status(native_filters(&any, Some("example"))),
            StatusCode::BAD_REQUEST
        );
    }

    /// A syntactically valid unsigned JWT (`{"alg":"RS256"}.{}.sig`).
    const JWT: &str = "eyJhbGciOiJSUzI1NiJ9.e30.c2ln";

    #[test]
    fn an_unparsable_subject_token_is_a_400_before_any_lookup() {
        let body = |t: &str| {
            serde_json::to_vec(&json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token_type": ID_TOKEN_TYPE,
                "subject_token": t, "provider_name": "gh"
            }))
            .unwrap()
        };
        for bad in ["not.a.jwt", "", "abc", "a.b", "a.b.c.d"] {
            assert_eq!(
                status(parse_exchange(&body(bad))),
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }
        let ok = parse_exchange(&body(JWT)).unwrap();
        assert_eq!(ok.provider_name, "gh");
        assert_eq!(ok.subject_token, JWT);
    }

    #[test]
    fn exchange_bodies_are_checked() {
        for b in [
            json!({"subject_token": JWT}),
            json!({"subject_token": JWT, "provider_name": "gh", "grant_type": "password"}),
            json!({"subject_token": JWT, "provider_name": "gh",
                   "subject_token_type": "urn:ietf:params:oauth:token-type:access_token"}),
            json!({"provider_name": "gh"}),
            json!([1]),
        ] {
            let raw = serde_json::to_vec(&b).unwrap();
            assert_eq!(status(parse_exchange(&raw)), StatusCode::BAD_REQUEST, "{b}");
        }
        assert_eq!(status(parse_exchange(b"{")), StatusCode::BAD_REQUEST);
        // The grant and token type may be omitted.
        let minimal = serde_json::to_vec(&json!({"subject_token": JWT, "provider_name": "gh"}));
        assert!(parse_exchange(&minimal.unwrap()).is_ok());
    }

    #[test]
    fn documents_put_native_values_over_the_sidecar() {
        let p = ProviderRow {
            id: Uuid::nil(),
            name: "gh".into(),
            provider_type: "github".into(),
            issuer_url: "https://i".into(),
            audience: "aud".into(),
            doc: Some(json!({"provider_type": "GitHub", "audience": "stale", "organization": "o"})),
        };
        let d = provider_document(&p);
        assert_eq!(d["provider_type"], "GitHub");
        assert_eq!(d["audience"], "aud");
        assert_eq!(d["organization"], "o");
        // A natively created provider answers its native type.
        let native = ProviderRow { doc: None, ..p };
        assert_eq!(provider_document(&native)["provider_type"], "github");

        let m = MappingRow {
            id: Uuid::nil(),
            name: "m".into(),
            priority: 3,
            claim_filters: json!({"repository": "r", "repository_owner": "o"}),
            doc: Some(json!({"claims": {"repository": "r"}, "priority": 9})),
        };
        let d = mapping_document(&m, "gh");
        assert_eq!(d["claims"], json!({"repository": "r"}));
        assert_eq!(d["priority"], 3);
        assert_eq!(d["provider_name"], "gh");
        let native = MappingRow { doc: None, ..m };
        assert_eq!(
            mapping_document(&native, "gh")["claims"]["repository_owner"],
            "o"
        );
    }

    #[test]
    fn put_may_not_rename() {
        let mut d = obj(json!({}));
        pin_name(&mut d, "a").unwrap();
        assert_eq!(d["name"], "a");
        let mut d = obj(json!({"name": " a "}));
        assert!(pin_name(&mut d, "a").is_ok());
        let mut d = obj(json!({"name": "b"}));
        assert_eq!(status(pin_name(&mut d, "a")), StatusCode::BAD_REQUEST);
    }
}
