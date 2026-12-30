//! The access-token API, `/access/api/v1/tokens` (REQ-SECURITY-034..039), and
//! the minting core it shares with the legacy `api/security/token` endpoint
//! ([`super::tokens`], REQ-SECURITY-040).
//!
//! A token is the fork's own JWT pair: the access token is an access JWT whose
//! lifetime is the requested `expires_in`, and `token_id` is the pair's session
//! family. So expiry is the JWT's `exp` (401 once past, REQ-SECURITY-037),
//! revoking is the native sign-out of the family, and the refresh grant is the
//! native rotation ([`AuthService::refresh_tokens`]): the new pair inherits the
//! original's scope ceiling and repository allow-list, and the used refresh
//! token stops working (REQ-SECURITY-038). `compat_access_tokens` records what
//! the JWT does not carry (requested scope, description, group narrowing,
//! reference token) for the list and revoke endpoints.
//!
//! Scopes:
//! - `applied-permissions/user` (default): the subject's own rights, never
//!   wider than the credential that asked;
//! - `applied-permissions/admin`: only an admin may ask, only for an admin;
//! - `applied-permissions/groups:<g>[,<g>]` (and the legacy
//!   `member-of-groups:<g>`): the token holds only what those groups are
//!   granted, not the user's own grants (DEEP-REPO-079). The native gates know
//!   no "group-only" principal, so the narrowing is expressed as the token's
//!   repository allow-list (the repositories the groups hold a grant on) and an
//!   action ceiling (the actions the groups hold on *every* one of them). That
//!   is exact or narrower, never wider; path-scoped targets are narrowed the
//!   same way by [`narrowed_groups`], which the compat content layer asks.
//!
//! A reference token (`include_reference_token`) is a native API token with
//! the same ceiling, allow-list and expiry, revoked with the JWT.
//!
//! A refreshable token's refresh token is an opaque single-use secret
//! ([`super::access::refresh`], REQ-ACCESS-036): a refresh revokes the old
//! token and mints a new one (new `token_id`) with the same ceiling and
//! lifetime, never past the chain's cap (a token-authenticated self-mint stays
//! within its credential's expiry). A refresh JWT of a native session still
//! rotates natively. `expires_in: 0` (no expiry) gets the maximum lifetime
//! ([`MAX_TTL_SECS`], or the API-token expiry policy's maximum).

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use arsenal_store::StorePool;
use axum::{
    body::{to_bytes, Body},
    extract::{Path, Request, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get},
    Extension, Json, Router,
};
use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::error::AppError;
use crate::services::auth_service::{AuthService, TokenPair};
use crate::services::token_service::has_admin_wildcard;

use super::auth::{CompatPrincipal, CredentialRejected, AUTH_REQUIRED, BAD_CREDENTIALS};
use super::error::{AccessError, ArtifactoryError};

/// The access-token endpoint.
pub const ACCESS_TOKENS_ENDPOINT: &str = "/access/api/v1/tokens";

/// Lifetime of a token that asks for none, or for `0` (no expiry): one year.
pub const MAX_TTL_SECS: i64 = 365 * 24 * 3600;

/// Request bodies are small forms; anything larger is refused.
const MAX_BODY: usize = 64 * 1024;

/// Persistence threshold (REQ-ACCESS-032): a token living less than this,
/// neither refreshable nor with a reference token, is stateless to the
/// metadata reads (`404`, not listed).
pub const PERSIST_THRESHOLD_SECS: i64 = 3 * 3600;

/// Whether a token's metadata is served by the list and `GET <id>`
/// (`force` = minted with `force_revocable`).
pub fn is_persisted(
    refreshable: bool,
    reference: bool,
    force: bool,
    ttl_secs: Option<i64>,
) -> bool {
    refreshable || reference || force || ttl_secs.is_none_or(|t| t >= PERSIST_THRESHOLD_SECS)
}

/// Revocability threshold (REQ-ACCESS-035): a persisted, non-refreshable
/// token living less than this cannot be revoked unless minted with
/// `force_revocable`.
pub const REVOCABLE_THRESHOLD_SECS: i64 = 6 * 3600;

/// Whether `DELETE <id>` may revoke the token. A stateless token (not
/// [`is_persisted`]) keeps the earlier behaviour and is revocable: the
/// refusal is limited to the case the spec names.
pub fn is_revocable(
    refreshable: bool,
    reference: bool,
    force: bool,
    ttl_secs: Option<i64>,
) -> bool {
    !is_persisted(refreshable, reference, force, ttl_secs)
        || refreshable
        || force
        || ttl_secs.is_none_or(|t| t >= REVOCABLE_THRESHOLD_SECS)
}

/// [`is_persisted`] as a SQL predicate over `compat_access_tokens t`, plus
/// "not expired" (a token past its `exp` has no metadata either). The
/// interval is [`PERSIST_THRESHOLD_SECS`] (pinned by a unit test).
macro_rules! persisted_live_sql {
    () => {
        "(t.refreshable OR t.reference_token_id IS NOT NULL OR t.force_revocable \
         OR t.expires_at IS NULL \
         OR EXTRACT(EPOCH FROM (t.expires_at - t.issued_at)) >= 10800) \
         AND (t.expires_at IS NULL OR t.expires_at > now())"
    };
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(ACCESS_TOKENS_ENDPOINT, get(list).post(create_or_refresh))
        .route(
            &format!("{ACCESS_TOKENS_ENDPOINT}/{{id}}"),
            delete(revoke).get(get_one),
        )
}

// ------------------------------------------------------------- request ----

/// The token request fields, from a form or a JSON body. Values are kept as
/// strings: JSON numbers and booleans are accepted in their text form.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TokenFields(HashMap<String, String>);

impl TokenFields {
    pub fn from_pairs<I: IntoIterator<Item = (String, String)>>(pairs: I) -> Self {
        Self(pairs.into_iter().collect())
    }

    fn from_json(value: &Value) -> Result<Self, ArtifactoryError> {
        let obj = value
            .as_object()
            .ok_or_else(|| ArtifactoryError::bad_request("Expected a JSON object"))?;
        Ok(Self(
            obj.iter()
                .filter_map(|(k, v)| {
                    let text = match v {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        Value::Bool(b) => b.to_string(),
                        _ => return None,
                    };
                    Some((k.clone(), text))
                })
                .collect(),
        ))
    }

    /// A non-blank field.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(|v| v.trim()).filter(|v| !v.is_empty())
    }
}

/// Read a form or JSON body into [`TokenFields`].
async fn read_fields(request: Request) -> Result<TokenFields, ArtifactoryError> {
    let is_json = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"));
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a token request is a small form, capped at MAX_BODY
    let bytes = to_bytes(request.into_body(), MAX_BODY)
        .await
        .map_err(|_| ArtifactoryError::bad_request("Request body too large"))?;
    if is_json {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(TokenFields::default());
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|e| ArtifactoryError::bad_request(format!("Invalid JSON body: {e}")))?;
        return TokenFields::from_json(&value);
    }
    let pairs: Vec<(String, String)> = serde_urlencoded::from_bytes(&bytes)
        .map_err(|e| ArtifactoryError::bad_request(format!("Invalid form body: {e}")))?;
    Ok(TokenFields::from_pairs(pairs))
}

/// Which permissions the token applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    User,
    Admin,
    Groups(Vec<String>),
    /// A scope of [`crate::compat::access::tokens_ext`] (plan task 4.1).
    Extra(crate::compat::access::tokens_ext::ExtraScope),
}

/// A validated create request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MintRequest {
    pub username: Option<String>,
    pub applied: Applied,
    /// The scope reported back.
    pub scope: String,
    /// Requested lifetime in seconds; `None` or `0` = the maximum.
    pub expires_in: Option<i64>,
    pub refreshable: bool,
    pub reference: bool,
    /// `force_revocable`: revocable (and persisted) even when short-lived.
    pub force_revocable: bool,
    pub description: Option<String>,
    pub audience: Option<String>,
}

/// What a validated body asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grant {
    Create(MintRequest),
    Refresh(String),
}

pub fn parse_bool(field: &str, value: Option<&str>) -> Result<bool, ArtifactoryError> {
    match value {
        None => Ok(false),
        Some(v) if v.eq_ignore_ascii_case("true") => Ok(true),
        Some(v) if v.eq_ignore_ascii_case("false") => Ok(false),
        Some(v) => Err(ArtifactoryError::bad_request(format!(
            "Invalid value for {field}: {v}"
        ))),
    }
}

/// `expires_in`: a non-negative whole number of seconds.
pub fn parse_expires_in(value: Option<&str>) -> Result<Option<i64>, ArtifactoryError> {
    let Some(v) = value else { return Ok(None) };
    match v.parse::<i64>() {
        Ok(n) if n >= 0 => Ok(Some(n)),
        _ => Err(ArtifactoryError::bad_request(format!(
            "Invalid value for expires_in: {v}"
        ))),
    }
}

/// A comma-separated group list, quotes tolerated (`groups:"a","b"`).
fn group_list(list: &str) -> Result<Vec<String>, ArtifactoryError> {
    let groups: Vec<String> = list
        .split(',')
        .map(|g| g.trim().trim_matches('"').trim().to_string())
        .filter(|g| !g.is_empty())
        .collect();
    if groups.is_empty() {
        return Err(ArtifactoryError::bad_request("Empty group list in scope"));
    }
    Ok(groups)
}

/// Parse an access-API scope (`applied-permissions/...`). Parts other than
/// one applied-permissions part are refused, never ignored into a wider token.
pub fn parse_access_scope(scope: Option<&str>) -> Result<(Applied, String), ArtifactoryError> {
    let Some(scope) = scope else {
        return Ok((Applied::User, "applied-permissions/user".into()));
    };
    let mut applied = None;
    for part in scope.split_whitespace() {
        let parsed = match part {
            "applied-permissions/user" => Applied::User,
            "applied-permissions/admin" => Applied::Admin,
            p => match p.strip_prefix("applied-permissions/groups:") {
                Some(list) => Applied::Groups(group_list(list)?),
                None => match crate::compat::access::tokens_ext::parse_extra(p) {
                    Some(extra) => Applied::Extra(extra?),
                    None => {
                        return Err(ArtifactoryError::bad_request(format!(
                            "Unsupported scope: {p}"
                        )))
                    }
                },
            },
        };
        if applied.replace(parsed).is_some() {
            return Err(ArtifactoryError::bad_request(
                "Only one applied-permissions scope may be given",
            ));
        }
    }
    let applied = applied.unwrap_or(Applied::User);
    Ok((applied, scope.trim().to_string()))
}

/// Parse a legacy scope (`member-of-groups:*|<g>[,<g>]`, optionally `api:*`).
pub fn parse_legacy_scope(scope: Option<&str>) -> Result<(Applied, String), ArtifactoryError> {
    let Some(scope) = scope else {
        return Ok((Applied::User, super::tokens::DEFAULT_SCOPE.into()));
    };
    let mut applied = Applied::User;
    for part in scope.split_whitespace() {
        match part {
            "api:*" | "member-of-groups:*" => {}
            p => match p.strip_prefix("member-of-groups:") {
                Some(list) => applied = Applied::Groups(group_list(list)?),
                None => {
                    return Err(ArtifactoryError::bad_request(format!(
                        "Unsupported scope: {p}"
                    )))
                }
            },
        }
    }
    Ok((applied, scope.trim().to_string()))
}

/// Validate an access-API body without touching the database.
pub fn validate(fields: &TokenFields) -> Result<Grant, ArtifactoryError> {
    if let Some(m) = crate::compat::later::access_rules::scope_too_long(fields.get("scope")) {
        return Err(ArtifactoryError::bad_request(m));
    }
    let expires_in = parse_expires_in(fields.get("expires_in"))?;
    let refreshable = parse_bool("refreshable", fields.get("refreshable"))?;
    let reference = parse_bool(
        "include_reference_token",
        fields.get("include_reference_token"),
    )?;
    let force_revocable = parse_bool("force_revocable", fields.get("force_revocable"))?;
    match fields.get("grant_type") {
        Some("refresh_token") => fields
            .get("refresh_token")
            .map(|t| Grant::Refresh(t.to_string()))
            .ok_or_else(|| ArtifactoryError::bad_request("Missing refresh_token")),
        None | Some("client_credentials") => {
            let (applied, scope) = parse_access_scope(fields.get("scope"))?;
            Ok(Grant::Create(MintRequest {
                username: fields.get("username").map(str::to_string),
                applied,
                scope,
                expires_in,
                refreshable,
                reference,
                force_revocable,
                description: fields.get("description").map(str::to_string),
                audience: fields.get("audience").map(str::to_string),
            }))
        }
        Some(other) => Err(ArtifactoryError::bad_request(format!(
            "Unsupported grant_type: {other}"
        ))),
    }
}

// ------------------------------------------------------------- ceiling ----

/// Map native permission actions to the API-token scopes that let a token
/// use them. `annotate` and `admin` map to nothing (fail closed).
fn scopes_for_actions(actions: &BTreeSet<String>) -> Vec<String> {
    let mut scopes = Vec::new();
    if actions.contains("read") {
        scopes.push("read:artifacts".to_string());
        scopes.push("read:repositories".to_string());
    }
    if actions.contains("write") {
        scopes.push("write:artifacts".to_string());
    }
    if actions.contains("delete") {
        scopes.push("delete:artifacts".to_string());
    }
    scopes
}

/// The ceiling of a group-narrowed token from the groups' repository grants
/// (`(repo, actions)` rows): the repositories granted, and the actions held
/// on every one of them.
pub fn group_ceiling(rows: &[(Uuid, Vec<String>)]) -> (Vec<String>, Vec<Uuid>) {
    let mut per_repo: HashMap<Uuid, BTreeSet<String>> = HashMap::new();
    for (repo, actions) in rows {
        per_repo
            .entry(*repo)
            .or_default()
            .extend(actions.iter().cloned());
    }
    let mut common: Option<BTreeSet<String>> = None;
    for actions in per_repo.values() {
        common = Some(match common {
            None => actions.clone(),
            Some(c) => c.intersection(actions).cloned().collect(),
        });
    }
    let mut repos: Vec<Uuid> = per_repo.into_keys().collect();
    repos.sort();
    (scopes_for_actions(&common.unwrap_or_default()), repos)
}

fn wildcard(scopes: &[String]) -> bool {
    has_admin_wildcard(scopes)
}

/// Intersect two action ceilings (`None` = unrestricted).
pub fn intersect_scopes(a: Option<Vec<String>>, b: Option<Vec<String>>) -> Option<Vec<String>> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) if wildcard(&a) => Some(b),
        (Some(a), Some(b)) if wildcard(&b) => Some(a),
        (Some(a), Some(b)) => Some(a.into_iter().filter(|s| b.contains(s)).collect()),
    }
}

/// Intersect two repository allow-lists (`None` = unrestricted).
pub fn intersect_repos(a: Option<Vec<Uuid>>, b: Option<Vec<Uuid>>) -> Option<Vec<Uuid>> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) => Some(a.into_iter().filter(|r| b.contains(r)).collect()),
    }
}

/// The lifetime to mint: the request (0/absent = max), capped by the max,
/// by the expiry policy's maximum and by the presenting credential.
pub fn effective_ttl(
    requested: Option<i64>,
    policy_max_secs: Option<i64>,
    credential_exp: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> i64 {
    let mut ttl = requested.filter(|s| *s > 0).unwrap_or(MAX_TTL_SECS);
    ttl = ttl.min(MAX_TTL_SECS);
    if let Some(max) = policy_max_secs {
        ttl = ttl.min(max);
    }
    if let Some(exp) = credential_exp {
        ttl = ttl.min((exp - now).num_seconds());
    }
    ttl.max(1)
}

// ---------------------------------------------------------------- mint ----

/// The caller's presented secret: the Bearer token or the Basic password.
pub fn presented_secret(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, rest) = value.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        return Some(super::access::reference::native_or_self(rest.trim()));
    }
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(rest.trim())
        .ok()?;
    let decoded = String::from_utf8(decoded).ok()?;
    decoded
        .split_once(':')
        .map(|(_, pw)| super::access::reference::native_or_self(pw))
}

/// The calling credential, as far as minting needs it.
pub struct Caller<'a> {
    pub ext: &'a AuthExtension,
    /// Authenticated by a password (or the encrypted password): no expiry cap.
    pub password_equivalent: bool,
    pub secret: Option<String>,
}

/// A minted token.
pub struct Minted {
    pub pair: TokenPair,
    pub token_id: Uuid,
    pub expires_in: i64,
    pub reference_token: Option<String>,
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    AppError::Database(e.to_string()).into()
}

/// The expiry of the credential the caller presented, or `Err(403)` when it
/// cannot be determined (fail closed: a token must not outlive its source).
async fn credential_expiry(
    auth: &AuthService,
    caller: &Caller<'_>,
) -> Result<Option<DateTime<Utc>>, ArtifactoryError> {
    if caller.password_equivalent {
        return Ok(None);
    }
    let refuse = || ArtifactoryError::forbidden("The presented credential cannot mint a token");
    let secret = caller.secret.as_deref().ok_or_else(refuse)?;
    if caller.ext.iat_ms.is_some() {
        let claims = auth.validate_access_token(secret).map_err(|_| refuse())?;
        return Ok(DateTime::<Utc>::from_timestamp(claims.exp, 0));
    }
    if caller.ext.is_api_token {
        let v = auth
            .validate_api_token(secret)
            .await
            .map_err(|_| refuse())?;
        return Ok(v.expires_at);
    }
    Err(refuse())
}

/// Whether `name` names the caller: its username, or its user id (`jf atc`
/// sends the JWT's `sub`, the user's UUID; tools task 1.5).
pub fn names_caller(name: &str, username: &str, user_id: Uuid) -> bool {
    name == username || Uuid::parse_str(name).is_ok_and(|id| id == user_id)
}

/// The active user whose id `name` is, if `name` is a UUID.
async fn user_by_id(db: &StorePool, name: &str) -> Result<Option<Uuid>, ArtifactoryError> {
    let Ok(id) = Uuid::parse_str(name) else {
        return Ok(None);
    };
    arsenal_store::query_scalar("SELECT id FROM users WHERE id = $1 AND is_active")
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(db_err)
}

/// The groups a token for another user may create (or extend) a transient
/// user with: only a group scope ever does (plan 4.2, REQ-ACCESS-033).
fn transient_groups(applied: &Applied) -> Option<&[String]> {
    match applied {
        Applied::Groups(g) => Some(g.as_slice()),
        _ => None,
    }
}

/// The repository grants (`permissions` rows) of the named groups; `400` for
/// an unknown group.
async fn group_grants(
    db: &StorePool,
    groups: &[String],
) -> Result<Vec<(Uuid, Vec<String>)>, ArtifactoryError> {
    let known: Vec<String> =
        arsenal_store::query_scalar("SELECT name FROM groups WHERE name = ANY($1)")
            .bind(groups)
            .fetch_all(db)
            .await
            .map_err(db_err)?;
    // An unknown group grants nothing; the original issues the token anyway
    // (REQ-LATER-MISC-030 issues a 500-character scope of an unknown group).
    let groups: Vec<String> = groups
        .iter()
        .filter(|g| known.contains(g))
        .cloned()
        .collect();
    arsenal_store::query_as(
        "SELECT p.target_id, p.actions FROM permissions p JOIN groups g ON g.id = p.principal_id \
         WHERE p.principal_type = 'group' AND p.target_type = 'repository' AND g.name = ANY($1)",
    )
    .bind(&groups)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

async fn member_groups(db: &StorePool, user_id: Uuid) -> Result<Vec<String>, ArtifactoryError> {
    arsenal_store::query_scalar(
        "SELECT g.name FROM groups g JOIN user_group_members m ON m.group_id = g.id \
         WHERE m.user_id = $1",
    )
    .bind(user_id)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The maximum lifetime the API-token expiry policy allows, if enforced.
pub async fn policy_max_secs(state: &SharedState) -> Option<i64> {
    let (policy, _) = crate::services::token_expiry_policy::effective_policy(
        &state.db,
        state.config.api_token_expiry_policy,
    )
    .await;
    policy
        .require_expiration
        .then_some(policy.max_days.saturating_mul(86_400))
}

/// Mint a token for `req` on behalf of `caller`.
pub async fn mint(
    state: &SharedState,
    caller: &Caller<'_>,
    req: &MintRequest,
) -> Result<Minted, ArtifactoryError> {
    let auth = AuthService::new(state.db.clone(), Arc::new(state.config.clone()));
    let ext = caller.ext;
    // Subject: the caller, or (admin only) another user.
    let subject_id = match req.username.as_deref() {
        None => ext.user_id,
        // The caller's name, or its user id (`jf atc` sends the JWT's `sub`).
        Some(name) if names_caller(name, &ext.username, ext.user_id) => ext.user_id,
        // Minting for another user hands out that user's rights, so only an
        // instance-wide admin may (not a repository-restricted admin token).
        Some(name) if !super::auth::is_unscoped_admin(ext) => {
            return Err(ArtifactoryError::forbidden(format!(
                "User {} may not create a token for {name}",
                ext.username
            )))
        }
        // Another user named by id (`jf atc` sends the JWT's `sub`), else
        // by name; a group scope may name a transient (unknown) user (plan
        // 4.2).
        Some(name) => match user_by_id(&state.db, name).await? {
            Some(id) => id,
            None => {
                crate::compat::access::transient::subject(
                    &state.db,
                    name,
                    transient_groups(&req.applied),
                )
                .await?
            }
        },
    };
    let for_self = subject_id == ext.user_id;
    let subject = auth.load_active_user(subject_id).await?;
    // The caller's own ceiling applies only to a token for itself; an admin
    // minting for another user hands out that user's rights.
    let (mut scopes, mut repos): (Option<Vec<String>>, Option<Vec<Uuid>>) = if for_self {
        (ext.scopes.clone(), ext.allowed_repo_ids.clone().into())
    } else {
        (None, None)
    };
    let mut groups = None;
    match &req.applied {
        Applied::User => {}
        Applied::Admin => {
            if !ext.is_admin {
                return Err(ArtifactoryError::forbidden(
                    "Only an admin may create a token with the admin scope",
                ));
            }
            if !subject.is_admin {
                return Err(ArtifactoryError::bad_request(format!(
                    "User {} is not an admin",
                    subject.username
                )));
            }
        }
        Applied::Groups(names) => {
            let grants = group_grants(&state.db, names).await?;
            if !ext.is_admin {
                let mine = member_groups(&state.db, ext.user_id).await?;
                if let Some(g) = names.iter().find(|g| !mine.contains(g)) {
                    return Err(ArtifactoryError::forbidden(format!(
                        "User {} is not a member of group {g}",
                        ext.username
                    )));
                }
            }
            let (g_scopes, g_repos) = group_ceiling(&grants);
            scopes = intersect_scopes(scopes, Some(g_scopes));
            repos = intersect_repos(repos, Some(g_repos));
            groups = Some(names.clone());
        }
        Applied::Extra(extra) => {
            let (x_scopes, x_repos) =
                crate::compat::access::tokens_ext::ceiling(&state.db, ext, subject.id, extra)
                    .await?;
            scopes = intersect_scopes(scopes, Some(x_scopes));
            repos = intersect_repos(repos, Some(x_repos));
        }
    }
    let credential_exp = if for_self {
        credential_expiry(&auth, caller).await?
    } else {
        None
    };
    let now = Utc::now();
    let policy_max = policy_max_secs(state).await;
    let ttl = effective_ttl(req.expires_in, policy_max, credential_exp, now);
    let pair = auth.generate_tokens_with_scope_ttl(
        &subject,
        scopes.clone(),
        repos.clone(),
        Duration::seconds(ttl),
    )?;
    // jfbus scp (wave rest)
    let mut pair = super::later::jfbus::stamp_scp(&state.config.jwt_secret, pair, &req.scope)?;
    // REQ-ACCESS-036: a refreshable token hands out an opaque, single-use
    // secret, never the native refresh JWT (whose jti is not even recorded,
    // so the native rotation refuses it); the chain is capped (refresh.rs).
    let refresh = req.refreshable.then(|| {
        let (secret, hash) = crate::compat::access::refresh::new_secret();
        pair.refresh_token = secret;
        let cap = crate::compat::access::refresh::chain_cap(
            for_self,
            caller.password_equivalent,
            credential_exp,
            policy_max,
            now,
        );
        (hash, cap)
    });
    let token_id = auth
        .validate_access_token(&pair.access_token)?
        .family_id
        .ok_or_else(|| ArtifactoryError::from(AppError::Internal("token without family".into())))?;
    let reference = if req.reference {
        Some(mint_reference(&auth, &state.db, subject.id, token_id, &scopes, &repos, ttl).await?)
    } else {
        None
    };
    arsenal_store::query(
        "INSERT INTO compat_access_tokens (token_id, user_id, scope, groups, description, \
         audience, refreshable, reference_token_id, issued_at, expires_at, force_revocable, \
         refresh_hash, cap_at, ceiling_scopes, ceiling_repos) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
    )
    .bind(token_id)
    .bind(subject.id)
    .bind(&req.scope)
    .bind(&groups)
    .bind(&req.description)
    .bind(&req.audience)
    .bind(req.refreshable)
    .bind(reference.as_ref().map(|(_, id)| *id))
    .bind(now)
    .bind(now + Duration::seconds(ttl))
    .bind(req.force_revocable)
    .bind(refresh.as_ref().map(|(h, _)| h.clone()))
    .bind(refresh.as_ref().and_then(|(_, c)| *c))
    .bind(&scopes)
    .bind(&repos)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Minted {
        pair,
        token_id,
        expires_in: ttl,
        reference_token: reference.map(|(t, _)| t),
    })
}

/// A native API token with the JWT's ceiling, allow-list and expiry.
async fn mint_reference(
    auth: &AuthService,
    db: &StorePool,
    user_id: Uuid,
    token_id: Uuid,
    scopes: &Option<Vec<String>>,
    repos: &Option<Vec<Uuid>>,
    ttl: i64,
) -> Result<(String, Uuid), ArtifactoryError> {
    let scopes = scopes.clone().unwrap_or_else(|| vec!["*".to_string()]);
    let days = (ttl + 86_399) / 86_400;
    let minted = auth
        .generate_api_token_with_policy(
            user_id,
            &format!("artifactory-reference-{token_id}"),
            scopes,
            Some(days),
        )
        .await?;
    arsenal_store::query("UPDATE api_tokens SET expires_at = $2 WHERE id = $1")
        .bind(minted.id)
        .bind(Utc::now() + Duration::seconds(ttl))
        .execute(db)
        .await
        .map_err(db_err)?;
    if let Some(repos) = repos {
        for repo in repos {
            arsenal_store::query(
                "INSERT INTO api_token_repositories (token_id, repo_id) VALUES ($1, $2)",
            )
            .bind(minted.id)
            .bind(repo)
            .execute(db)
            .await
            .map_err(db_err)?;
        }
        // An empty allow-list must mean "nothing", not "unrestricted".
        arsenal_store::query("UPDATE api_tokens SET repository_restricted = true WHERE id = $1")
            .bind(minted.id)
            .execute(db)
            .await
            .map_err(db_err)?;
    }
    // REQ-ACCESS-031: handed out in the 64-character reference spelling.
    let reference = super::access::reference::encode(&minted.token).ok_or_else(|| {
        ArtifactoryError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "reference token: unexpected native shape",
        )
    })?;
    Ok((reference, minted.id))
}

/// Refresh a pair through the native rotation.
pub async fn refresh(
    state: &SharedState,
    refresh_token: &str,
) -> Result<(TokenPair, Option<Uuid>, Option<String>), ArtifactoryError> {
    let auth = AuthService::new(state.db.clone(), Arc::new(state.config.clone()));
    let (_user, pair) = auth
        .refresh_tokens(refresh_token)
        .await
        .map_err(|_| ArtifactoryError::bad_request("Invalid refresh token"))?;
    let family = auth
        .validate_access_token(&pair.access_token)
        .ok()
        .and_then(|c| c.family_id);
    let mut scope = None;
    if let Some(family) = family {
        // R46/N3: a revoked compat token is never stretched; its pair is
        // refused even if the native rotation let it through.
        let stretched: Option<String> = arsenal_store::query_scalar(
            "UPDATE compat_access_tokens SET expires_at = \
             GREATEST(expires_at, now() + make_interval(secs => $2)) \
             WHERE token_id = $1 AND revoked_at IS NULL RETURNING scope",
        )
        .bind(family)
        .bind(pair.expires_in as f64)
        .fetch_optional(&state.db)
        .await
        .map_err(db_err)?;
        let known: bool = match stretched {
            Some(_) => true,
            None => arsenal_store::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM compat_access_tokens WHERE token_id = $1)",
            )
            .bind(family)
            .fetch_one(&state.db)
            .await
            .map_err(db_err)?,
        };
        scope = refreshed_scope(stretched, known)?;
    }
    Ok((pair, family, scope))
}

/// The scope a refreshed pair reports, from the stretch UPDATE's row
/// (`stretched`, live compat tokens only) and whether the family is a compat
/// token at all (`known`). A compat token whose row did not come back is
/// revoked: refused (R46/N3). A native session family has no row and keeps
/// the default scope.
fn refreshed_scope(
    stretched: Option<String>,
    known: bool,
) -> Result<Option<String>, ArtifactoryError> {
    match (stretched, known) {
        (Some(scope), _) => Ok(Some(scope)),
        (None, true) => Err(ArtifactoryError::bad_request("Invalid refresh token")),
        (None, false) => Ok(None),
    }
}

/// The response body (DEEP-REST-064, DEEP-REPO-041..050).
pub fn token_body(
    pair: &TokenPair,
    expires_in: i64,
    refreshable: bool,
    scope: &str,
    token_id: Option<Uuid>,
    reference: Option<&str>,
) -> Value {
    let mut body = json!({
        "access_token": pair.access_token,
        "expires_in": expires_in,
        "scope": scope,
        "token_type": "Bearer",
    });
    if let Some(id) = token_id {
        body["token_id"] = json!(id);
    }
    if refreshable {
        body["refresh_token"] = json!(pair.refresh_token);
    }
    if let Some(r) = reference {
        body["reference_token"] = json!(r);
    }
    body
}

pub fn token_response(body: Value) -> Response {
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(body),
    )
        .into_response()
}

// -------------------------------------------------------------- handlers ----

fn access_err(e: ArtifactoryError) -> AccessError {
    let mut msgs = e.messages.into_iter();
    let first = msgs.next().unwrap_or_default();
    msgs.fold(AccessError::new(e.status, first), AccessError::and)
}

/// Whether the caller authenticated with a password rather than a token.
pub fn is_password_caller(ext: &AuthExtension) -> bool {
    !ext.is_api_token && ext.iat_ms.is_none()
}

async fn create_or_refresh(
    State(state): State<SharedState>,
    Extension(principal): Extension<CompatPrincipal>,
    rejected: Option<Extension<CredentialRejected>>,
    request: Request<Body>,
) -> Result<Response, AccessError> {
    let secret = presented_secret(request.headers());
    let fields = read_fields(request).await.map_err(access_err)?;
    match validate(&fields).map_err(access_err)? {
        Grant::Refresh(token) if crate::compat::access::refresh::is_opaque(&token) => {
            let policy_max = policy_max_secs(&state).await;
            let r = crate::compat::access::refresh::refresh(&state, &token, policy_max)
                .await
                .map_err(access_err)?;
            Ok(token_response(token_body(
                &r.pair,
                r.expires_in,
                true,
                &r.scope,
                Some(r.token_id),
                None,
            )))
        }
        Grant::Refresh(token) => {
            let (pair, id, scope) = refresh(&state, &token).await.map_err(access_err)?;
            let scope = scope.unwrap_or_else(|| "applied-permissions/user".into());
            Ok(token_response(token_body(
                &pair,
                pair.expires_in as i64,
                true,
                &scope,
                id,
                None,
            )))
        }
        Grant::Create(mut req) => {
            let ext = match principal.user() {
                Some(ext) => ext,
                None if rejected.is_some() => {
                    return Err(AccessError::new(StatusCode::UNAUTHORIZED, BAD_CREDENTIALS))
                }
                None => return Err(AccessError::new(StatusCode::UNAUTHORIZED, AUTH_REQUIRED)),
            };
            let caller = Caller {
                ext,
                password_equivalent: is_password_caller(ext),
                secret,
            };
            // REQ-ACCESS-037: no `expires_in` asks for the configured default.
            if req.expires_in.is_none() {
                req.expires_in =
                    Some(crate::compat::access::token_config::default_expiry(&state.db).await);
            }
            let m = mint(&state, &caller, &req).await.map_err(access_err)?;
            Ok(token_response(token_body(
                &m.pair,
                m.expires_in,
                req.refreshable,
                &req.scope,
                Some(m.token_id),
                m.reference_token.as_deref(),
            )))
        }
    }
}

fn authenticated(principal: &CompatPrincipal) -> Result<&AuthExtension, AccessError> {
    principal
        .user()
        .ok_or_else(|| AccessError::new(StatusCode::UNAUTHORIZED, AUTH_REQUIRED))
}

#[derive(arsenal_store::FromRow)]
struct TokenRow {
    token_id: Uuid,
    username: String,
    scope: String,
    description: Option<String>,
    audience: Option<String>,
    refreshable: bool,
    issued_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
}

/// Audience reported for a token minted without one.
const DEFAULT_AUDIENCE: &str = "*@*";

fn row_json(r: &TokenRow) -> Value {
    let mut m = Map::new();
    m.insert("token_id".into(), json!(r.token_id));
    m.insert("issuer".into(), json!("jfac@artifact-keeper"));
    m.insert(
        "subject".into(),
        json!(format!("jfac@artifact-keeper/users/{}", r.username)),
    );
    if let Some(exp) = r.expires_at {
        m.insert("expiry".into(), json!(exp.timestamp()));
    }
    m.insert("issued_at".into(), json!(r.issued_at.timestamp()));
    m.insert(
        "audience".into(),
        json!(r.audience.as_deref().unwrap_or(DEFAULT_AUDIENCE)),
    );
    m.insert("refreshable".into(), json!(r.refreshable));
    m.insert("scope".into(), json!(r.scope));
    if let Some(d) = &r.description {
        m.insert("description".into(), json!(d));
    }
    Value::Object(m)
}

macro_rules! token_row_select {
    () => {
        "SELECT t.token_id, u.username, t.scope, t.description, \
     t.audience, t.refreshable, t.issued_at, t.expires_at \
     FROM compat_access_tokens t JOIN users u ON u.id = t.user_id"
    };
}

/// `GET /access/api/v1/tokens`: the persisted, live tokens
/// ([`is_persisted`]); an admin sees every user's, anyone else their own.
async fn list(
    State(state): State<SharedState>,
    Extension(principal): Extension<CompatPrincipal>,
) -> Result<Response, AccessError> {
    let ext = authenticated(&principal)?;
    let tokens = listed_tokens(&state.db, ext)
        .await
        .map_err(AccessError::from)?;
    Ok(Json(json!({ "tokens": tokens })).into_response())
}

/// The token metadata `ext` may list: the persisted, live tokens
/// ([`is_persisted`]), every user's for an unscoped admin, else the caller's
/// own. Shared by `GET /access/api/v1/tokens` and the legacy
/// `GET /artifactory/api/security/token` (REQ-ACCESS-038); never the value.
pub async fn listed_tokens(db: &StorePool, ext: &AuthExtension) -> Result<Vec<Value>, AppError> {
    let rows: Vec<TokenRow> = arsenal_store::query_as(concat!(
        token_row_select!(),
        " WHERE t.revoked_at IS NULL AND ",
        persisted_live_sql!(),
        " AND ($1 OR t.user_id = $2) ORDER BY t.issued_at"
    ))
    .bind(sees_every_token(ext))
    .bind(ext.user_id)
    .fetch_all(db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(rows.iter().map(row_json).collect())
}

/// `GET /access/api/v1/tokens/<id>`: the token's details to its owner or an
/// admin; `404` for an unknown, revoked, expired, stateless (short, no
/// reference, not refreshable: REQ-ACCESS-032) or someone else's token.
///
/// The hosted original was observed answering `404` here even for a live
/// token, but the terraform provider reads the token back through this call
/// and drops a `404` resource from state, so the "second plan is empty" of
/// REQ-TF-009 needs it served.
async fn get_one(
    State(state): State<SharedState>,
    Extension(principal): Extension<CompatPrincipal>,
    Path(id): Path<String>,
) -> Result<Response, AccessError> {
    let ext = authenticated(&principal)?;
    let not_found = || AccessError::new(StatusCode::NOT_FOUND, format!("Token not found: {id}"));
    let token_id = Uuid::parse_str(&id).map_err(|_| not_found())?;
    let row: Option<TokenRow> = arsenal_store::query_as(concat!(
        token_row_select!(),
        " WHERE t.token_id = $1 AND t.revoked_at IS NULL AND ",
        persisted_live_sql!(),
        " AND ($2 OR t.user_id = $3)"
    ))
    .bind(token_id)
    .bind(sees_every_token(ext))
    .bind(ext.user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| AccessError::from(AppError::Database(e.to_string())))?;
    let row = row.ok_or_else(not_found)?;
    Ok(Json(row_json(&row)).into_response())
}

/// Whether `ext` may list, read and revoke every user's tokens: an
/// instance-wide admin only. A repository-restricted admin token binds its
/// restriction ahead of admin (R3) and sees its own user's tokens alone.
fn sees_every_token(ext: &AuthExtension) -> bool {
    super::auth::is_unscoped_admin(ext)
}

/// Clock-skew margin past a revoked token's `exp` before its revocation
/// row may be pruned.
const REVOCATION_MARGIN_SECS: i64 = 3600;

/// How long the `session_family_revocations` row of a revoked compat token
/// must live, as a SQL scalar over the family id `$1`: past the token's own
/// `exp` (the family's latest-expiring access JWT), or, when that is unknown,
/// past the longest lifetime a compat token can be minted with; NULL when the
/// family is not a compat token. Folded by
/// `AuthService::record_session_family_revocation` into its `INSERT` with
/// `GREATEST` (which ignores NULL), so the native row is written with the
/// compat horizon in one statement (R43/B2).
pub fn family_horizon_sql() -> String {
    format!(
        "(SELECT COALESCE(c.expires_at, now() + interval '{MAX_TTL_SECS} seconds') \
         + interval '{REVOCATION_MARGIN_SECS} seconds' \
         FROM compat_access_tokens c WHERE c.token_id = $1)"
    )
}

/// Hook of `AuthService::record_session_family_revocation`, run in its
/// transaction for every revocation of a session family (compat `DELETE`,
/// native logout, refresh replay): when the family is a compat access token,
/// mark it revoked. The revocation row's horizon comes from
/// [`family_horizon_sql`] in the same transaction. A native session family is
/// left alone.
pub async fn mark_family_revoked(
    conn: &mut arsenal_store::StoreConnection,
    family_id: Uuid,
) -> Result<(), AppError> {
    arsenal_store::query(
        "UPDATE compat_access_tokens SET revoked_at = COALESCE(revoked_at, now()) \
         WHERE token_id = $1",
    )
    .bind(family_id)
    .execute(conn)
    .await
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

/// Owner, reference API token, refreshable, force_revocable and lifetime
/// (seconds) of a token about to be revoked.
type RevokeRow = (Uuid, Option<Uuid>, bool, bool, Option<i64>);

/// `DELETE /access/api/v1/tokens/<id>`: the owner or an admin revokes it.
async fn revoke(
    State(state): State<SharedState>,
    Extension(principal): Extension<CompatPrincipal>,
    Path(id): Path<String>,
) -> Result<Response, AccessError> {
    let ext = authenticated(&principal)?;
    let not_found = || AccessError::new(StatusCode::NOT_FOUND, "Token not found");
    let token_id = Uuid::parse_str(&id).map_err(|_| not_found())?;
    let db_error = |e: arsenal_store::Error| AccessError::from(AppError::Database(e.to_string()));
    // R43/B3: nothing is marked until the end. The reference API token goes
    // first, then the family revocation, whose transaction sets `revoked_at`
    // last; a step that fails leaves the token listed and a repeated DELETE
    // finishes the job instead of answering 404.
    let row: Option<RevokeRow> = arsenal_store::query_as(
        "SELECT user_id, reference_token_id, refreshable, force_revocable, \
         EXTRACT(EPOCH FROM (expires_at - issued_at))::bigint \
         FROM compat_access_tokens \
         WHERE token_id = $1 AND revoked_at IS NULL AND ($2 OR user_id = $3)",
    )
    .bind(token_id)
    .bind(sees_every_token(ext))
    .bind(ext.user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(db_error)?;
    let (owner, reference, refreshable, force, ttl) = row.ok_or_else(not_found)?;
    // REQ-ACCESS-035: a persisted, short, non-refreshable token without
    // `force_revocable` stays valid until it expires.
    if !is_revocable(refreshable, reference.is_some(), force, ttl) {
        return Err(AccessError::new(
            StatusCode::BAD_REQUEST,
            format!("Token {token_id} is not revocable"),
        ));
    }
    let auth = AuthService::new(state.db.clone(), Arc::new(state.config.clone()));
    if let Some(reference) = reference {
        match auth.revoke_api_token(reference, owner).await {
            // NotFound: already revoked by an earlier, half-failed DELETE.
            Ok(()) | Err(AppError::NotFound(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    // Records the family revocation until `exp` and marks the row revoked.
    auth.revoke_refresh_token_family(token_id)
        .await
        .map_err(AccessError::from)?;
    Ok((StatusCode::OK, "Token revoked").into_response())
}

// ----------------------------------------------------- content narrowing ----

/// The groups a group-narrowed token presented as `secret` is limited to, or
/// `None` for any other credential. Asked by the compat content layer so a
/// path-scoped target granted to the user (not to the groups) does not apply.
/// Only ever narrows: an unknown or foreign secret yields `None`, which leaves
/// the native decision (already bounded by the token's own ceiling) alone.
pub async fn narrowed_groups(
    db: &StorePool,
    auth: &AuthService,
    secret: &str,
) -> Option<Vec<String>> {
    if let Ok(claims) = auth.validate_access_token(secret) {
        let family = claims.family_id?;
        return arsenal_store::query_scalar::<_, Option<Vec<String>>>(
            "SELECT groups FROM compat_access_tokens WHERE token_id = $1",
        )
        .bind(family)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .flatten();
    }
    let secret = super::access::reference::native_or_self(secret);
    let prefix = AuthService::api_token_prefix(&secret)?;
    arsenal_store::query_scalar::<_, Option<Vec<String>>>(
        "SELECT c.groups FROM compat_access_tokens c JOIN api_tokens a \
         ON a.id = c.reference_token_id WHERE a.token_prefix = $1 AND a.revoked_at IS NULL \
         AND c.groups IS NOT NULL LIMIT 1",
    )
    .bind(prefix)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten()
}

/// Whether the access-token endpoint should see a rejected credential as
/// anonymous (the refresh grant needs no valid credential).
pub fn is_access_token_endpoint(method: &axum::http::Method, path: &str) -> bool {
    method == axum::http::Method::POST && path.trim_end_matches('/') == ACCESS_TOKENS_ENDPOINT
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    #[test]
    fn a_refresh_of_a_revoked_compat_token_is_refused() {
        // Live compat token: its stored scope.
        assert_eq!(
            refreshed_scope(Some("applied-permissions/admin".into()), true).unwrap(),
            Some("applied-permissions/admin".into())
        );
        // Compat row exists but the stretch skipped it (revoked): refused.
        let e = refreshed_scope(None, true).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        // Native session family, no compat row: default scope.
        assert_eq!(refreshed_scope(None, false).unwrap(), None);
    }

    use super::*;

    #[test]
    fn only_an_unrestricted_admin_sees_every_token() {
        use crate::models::access_scope::AccessScope;
        let admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        };
        assert!(sees_every_token(&admin));
        let restricted = AuthExtension {
            allowed_repo_ids: AccessScope::Restricted(vec![Uuid::new_v4()]),
            ..admin.clone()
        };
        assert!(!sees_every_token(&restricted));
        let user = AuthExtension {
            is_admin: false,
            ..admin
        };
        assert!(!sees_every_token(&user));
    }

    fn fields(pairs: &[(&str, &str)]) -> TokenFields {
        TokenFields::from_pairs(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())))
    }

    #[test]
    fn the_revocation_horizon_outlives_the_tokens_own_expiry() {
        let sql = family_horizon_sql();
        // Past `exp`, or the longest compat lifetime when `exp` is unknown,
        // plus the clock-skew margin; scoped to the family id of the insert.
        assert!(sql.contains("COALESCE(c.expires_at, now() + interval '31536000 seconds')"));
        assert!(sql.contains("+ interval '3600 seconds'"));
        assert!(sql.contains("WHERE c.token_id = $1)"));
        assert!(
            sql.starts_with('(') && sql.ends_with(')'),
            "a scalar subquery"
        );
    }

    #[test]
    fn identity_and_project_role_scopes_are_parsed_unknown_ones_refused() {
        use crate::compat::access::tokens_ext::ExtraScope;
        let (applied, scope) = parse_access_scope(Some("system:identities:r")).unwrap();
        assert_eq!(applied, Applied::Extra(ExtraScope::IdentitiesRead));
        assert_eq!(scope, "system:identities:r");
        let (applied, _) =
            parse_access_scope(Some("applied-permissions/roles:p1:Developer")).unwrap();
        assert_eq!(
            applied,
            Applied::Extra(ExtraScope::ProjectRoles {
                project: "p1".into(),
                roles: vec!["Developer".into()],
            })
        );
        for refused in [
            "system:identities:w",
            "system:*",
            "applied-permissions/roles:p1",
            "applied-permissions/user system:identities:r",
            "applied-permissions/roles:p1:Viewer applied-permissions/admin",
        ] {
            assert!(parse_access_scope(Some(refused)).is_err(), "{refused}");
        }
    }

    #[test]
    fn an_extra_ceiling_never_widens_the_callers_own() {
        // A self-mint by a token limited to reads keeps only what both allow.
        let own = Some(vec!["read:artifacts".to_string()]);
        assert_eq!(
            intersect_scopes(own, Some(vec!["system:identities:r".into()])),
            Some(vec![])
        );
        // The identity scope carries an empty allow-list: no repository at all.
        let repo = Uuid::new_v4();
        assert_eq!(intersect_repos(None, Some(vec![])), Some(vec![]));
        assert_eq!(
            intersect_repos(Some(vec![repo]), Some(vec![])),
            Some(vec![])
        );
    }

    #[test]
    fn default_create_is_a_user_token() {
        let Grant::Create(r) = validate(&fields(&[("username", "u")])).unwrap() else {
            panic!()
        };
        assert_eq!(r.applied, Applied::User);
        assert_eq!(r.scope, "applied-permissions/user");
        assert_eq!(r.username.as_deref(), Some("u"));
        assert!(!r.refreshable && !r.reference);
        assert_eq!(r.expires_in, None);
    }

    #[test]
    fn json_numbers_and_booleans_are_read() {
        let v = json!({"username":"u","expires_in":600,"refreshable":true,
                       "include_reference_token":true,"scope":"applied-permissions/admin",
                       "nested":{"x":1}});
        let f = TokenFields::from_json(&v).unwrap();
        let Grant::Create(r) = validate(&f).unwrap() else {
            panic!()
        };
        assert_eq!(r.expires_in, Some(600));
        assert!(r.refreshable && r.reference);
        assert_eq!(r.applied, Applied::Admin);
        assert!(TokenFields::from_json(&json!([1])).is_err());
    }

    #[test]
    fn bad_expires_in_and_flags_are_400() {
        for f in [
            fields(&[("expires_in", "abc")]),
            fields(&[("expires_in", "-5")]),
            fields(&[("refreshable", "yes")]),
            fields(&[("grant_type", "password")]),
            fields(&[("grant_type", "refresh_token")]),
            fields(&[(
                "scope",
                "applied-permissions/user applied-permissions/admin",
            )]),
            fields(&[("scope", "system:metrics:r")]),
            fields(&[("scope", "applied-permissions/groups:")]),
        ] {
            assert_eq!(validate(&f).unwrap_err().status, StatusCode::BAD_REQUEST);
        }
        assert_eq!(parse_expires_in(Some("0")).unwrap(), Some(0));
    }

    #[test]
    fn refresh_grant_carries_the_token() {
        let f = fields(&[("grant_type", "refresh_token"), ("refresh_token", "r")]);
        assert_eq!(validate(&f).unwrap(), Grant::Refresh("r".into()));
    }

    #[test]
    fn only_a_group_scope_may_name_a_transient_user() {
        let g = Applied::Groups(vec!["readers".into()]);
        assert_eq!(transient_groups(&g), Some(&["readers".to_string()][..]));
        for other in [
            Applied::User,
            Applied::Admin,
            Applied::Extra(crate::compat::access::tokens_ext::ExtraScope::IdentitiesRead),
        ] {
            assert_eq!(transient_groups(&other), None);
        }
    }

    #[test]
    fn group_scopes_parse_in_both_spellings() {
        let (a, s) = parse_access_scope(Some("applied-permissions/groups:\"a\",b")).unwrap();
        assert_eq!(a, Applied::Groups(vec!["a".into(), "b".into()]));
        assert_eq!(s, "applied-permissions/groups:\"a\",b");
        let (a, _) = parse_legacy_scope(Some("api:* member-of-groups:readers")).unwrap();
        assert_eq!(a, Applied::Groups(vec!["readers".into()]));
        let (a, s) = parse_legacy_scope(None).unwrap();
        assert_eq!((a, s.as_str()), (Applied::User, "member-of-groups:*"));
        assert!(parse_legacy_scope(Some("applied-permissions/admin")).is_err());
    }

    #[test]
    fn group_ceiling_is_the_actions_held_everywhere() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let rows = vec![
            (a, vec!["read".into()]),
            (a, vec!["write".into()]),
            (b, vec!["read".into(), "delete".into()]),
        ];
        let (scopes, mut repos) = group_ceiling(&rows);
        assert_eq!(scopes, vec!["read:artifacts", "read:repositories"]);
        repos.sort();
        let mut want = vec![a, b];
        want.sort();
        assert_eq!(repos, want);
        let (scopes, repos) = group_ceiling(&[]);
        assert!(scopes.is_empty() && repos.is_empty());
        let (scopes, _) = group_ceiling(&[(a, vec!["annotate".into(), "admin".into()])]);
        assert!(scopes.is_empty());
    }

    #[test]
    fn ceilings_intersect_and_never_widen() {
        let s = |v: &[&str]| Some(v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(intersect_scopes(None, s(&["a"])), s(&["a"]));
        assert_eq!(intersect_scopes(s(&["*"]), s(&["a"])), s(&["a"]));
        assert_eq!(intersect_scopes(s(&["a", "b"]), s(&["b", "c"])), s(&["b"]));
        assert_eq!(intersect_scopes(None, None), None);
        let (x, y) = (Uuid::new_v4(), Uuid::new_v4());
        assert_eq!(
            intersect_repos(Some(vec![x, y]), Some(vec![y])),
            Some(vec![y])
        );
        assert_eq!(intersect_repos(None, Some(vec![])), Some(vec![]));
    }

    #[test]
    fn ttl_is_capped_by_policy_and_credential() {
        let now = Utc::now();
        assert_eq!(effective_ttl(Some(600), None, None, now), 600);
        assert_eq!(effective_ttl(None, None, None, now), MAX_TTL_SECS);
        assert_eq!(effective_ttl(Some(0), Some(86_400), None, now), 86_400);
        assert_eq!(
            effective_ttl(Some(600), None, Some(now + Duration::seconds(100)), now),
            100
        );
        assert_eq!(
            effective_ttl(Some(600), None, Some(now - Duration::seconds(5)), now),
            1
        );
    }

    #[test]
    fn presented_secret_reads_bearer_and_basic() {
        let mut h = HeaderMap::new();
        assert_eq!(presented_secret(&h), None);
        h.insert(header::AUTHORIZATION, "Bearer abc".parse().unwrap());
        assert_eq!(presented_secret(&h).as_deref(), Some("abc"));
        let v = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("u:p:w")
        );
        h.insert(header::AUTHORIZATION, v.parse().unwrap());
        assert_eq!(presented_secret(&h).as_deref(), Some("p:w"));
        h.insert(header::AUTHORIZATION, "Digest x".parse().unwrap());
        assert_eq!(presented_secret(&h), None);
    }

    #[test]
    fn presented_secret_reads_a_reference_token_as_its_native_token() {
        let native = "0123abcd_00112233445566778899aabbccddeeff";
        let reference = super::super::access::reference::encode(native).unwrap();
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            format!("Bearer {reference}").parse().unwrap(),
        );
        assert_eq!(presented_secret(&h).as_deref(), Some(native));
        let v = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("u:{reference}"))
        );
        h.insert(header::AUTHORIZATION, v.parse().unwrap());
        assert_eq!(presented_secret(&h).as_deref(), Some(native));
    }

    #[test]
    fn body_shape() {
        let pair = TokenPair {
            access_token: "a".into(),
            refresh_token: "r".into(),
            expires_in: 1800,
        };
        let id = Uuid::new_v4();
        let b = token_body(
            &pair,
            600,
            true,
            "applied-permissions/user",
            Some(id),
            Some("ref"),
        );
        assert_eq!(b["expires_in"], 600);
        assert_eq!(b["token_id"], json!(id));
        assert_eq!(b["refresh_token"], "r");
        assert_eq!(b["reference_token"], "ref");
        let b = token_body(&pair, 600, false, "s", None, None);
        assert!(b.get("refresh_token").is_none() && b.get("token_id").is_none());
    }

    #[test]
    fn listed_rows_name_the_subject() {
        let r = TokenRow {
            token_id: Uuid::nil(),
            username: "alice".into(),
            scope: "applied-permissions/user".into(),
            description: Some("d".into()),
            audience: None,
            refreshable: true,
            issued_at: Utc::now(),
            expires_at: Some(Utc::now()),
        };
        let v = row_json(&r);
        assert!(v["subject"].as_str().unwrap().ends_with("/users/alice"));
        assert!(v["expiry"].is_number() && v.get("scope").is_some());
        assert_eq!(v["description"], "d");
        assert_eq!(v["audience"], DEFAULT_AUDIENCE);
        assert!(v.get("access_token").is_none());
    }

    #[test]
    fn short_plain_tokens_are_stateless_others_persisted() {
        assert!(!is_persisted(false, false, false, Some(600)));
        assert!(!is_persisted(
            false,
            false,
            false,
            Some(PERSIST_THRESHOLD_SECS - 1)
        ));
        assert!(is_persisted(
            false,
            false,
            false,
            Some(PERSIST_THRESHOLD_SECS)
        ));
        assert!(is_persisted(false, false, false, None));
        assert!(is_persisted(true, false, false, Some(600)));
        assert!(is_persisted(false, true, false, Some(600)));
        assert!(is_persisted(false, false, true, Some(600)));
        let sql = persisted_live_sql!();
        // The store evaluates `EXTRACT(EPOCH FROM (a - b))`; a timestamp
        // difference compared with an `interval` fails there ("invalid or
        // missing float"), which turned every token list into a 500.
        assert!(sql.contains(&format!(
            "EXTRACT(EPOCH FROM (t.expires_at - t.issued_at)) >= {PERSIST_THRESHOLD_SECS}"
        )));
        assert!(!sql.contains("interval"));
        assert!(sql.contains("expires_at > now()"));
        assert!(sql.contains("t.force_revocable"));
    }

    #[test]
    fn short_persisted_tokens_need_force_revocable_or_refresh() {
        let short = Some(600);
        // persisted by its reference token, short, not refreshable: refused
        assert!(!is_revocable(false, true, false, short));
        assert!(!is_revocable(
            false,
            false,
            false,
            Some(REVOCABLE_THRESHOLD_SECS - 1)
        ));
        // force_revocable, refreshable, long or unlimited: revocable
        assert!(is_revocable(false, true, true, short));
        assert!(is_revocable(false, false, true, short));
        assert!(is_revocable(true, false, false, short));
        assert!(is_revocable(
            false,
            false,
            false,
            Some(REVOCABLE_THRESHOLD_SECS)
        ));
        assert!(is_revocable(false, true, false, None));
        // stateless (short plain) tokens keep the earlier revocation
        assert!(is_revocable(false, false, false, short));
    }

    #[test]
    fn force_revocable_is_read_and_validated() {
        let Grant::Create(req) = validate(&fields(&[("force_revocable", "true")])).unwrap() else {
            panic!("expected a create grant")
        };
        assert!(req.force_revocable);
        let Grant::Create(req) = validate(&fields(&[])).unwrap() else {
            panic!("expected a create grant")
        };
        assert!(!req.force_revocable);
        assert!(validate(&fields(&[("force_revocable", "maybe")])).is_err());
    }

    #[test]
    fn errors_keep_status_and_messages() {
        let e = access_err(ArtifactoryError::forbidden("no").and("again"));
        assert_eq!(e.status, StatusCode::FORBIDDEN);
        assert_eq!(e.entries.len(), 2);
    }

    #[test]
    fn password_callers_are_recognised() {
        let mut ext = AuthExtension::default();
        assert!(is_password_caller(&ext));
        ext.iat_ms = Some(1);
        assert!(!is_password_caller(&ext));
        assert!(is_access_token_endpoint(
            &axum::http::Method::POST,
            "/access/api/v1/tokens/"
        ));
        assert!(!is_access_token_endpoint(
            &axum::http::Method::GET,
            ACCESS_TOKENS_ENDPOINT
        ));
    }
}
