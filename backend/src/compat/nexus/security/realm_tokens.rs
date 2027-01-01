//! Package token realms (REQ-NEXUS-SECURITY-053, 054, 055, 056).
//!
//! Nexus lets package clients authenticate with a per-user, per-realm key
//! instead of the account password: `DockerToken`, `NpmToken`, `ConanToken`
//! (and the other bearer realms) as `Authorization: Bearer <Realm>.<uuid>`,
//! `NuGetApiKey` as the raw uuid in `X-NuGet-ApiKey`. The key is stable: it
//! is one row of `nexus_realm_tokens` (migration 647) per user and realm,
//! issued again as the same value, deleted by an npm logout and replaced by a
//! NuGet key reset.
//!
//! A key is accepted only:
//! - in the exact form (`Bearer` in this case, one word after it);
//! - on the content URL space (`/repository/...`), never on the REST API;
//! - on a repository of the realm's own format;
//! - while the realm is in the active list (N4.6) and the user is active.
//!
//! The native format handlers behind the dispatcher authenticate from the
//! request headers themselves, so a request resolved through a realm key is
//! forwarded with a short-lived native access token in its place
//! ([`resolve`]).
//!
//! The token routes:
//! - docker `GET /repository/<r>/v2/token` → `{"token":"DockerToken.<uuid>"}`;
//!   an unauthenticated docker request gets the `Bearer realm=...` challenge
//!   (`BASIC` with `forceBasicAuth`);
//! - npm `PUT /-/user/org.couchdb.user:<u>` (credentials in the body, the
//!   token issued even while the realm is inactive), `GET /-/whoami`,
//!   `DELETE /-/user/token/<token>` (needs the repository `delete` action);
//! - NuGet `POST /service/rest/wonderland/authenticate` (a short-lived,
//!   single-use ticket) and `GET|DELETE /service/rest/internal/nuget-api-key`;
//! - Conan `GET /{v1,v2}/users/authenticate` (the token as text) and
//!   `/users/check_credentials` (the user id).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Router,
};
use base64::Engine;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::api::middleware::auth::{
    try_resolve_auth_outcome, AuthExtension, AuthOutcome, ExtractedToken,
};
use crate::api::SharedState;
use crate::compat::nexus::auth::{unauthorized, NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::{NexusError, ValidationEntry};
use crate::compat::nexus::sealed::{self, lookup_id};
use crate::models::access_scope::AccessScope;
use crate::models::user::User;
use crate::services::auth_service::AuthService;

use super::realms;

pub const WONDERLAND_AUTHENTICATE: &str = "/service/rest/wonderland/authenticate";
pub const NUGET_API_KEY: &str = "/service/rest/internal/nuget-api-key";

pub const DOCKER: &str = "DockerToken";
pub const NPM: &str = "NpmToken";
pub const CONAN: &str = "ConanToken";
pub const NUGET: &str = "NuGetApiKey";

/// The realms presented as `Bearer <Realm>.<uuid>`, with the Nexus format
/// whose content routes accept them.
const BEARER_REALMS: [(&str, &str); 8] = [
    (ANSIBLE, "ansiblegalaxy"),
    (CONAN, "conan"),
    (DOCKER, "docker"),
    ("HuggingFaceToken", "huggingface"),
    (NPM, "npm"),
    ("OciBearerToken", "docker"),
    (PUB, "pub"),
    ("TerraformToken", "terraform"),
];

/// The `DockerToken` key handed to a caller without credentials while
/// anonymous access is on. Nexus gives every anonymous caller the same
/// token; presented back it means "anonymous", never a user. A fixed
/// name-based uuid, so it survives restarts and needs no stored row.
pub fn anonymous_docker_key() -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_OID, b"arsenal:nexus:DockerToken:anonymous")
}

/// The NuGet API-key header.
pub const NUGET_HEADER: &str = "x-nuget-apikey";

/// How long a wonderland ticket is valid.
const TICKET_TTL: Duration = Duration::from_secs(120);
/// At most this many outstanding tickets (oldest dropped first).
const TICKET_CAP: usize = 10_000;

/// The docker `401`/`403` body.
pub const DOCKER_UNAUTHORIZED: &str = r#"{"errors":[{"code":"UNAUTHORIZED","message":"access to the requested resource is not authorized","detail":null}]}"#;
/// The BASIC challenge of a `forceBasicAuth` docker repository.
const BASIC_CHALLENGE: &str = "BASIC realm=\"Arsenal\"";

// ------------------------------------------------------------ shared state

static AUTH_SERVICE: OnceLock<Arc<AuthService>> = OnceLock::new();

/// The authentication service the token routes verify passwords and mint
/// native tokens with (set once, by the Nexus router).
pub fn install(auth_service: Arc<AuthService>) {
    let _ = AUTH_SERVICE.set(auth_service);
}

fn auth_service(state: &SharedState) -> Arc<AuthService> {
    AUTH_SERVICE
        .get_or_init(|| {
            Arc::new(AuthService::new(
                state.db.clone(),
                Arc::new(state.config.clone()),
            ))
        })
        .clone()
}

// ------------------------------------------------------------- credentials

/// A realm credential found on a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealmKey {
    pub realm: &'static str,
    pub key: Uuid,
}

/// The Nexus format whose routes accept `realm`'s keys.
pub fn format_of(realm: &str) -> Option<&'static str> {
    if realm == NUGET {
        return Some("nuget");
    }
    BEARER_REALMS
        .iter()
        .find(|(r, _)| *r == realm)
        .map(|(_, f)| *f)
}

/// A canonical (hyphenated, lower-case) uuid.
fn parse_key(s: &str) -> Option<Uuid> {
    let key = Uuid::parse_str(s).ok()?;
    (key.hyphenated().to_string() == s).then_some(key)
}

/// `Bearer <Realm>.<uuid>` in exactly this form: the scheme as written, one
/// space, one word, a known bearer realm.
pub fn parse_bearer(value: &str) -> Option<RealmKey> {
    let token = value.strip_prefix("Bearer ")?;
    let (realm, key) = token.split_once('.')?;
    // terraform's `v1/api/token` hands its realm's keys out under this name.
    let realm = if realm == "TerraformBearerToken" {
        "TerraformToken"
    } else {
        realm
    };
    let realm = BEARER_REALMS.iter().find(|(r, _)| *r == realm)?.0;
    Some(RealmKey {
        realm,
        key: parse_key(key)?,
    })
}

/// The realm credential of `headers`: a realm bearer in `Authorization`,
/// else (no `Authorization` at all) an `X-NuGet-ApiKey` uuid.
pub fn credential(headers: &HeaderMap) -> Option<RealmKey> {
    match headers.get(header::AUTHORIZATION) {
        Some(v) => parse_bearer(v.to_str().ok()?),
        None => {
            let key = headers.get(NUGET_HEADER)?.to_str().ok()?.trim();
            Some(RealmKey {
                realm: NUGET,
                key: parse_key(key)?,
            })
        }
    }
}

/// The throttle key of a request's `X-NuGet-ApiKey` (FMT-A-087): failures
/// with one key are counted like a Basic username's, under a name no
/// username can take.
pub fn nuget_throttle_key(headers: &HeaderMap) -> Option<String> {
    let key = headers.get(NUGET_HEADER)?.to_str().ok()?.trim();
    (!key.is_empty()).then(|| format!("\u{0}nuget-api-key:{}", key.to_ascii_lowercase()))
}

/// The realm a request was authenticated through (request extension).
#[derive(Debug, Clone, Copy)]
pub struct ViaRealm(pub &'static str);

/// What [`resolve`] decided for a realm credential.
pub enum Resolution {
    /// Not a realm credential of an active realm: resolve as usual.
    NotMine,
    /// A key that does not authenticate (unknown, inactive realm or user).
    Invalid,
    /// The anonymous `DockerToken` ([`anonymous_docker_key`]): no
    /// credential, the caller runs as the anonymous user if that is on.
    Anonymous,
    /// The user, the native access token to forward in its place and the
    /// realm.
    User(AuthExtension, String, ViaRealm),
}

/// Resolve the realm credential of `headers`, if any. `X-NuGet-ApiKey` is
/// ignored while `NuGetApiKey` is inactive; a realm bearer of an inactive
/// realm is refused.
pub async fn resolve(auth: &AuthService, headers: &HeaderMap) -> Resolution {
    let Some(cred) = credential(headers) else {
        return resolve_password(auth, headers).await;
    };
    let db = auth.db();
    if cred.realm == DOCKER && cred.key == anonymous_docker_key() {
        return if realms::is_active(db, DOCKER).await {
            Resolution::Anonymous
        } else {
            Resolution::Invalid
        };
    }
    if !realms::is_active(db, cred.realm).await {
        return if cred.realm == NUGET {
            Resolution::NotMine
        } else {
            Resolution::Invalid
        };
    }
    let user: Option<User> = match arsenal_store::query_as::<_, User>(
        "SELECT u.* FROM nexus_realm_tokens t JOIN users u ON u.id = t.user_id \
          WHERE t.realm = $1 AND t.key = $2 AND u.is_active",
    )
    .bind(cred.realm)
    .bind(lookup_id(cred.key))
    .fetch_optional(db)
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::warn!(error = %e, "nexus: resolving a realm token failed");
            return Resolution::Invalid;
        }
    };
    let Some(user) = user else {
        return Resolution::Invalid;
    };
    let Some((ext, native)) = native_identity(auth, user) else {
        return Resolution::Invalid;
    };
    Resolution::User(ext, native, ViaRealm(cred.realm))
}

pub const PUB: &str = "PubToken";
pub const ANSIBLE: &str = "AnsibleGalaxyToken";

/// `<scheme> base64(user:password)`: the user and password, `None` for any
/// other value.
fn parse_password_credential(value: &str, scheme: &str) -> Option<(String, String)> {
    let token = value.strip_prefix(scheme)?.strip_prefix(' ')?;
    if token.is_empty() || token.contains(' ') {
        return None;
    }
    let text = b64_text(token)?;
    let (user, password) = text.split_once(':')?;
    (!user.is_empty()).then(|| (user.to_string(), password.to_string()))
}

/// `Bearer base64(user:password)`, the pub client's credential: the user and
/// password, `None` for any other bearer.
pub fn parse_pub_bearer(value: &str) -> Option<(String, String)> {
    parse_password_credential(value, "Bearer")
}

/// The realm and the user and password of a password credential:
/// `Bearer base64(user:password)` (`PubToken`, REQ-NEXUS-FMT-B-015) or
/// `Token base64(user:password)` (`AnsibleGalaxyToken`,
/// REQ-NEXUS-FMT-B-026).
pub fn parse_password_realm(value: &str) -> Option<(&'static str, String, String)> {
    if let Some((u, p)) = parse_pub_bearer(value) {
        return Some((PUB, u, p));
    }
    parse_password_credential(value, "Token").map(|(u, p)| (ANSIBLE, u, p))
}

/// The password realms (`PubToken`, `AnsibleGalaxyToken`): the account
/// password, Base64 with the user name. Not such a credential or its realm
/// inactive → resolved as usual.
async fn resolve_password(auth: &AuthService, headers: &HeaderMap) -> Resolution {
    let Some((realm, user, password)) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_password_realm)
    else {
        return Resolution::NotMine;
    };
    if !realms::is_active(auth.db(), realm).await {
        return Resolution::NotMine;
    }
    let Some(ext) = verify_password(auth, &user, &password).await else {
        return Resolution::Invalid;
    };
    let found: Option<User> =
        arsenal_store::query_as("SELECT * FROM users WHERE id = $1 AND is_active")
            .bind(ext.user_id)
            .fetch_optional(auth.db())
            .await
            .ok()
            .flatten();
    let Some((ext, native)) = found.and_then(|u| native_identity(auth, u)) else {
        return Resolution::Invalid;
    };
    Resolution::User(ext, native, ViaRealm(realm))
}

/// The principal of `user` and a native access token the format handlers
/// behind the dispatcher accept; `None` when no token could be minted.
pub fn native_identity(auth: &AuthService, user: User) -> Option<(AuthExtension, String)> {
    let native = match auth.generate_access_token_capped(&user, None, None, None) {
        Ok(t) => t.access_token,
        Err(e) => {
            tracing::warn!(error = %e, "nexus: minting a native token failed");
            return None;
        }
    };
    let ext = AuthExtension {
        user_id: user.id,
        username: user.username,
        email: user.email,
        is_admin: user.is_admin,
        is_api_token: false,
        is_service_account: user.is_service_account,
        scopes: None,
        allowed_repo_ids: AccessScope::Admin,
        iat_ms: None,
    };
    Some((ext, native))
}

/// Replace the realm credential of a resolved request with the native
/// access token the format handlers accept.
pub fn forward_as(headers: &mut HeaderMap, native: &str) {
    headers.remove(NUGET_HEADER);
    if let Ok(v) = HeaderValue::from_str(&format!("Bearer {native}")) {
        headers.insert(header::AUTHORIZATION, v);
    }
}

// ------------------------------------------------------------------- store

// The `key` column holds [`lookup_id`] of the key (a digest), never the key;
// the key itself is kept sealed (`key_sealed`, migration 673) because issuing
// again must hand out the same key.

/// The key of `user` in `realm`, created on first use.
pub async fn issue(db: &StorePool, user: Uuid, realm: &str) -> arsenal_store::Result<Uuid> {
    let key = Uuid::new_v4();
    let sealed: Option<String> = arsenal_store::query_scalar(
        "INSERT INTO nexus_realm_tokens (user_id, realm, key, key_sealed) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_id, realm) DO UPDATE SET user_id = EXCLUDED.user_id \
         RETURNING key_sealed",
    )
    .bind(user)
    .bind(realm)
    .bind(lookup_id(key))
    .bind(sealed::seal(&key.to_string()))
    .fetch_one(db)
    .await?;
    match sealed.and_then(|s| Uuid::parse_str(&sealed::open(&s)).ok()) {
        Some(k) => Ok(k),
        // A key that no longer opens (a changed encryption key): a new one.
        None => reset(db, user, realm).await,
    }
}

/// A new key of `user` in `realm`; the old one stops working.
pub async fn reset(db: &StorePool, user: Uuid, realm: &str) -> arsenal_store::Result<Uuid> {
    let key = Uuid::new_v4();
    arsenal_store::query(
        "INSERT INTO nexus_realm_tokens (user_id, realm, key, key_sealed) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_id, realm) DO UPDATE SET key = EXCLUDED.key, \
         key_sealed = EXCLUDED.key_sealed, created_at = NOW()",
    )
    .bind(user)
    .bind(realm)
    .bind(lookup_id(key))
    .bind(sealed::seal(&key.to_string()))
    .execute(db)
    .await?;
    Ok(key)
}

/// Rows written before migration 673 hold the clear key: seal it and keep
/// only its digest.
pub(crate) async fn reseal(db: &StorePool) -> arsenal_store::Result<()> {
    let legacy: Vec<(Uuid, String, Uuid)> = arsenal_store::query_as(
        "SELECT user_id, realm, key FROM nexus_realm_tokens WHERE key_sealed IS NULL",
    )
    .fetch_all(db)
    .await?;
    for (user, realm, key) in legacy {
        arsenal_store::query(
            "UPDATE nexus_realm_tokens SET key = $3, key_sealed = $4 \
             WHERE user_id = $1 AND realm = $2 AND key_sealed IS NULL",
        )
        .bind(user)
        .bind(&realm)
        .bind(lookup_id(key))
        .bind(sealed::seal(&key.to_string()))
        .execute(db)
        .await?;
    }
    Ok(())
}

/// Revoke the key `key` of `realm`; whether it existed.
pub async fn revoke(db: &StorePool, realm: &str, key: Uuid) -> arsenal_store::Result<bool> {
    let done = arsenal_store::query("DELETE FROM nexus_realm_tokens WHERE realm = $1 AND key = $2")
        .bind(realm)
        .bind(lookup_id(key))
        .execute(db)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// `<Realm>.<key>`.
pub fn token(realm: &str, key: Uuid) -> String {
    format!("{realm}.{}", key.hyphenated())
}

/// Verify `username`/`password` through the fork's Basic password path.
async fn verify_password(
    auth: &AuthService,
    username: &str,
    password: &str,
) -> Option<AuthExtension> {
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
    match try_resolve_auth_outcome(auth, ExtractedToken::Basic(&basic), false).await {
        AuthOutcome::Resolved(ext) if !ext.is_api_token && ext.iat_ms.is_none() => Some(ext),
        _ => None,
    }
}

fn db_error(e: arsenal_store::Error) -> Response {
    tracing::warn!(error = %e, "nexus: realm token store failed");
    NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response()
}

fn json_response(status: StatusCode, body: String) -> Response {
    let mut resp = (status, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    resp
}

fn text_response(body: String) -> Response {
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    resp
}

// --------------------------------------------------- deferred challenges

/// A content request the middleware found no valid credential on and left
/// for the dispatcher to answer: the docker challenge depends on the
/// repository, and the docker token and npm login routes answer
/// unauthenticated callers themselves. `invalid` when a credential was sent
/// but did not validate.
#[derive(Debug, Clone, Copy)]
pub struct Deferred {
    pub invalid: bool,
}

/// Whether the `401` of a content request to `path` (below the server root)
/// is left to the dispatcher: `/repository/<r>/v2[/...]` and the npm login.
pub fn defers(method: &Method, path: &str) -> bool {
    let Some(rest) = path
        .strip_prefix(crate::compat::nexus::CONTENT_PREFIX)
        .and_then(|r| r.strip_prefix('/'))
    else {
        return false;
    };
    let Some((_, below)) = rest.split_once('/') else {
        return false;
    };
    below == "v2"
        || below.starts_with("v2/")
        || (*method == Method::PUT && below.starts_with("-/user/org.couchdb.user:"))
        // npm answers ping and whoami without credentials (REQ-NEXUS-FMT-A-051).
        || (matches!(*method, Method::GET | Method::HEAD) && matches!(below, "-/ping" | "-/whoami"))
        // NuGet symbols are read without credentials (REQ-NEXUS-FMT-A-086).
        || (matches!(*method, Method::GET | Method::HEAD) && below.starts_with("symbols/"))
        // CocoaPods CDN metadata is read without credentials (REQ-NEXUS-FMT-B-081).
        || crate::compat::nexus::content::cocoapods_proxy::is_anonymous_read(method, below)
}

/// The docker image a `/v2/<image>/(manifests|blobs|tags)/...` path names.
pub fn docker_image(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/v2/")?;
    ["/manifests/", "/blobs/", "/tags/"]
        .iter()
        .filter_map(|m| rest.find(m))
        .min()
        .map(|i| &rest[..i])
        .filter(|i| !i.is_empty())
}

/// The `WWW-Authenticate` of a docker repository: a bearer realm on
/// `<root>/token` (`root` = `<base>/v2`, or `<base>/v2/<repository>` for
/// the `pathEnabled` root form; with the scope of an image request), or `BASIC` with
/// `forceBasicAuth` or the `DockerToken` realm inactive.
pub fn docker_challenge_value(root: &str, bearer: bool, method: &Method, path: &str) -> String {
    if !bearer {
        return BASIC_CHALLENGE.to_string();
    }
    let realm = format!("{}/token", root.trim_end_matches('/'));
    let mut v = format!("Bearer realm=\"{realm}\",service=\"{realm}\"");
    if let Some(image) = docker_image(path) {
        let actions = if matches!(*method, Method::GET | Method::HEAD) {
            "pull"
        } else {
            "push,pull"
        };
        v.push_str(&format!(",scope=\"repository:{image}:{actions}\""));
    }
    v
}

fn docker_error(status: StatusCode) -> Response {
    let mut resp = json_response(status, DOCKER_UNAUTHORIZED.to_string());
    resp.headers_mut().insert(
        "Docker-Distribution-Api-Version",
        HeaderValue::from_static("registry/2.0"),
    );
    resp
}

/// `401` with the docker challenge.
pub async fn docker_challenge(
    db: &StorePool,
    root: &str,
    force_basic: bool,
    method: &Method,
    path: &str,
) -> Response {
    let bearer = !force_basic && realms::is_active(db, DOCKER).await;
    let mut resp = docker_error(StatusCode::UNAUTHORIZED);
    if let Ok(v) = HeaderValue::from_str(&docker_challenge_value(root, bearer, method, path)) {
        resp.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    resp
}

/// Whether `path` is the docker token route.
pub fn is_docker_token(method: &Method, path: &str) -> bool {
    *method == Method::GET && matches!(path, "/v2/token" | "/v2/token/")
}

/// `GET /v2/token`: the caller's `DockerToken`; `403` without a user.
pub async fn docker_token(state: &SharedState, principal: &NexusPrincipal) -> Response {
    // Anonymous access on: the shared anonymous token, as Nexus hands out
    // (`docker pull` without `docker login` fetches one before every pull).
    if matches!(principal, NexusPrincipal::Anonymous { .. }) {
        return json_response(
            StatusCode::OK,
            json!({ "token": token(DOCKER, anonymous_docker_key()) }).to_string(),
        );
    }
    let Some(user) = principal.user() else {
        return docker_error(StatusCode::FORBIDDEN);
    };
    match issue(&state.db, user.user_id, DOCKER).await {
        Ok(key) => json_response(
            StatusCode::OK,
            json!({ "token": token(DOCKER, key) }).to_string(),
        ),
        Err(e) => db_error(e),
    }
}

// --------------------------------------------------------------------- npm

/// Whether `path` is an npm login (`PUT /-/user/org.couchdb.user:<u>`).
pub fn is_npm_login(method: &Method, path: &str) -> bool {
    *method == Method::PUT && path.starts_with("/-/user/org.couchdb.user:")
}

#[derive(Deserialize)]
struct NpmLogin {
    name: Option<String>,
    password: Option<String>,
}

/// The npm login: `201` with the `NpmToken`, `401` for bad credentials.
pub async fn npm_login(state: &SharedState, request: axum::extract::Request) -> Response {
    use axum::extract::FromRequest;
    let bad = || {
        json_response(
            StatusCode::UNAUTHORIZED,
            crate::compat::nexus::content::npm_doc::error_body("Bad username or password"),
        )
    };
    let Ok(bytes) = Bytes::from_request(request, &()).await else {
        return bad();
    };
    let Ok(NpmLogin {
        name: Some(name),
        password: Some(password),
    }) = serde_json::from_slice::<NpmLogin>(&bytes)
    else {
        return bad();
    };
    let auth = auth_service(state);
    let Some(user) = verify_password(&auth, &name, &password).await else {
        return bad();
    };
    match issue(&state.db, user.user_id, NPM).await {
        Ok(key) => json_response(
            StatusCode::CREATED,
            json!({
                "rev": "_we_dont_use_revs_any_more",
                "id": "org.couchdb.user:undefined",
                "ok": "true",
                "token": token(NPM, key),
            })
            .to_string(),
        ),
        Err(e) => db_error(e),
    }
}

/// The npm routes answered here once the request passed the
/// repository-view check: `GET /-/whoami`, `DELETE /-/user/token/<t>`.
pub async fn npm_route(
    state: &SharedState,
    principal: &NexusPrincipal,
    method: &Method,
    path: &str,
    full: &str,
) -> Option<Response> {
    if *method == Method::GET && path == "/-/whoami" {
        return Some(match principal.user() {
            Some(u) => json_response(
                StatusCode::OK,
                json!({ "username": u.username }).to_string(),
            ),
            None => unauthorized(full),
        });
    }
    let tok = path.strip_prefix("/-/user/token/")?;
    if *method != Method::DELETE {
        return None;
    }
    let revoked = match tok.strip_prefix("NpmToken.").and_then(parse_key) {
        Some(key) => match revoke(&state.db, NPM, key).await {
            Ok(r) => r,
            Err(e) => return Some(db_error(e)),
        },
        None => false,
    };
    Some(if revoked {
        json_response(StatusCode::OK, json!({"ok": "true"}).to_string())
    } else {
        json_response(
            StatusCode::NOT_FOUND,
            crate::compat::nexus::content::npm_doc::error_body("Token not found"),
        )
    })
}

// ------------------------------------------------------------------- conan

/// The Conan user routes: `/{v1,v2}/users/authenticate` (the `ConanToken`
/// as text) and `/{v1,v2}/users/check_credentials` (the user id).
pub async fn conan_route(
    state: &SharedState,
    principal: &NexusPrincipal,
    method: &Method,
    path: &str,
    full: &str,
) -> Option<Response> {
    if *method != Method::GET {
        return None;
    }
    let rest = path
        .strip_prefix("/v1/users/")
        .or_else(|| path.strip_prefix("/v2/users/"))?;
    let authenticate = match rest.trim_end_matches('/') {
        "authenticate" => true,
        "check_credentials" => false,
        _ => return None,
    };
    let Some(user) = principal.user() else {
        return Some(unauthorized(full));
    };
    if !authenticate {
        return Some(text_response(user.username.clone()));
    }
    Some(match issue(&state.db, user.user_id, CONAN).await {
        Ok(key) => text_response(token(CONAN, key)),
        Err(e) => db_error(e),
    })
}

// ------------------------------------------------------------------- NuGet

struct Tickets(Mutex<HashMap<String, (Uuid, Instant)>>);

fn tickets() -> &'static Tickets {
    static T: OnceLock<Tickets> = OnceLock::new();
    T.get_or_init(|| Tickets(Mutex::new(HashMap::new())))
}

impl Tickets {
    fn issue_at(&self, user: Uuid, now: Instant) -> String {
        let mut raw = [0u8; 24];
        raw[..16].copy_from_slice(Uuid::new_v4().as_bytes());
        raw[16..].copy_from_slice(&Uuid::new_v4().as_bytes()[..8]);
        let ticket = base64::engine::general_purpose::STANDARD.encode(raw);
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        map.retain(|_, (_, at)| now.duration_since(*at) < TICKET_TTL);
        if map.len() >= TICKET_CAP {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
        map.insert(ticket.clone(), (user, now));
        ticket
    }

    /// The user of `ticket` if it is live; a ticket is used once.
    fn redeem_at(&self, ticket: &str, now: Instant) -> Option<Uuid> {
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let (user, at) = map.remove(ticket)?;
        (now.duration_since(at) < TICKET_TTL).then_some(user)
    }
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(WONDERLAND_AUTHENTICATE, post(authenticate))
        .route(NUGET_API_KEY, get(read_key).delete(reset_key))
}

#[derive(Deserialize)]
struct TicketRequest {
    u: Option<String>,
    p: Option<String>,
}

fn b64_text(s: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// `POST /wonderland/authenticate` `{u, p}` (each Base64) → `{"t": ticket}`.
async fn authenticate(
    State(state): State<SharedState>,
    NexusUser(caller): NexusUser,
    body: Bytes,
) -> Response {
    let forbidden = || NexusError::siesta(StatusCode::FORBIDDEN).into_response();
    let Ok(TicketRequest {
        u: Some(u),
        p: Some(p),
    }) = serde_json::from_slice::<TicketRequest>(&body)
    else {
        return NexusError::siesta(StatusCode::BAD_REQUEST).into_response();
    };
    let (Some(username), Some(password)) = (b64_text(&u), b64_text(&p)) else {
        return forbidden();
    };
    if username != caller.username {
        return forbidden();
    }
    let auth = auth_service(&state);
    let Some(user) = verify_password(&auth, &username, &password).await else {
        return forbidden();
    };
    let t = tickets().issue_at(user.user_id, Instant::now());
    json_response(StatusCode::OK, json!({ "t": t }).to_string())
}

#[derive(Deserialize)]
struct KeyQuery {
    #[serde(rename = "authToken")]
    auth_token: Option<String>,
}

fn invalid_ticket() -> Response {
    NexusError::xo_text(StatusCode::FORBIDDEN, "Invalid authentication ticket").into_response()
}

/// The user of the `authToken` query (Base64 of a live ticket of `caller`).
fn ticket_user(q: &KeyQuery, op: &str, caller: &AuthExtension) -> Result<Uuid, Response> {
    let Some(raw) = q.auth_token.as_deref() else {
        return Err(NexusError::validation_entries(vec![ValidationEntry::new(
            format!("NugetApiKeyResource.{op}.base64AuthToken"),
            "must not be null",
        )])
        .into_response());
    };
    let user = b64_text(raw)
        .and_then(|t| tickets().redeem_at(&t, Instant::now()))
        .ok_or_else(invalid_ticket)?;
    if user != caller.user_id {
        return Err(invalid_ticket());
    }
    Ok(user)
}

async fn key_op(
    state: SharedState,
    principal: NexusPrincipal,
    authz: Option<Authz>,
    caller: AuthExtension,
    q: KeyQuery,
    reset_key: bool,
) -> Response {
    let (op, action) = if reset_key {
        ("deleteKey", "delete")
    } else {
        ("readKey", "read")
    };
    let authz = authz.unwrap_or_else(|| Authz::native(state.db.clone()));
    if let Err(denied) = authz
        .require(&principal, &format!("nexus:apikey:{action}"), NUGET_API_KEY)
        .await
    {
        return denied;
    }
    let user = match ticket_user(&q, op, &caller) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let key = if reset_key {
        reset(&state.db, user, NUGET).await
    } else {
        issue(&state.db, user, NUGET).await
    };
    match key {
        Ok(k) => json_response(
            StatusCode::OK,
            json!({ "apiKey": k.hyphenated().to_string() }).to_string(),
        ),
        Err(e) => db_error(e),
    }
}

async fn read_key(
    State(state): State<SharedState>,
    NexusUser(caller): NexusUser,
    Extension(principal): Extension<NexusPrincipal>,
    authz: Option<Extension<Authz>>,
    Query(q): Query<KeyQuery>,
) -> Response {
    key_op(state, principal, authz.map(|a| a.0), caller, q, false).await
}

async fn reset_key(
    State(state): State<SharedState>,
    NexusUser(caller): NexusUser,
    Extension(principal): Extension<NexusPrincipal>,
    authz: Option<Extension<Authz>>,
    Query(q): Query<KeyQuery>,
) -> Response {
    key_op(state, principal, authz.map(|a| a.0), caller, q, true).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const K: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    #[test]
    fn the_anonymous_docker_token_is_stable_and_reads_back_as_a_docker_bearer() {
        assert_eq!(anonymous_docker_key(), anonymous_docker_key());
        let t = token(DOCKER, anonymous_docker_key());
        let parsed = parse_bearer(&format!("Bearer {t}")).expect("a DockerToken bearer");
        assert_eq!(parsed.realm, DOCKER);
        assert_eq!(parsed.key, anonymous_docker_key());
    }

    #[test]
    fn bearer_tokens_are_accepted_only_in_the_exact_form() {
        let ok = parse_bearer(&format!("Bearer DockerToken.{K}")).unwrap();
        assert_eq!(ok.realm, DOCKER);
        assert_eq!(ok.key.to_string(), K);
        for bad in [
            format!("bearer DockerToken.{K}"),
            format!("Bearer {K}"),
            format!("Bearer DockerToken.{K} extra"),
            format!("Bearer NuGetApiKey.{K}"),
            format!("Bearer Unknown.{K}"),
            format!("Bearer DockerToken.{}", K.to_uppercase()),
            format!("Bearer  DockerToken.{K}"),
            format!("Basic DockerToken.{K}"),
        ] {
            assert_eq!(parse_bearer(&bad), None, "{bad}");
        }
        assert_eq!(
            parse_bearer(&format!("Bearer NpmToken.{K}")).unwrap().realm,
            NPM
        );
    }

    #[test]
    fn the_nuget_key_is_read_only_without_an_authorization_header() {
        let mut h = HeaderMap::new();
        h.insert(NUGET_HEADER, HeaderValue::from_static(K));
        assert_eq!(credential(&h).unwrap().realm, NUGET);
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic eDp5"),
        );
        assert_eq!(credential(&h), None);
        let mut h = HeaderMap::new();
        h.insert(NUGET_HEADER, HeaderValue::from_static("not-a-key"));
        assert_eq!(credential(&h), None);
    }

    #[test]
    fn realms_map_to_their_formats() {
        assert_eq!(format_of(DOCKER), Some("docker"));
        assert_eq!(format_of(NUGET), Some("nuget"));
        assert_eq!(format_of(CONAN), Some("conan"));
        assert_eq!(format_of("LdapRealm"), None);
    }

    #[test]
    fn nuget_symbol_reads_are_deferred() {
        assert!(defers(&Method::GET, "/repository/n/symbols/index.json"));
        assert!(defers(&Method::HEAD, "/repository/n/symbols/a.pdb/k/a.pdb"));
        assert!(!defers(&Method::PUT, "/repository/n/symbols/x"));
        assert!(!defers(&Method::GET, "/repository/n/symbols"));
        assert!(defers(&Method::GET, "/repository/cp/CocoaPods-version.yml"));
        assert!(!defers(&Method::GET, "/repository/cp/pods/a/1/a.tgz"));
    }

    #[test]
    fn nuget_keys_are_throttled_under_their_own_name() {
        let mut h = HeaderMap::new();
        assert_eq!(nuget_throttle_key(&h), None);
        h.insert(NUGET_HEADER, HeaderValue::from_static(" ABC "));
        assert_eq!(
            nuget_throttle_key(&h).as_deref(),
            Some("\u{0}nuget-api-key:abc")
        );
    }

    #[test]
    fn docker_and_npm_login_paths_are_deferred() {
        assert!(defers(&Method::GET, "/repository/d/v2/"));
        assert!(defers(&Method::GET, "/repository/d/v2"));
        assert!(defers(&Method::GET, "/repository/d/v2/token"));
        assert!(defers(&Method::GET, "/repository/n/-/ping"));
        assert!(defers(&Method::GET, "/repository/n/-/whoami"));
        assert!(!defers(&Method::PUT, "/repository/n/-/ping"));
        assert!(defers(
            &Method::PUT,
            "/repository/n/-/user/org.couchdb.user:u"
        ));
        assert!(!defers(
            &Method::GET,
            "/repository/n/-/user/org.couchdb.user:u"
        ));
        assert!(!defers(&Method::GET, "/repository/d/v2x"));
        assert!(!defers(&Method::GET, "/repository/d"));
        assert!(!defers(&Method::GET, "/service/rest/v2/x"));
    }

    #[test]
    fn the_docker_challenge_names_the_token_realm_and_scope() {
        let base = "http://h:1/v2";
        assert_eq!(
            docker_challenge_value(base, true, &Method::GET, "/v2/"),
            "Bearer realm=\"http://h:1/v2/token\",service=\"http://h:1/v2/token\""
        );
        assert_eq!(
            docker_challenge_value(base, true, &Method::GET, "/v2/ep/img/manifests/latest"),
            "Bearer realm=\"http://h:1/v2/token\",service=\"http://h:1/v2/token\",scope=\"repository:ep/img:pull\""
        );
        assert_eq!(
            docker_challenge_value(base, false, &Method::GET, "/v2/"),
            BASIC_CHALLENGE
        );
        assert_eq!(docker_image("/v2/a/blobs/uploads/"), Some("a"));
        assert_eq!(docker_image("/v2/"), None);
        assert_eq!(
            docker_challenge_value("http://h:1/v2/r", true, &Method::GET, "/v2/"),
            "Bearer realm=\"http://h:1/v2/r/token\",service=\"http://h:1/v2/r/token\""
        );
    }

    #[test]
    fn pub_bearers_carry_the_password() {
        let b = base64::engine::general_purpose::STANDARD.encode("admin:p:w");
        assert_eq!(
            parse_pub_bearer(&format!("Bearer {b}")),
            Some(("admin".into(), "p:w".into()))
        );
        assert_eq!(parse_pub_bearer("Bearer junk"), None);
        let no_colon = base64::engine::general_purpose::STANDARD.encode("admin");
        assert_eq!(parse_pub_bearer(&format!("Bearer {no_colon}")), None);
        assert_eq!(parse_pub_bearer(&format!("Basic {b}")), None);
        assert_eq!(parse_pub_bearer("Bearer a.b.c"), None);
        assert_eq!(
            parse_password_realm(&format!("Token {b}")),
            Some((ANSIBLE, "admin".into(), "p:w".into()))
        );
        assert_eq!(
            parse_password_realm(&format!("Bearer {b}")),
            Some((PUB, "admin".into(), "p:w".into()))
        );
        assert_eq!(parse_password_realm(&format!("Tokens {b}")), None);
        assert_eq!(parse_password_realm("Token junk"), None);
    }

    #[test]
    fn tokens_carry_the_realm_prefix() {
        let k = Uuid::parse_str(K).unwrap();
        assert_eq!(token(CONAN, k), format!("ConanToken.{K}"));
    }

    #[test]
    fn tickets_are_single_use_and_expire() {
        let t = Tickets(Mutex::new(HashMap::new()));
        let u = Uuid::new_v4();
        let now = Instant::now();
        let a = t.issue_at(u, now);
        assert_eq!(t.redeem_at(&a, now), Some(u));
        assert_eq!(t.redeem_at(&a, now), None);
        let b = t.issue_at(u, now);
        assert_eq!(t.redeem_at(&b, now + TICKET_TTL), None);
        assert_eq!(t.redeem_at("unknown", now), None);
    }

    #[test]
    fn npm_logins_are_puts_on_the_couchdb_user() {
        assert!(is_npm_login(&Method::PUT, "/-/user/org.couchdb.user:x"));
        assert!(!is_npm_login(&Method::GET, "/-/user/org.couchdb.user:x"));
        assert!(is_docker_token(&Method::GET, "/v2/token"));
        assert!(!is_docker_token(&Method::POST, "/v2/token"));
    }
}
