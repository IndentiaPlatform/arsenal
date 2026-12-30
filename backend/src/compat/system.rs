//! System endpoints of the Artifactory URL space (REQ-CLI-001/002,
//! REQ-SECURITY-001/006).
//!
//! - `GET /artifactory/api/system/ping`: `text/plain` `OK`, anonymous allowed
//!   (the auth layer lets it through without credentials).
//! - `GET /artifactory/api/system/version`: `{version, revision, addons[]}`.
//!   The CLI gates client code paths on the major version, so the layer
//!   reports a 7.x Artifactory version and carries the fork's own build in
//!   `revision`. `instanceName` names the server that answered
//!   (`ARSENAL_INSTANCE_NAME`, else the host name), so the web UI can show
//!   which of several instances behind one proxy name it is talking to.
//! - `GET /artifactory/api/security/encryptedPassword`: an opaque credential
//!   that works as the caller's Basic password. It is an ordinary API token
//!   of the fork (the auth layer accepts a token as the Basic password), but
//!   its value is *derived* from the user and the current password hash, so
//!   repeated calls return the same string (as the original does) without
//!   piling up token rows, and a password change rotates it: the old row is
//!   revoked when the next one is minted.
//!   Only a full credential may ask for it (R10): the result carries `*`
//!   scope on every repository, so a scope-limited or repository-restricted
//!   token is refused with `403` instead of being widened.
//! - `POST /artifactory/api/system/usage`: the CLI's usage report, accepted
//!   and dropped.

use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use uuid::Uuid;

use crate::api::SharedState;
use crate::error::AppError;
use crate::services::auth_service::AuthService;

use super::auth::CompatUser;
use super::error::ArtifactoryError;

/// The Artifactory version the layer reports (REQ-CLI-002: at least 7.0.0;
/// a 7.x value makes the CLI choose its current code paths). 7.104.2 is the
/// Terraform provider's minimum for `release_bundle_v2_cleanup_policy`
/// (REQ-TF-122: below it the provider refuses to plan); 7.111.0 is `jf rba`'s
/// (REQ-JF-CLI-017: "this operation requires version 7.111.0 or higher").
pub const ARTIFACTORY_VERSION: &str = "7.111.0";

/// Name of the API token row behind a user's encrypted password.
pub const ENCRYPTED_PASSWORD_TOKEN_NAME: &str = "artifactory-encrypted-password";

/// Domain separator of the encrypted-password derivation.
const ENCRYPTED_PASSWORD_DOMAIN: &str = "compat/encrypted-password/v1";

/// The system routes, mounted by [`super::router`].
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/system/ping", get(ping))
        .route("/artifactory/api/system/version", get(version))
        .route("/artifactory/api/system/usage", post(usage))
        .route(
            "/artifactory/api/security/encryptedPassword",
            get(encrypted_password),
        )
}

async fn ping() -> Response {
    text_plain("OK")
}

async fn version(_user: CompatUser) -> Json<Value> {
    Json(version_body())
}

async fn usage(_user: CompatUser) -> StatusCode {
    StatusCode::OK
}

async fn encrypted_password(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
) -> Result<Response, ArtifactoryError> {
    let value = issue_encrypted_password(&state, &user).await?;
    Ok(text_plain(&value))
}

/// The encrypted password of the authenticated caller, minting (or reusing)
/// its token row. Public for the DB-backed tests, which reach it with an
/// LDAP passthrough identity that no test server can authenticate (R41).
pub async fn issue_encrypted_password(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
) -> Result<String, ArtifactoryError> {
    if let Some(message) = encrypted_password_refusal(user) {
        return Err(ArtifactoryError::forbidden(message));
    }
    let (provider, password_hash): (String, Option<String>) = arsenal_store::query_as(
        "SELECT auth_provider::text, password_hash FROM users WHERE id = $1",
    )
    .bind(user.user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))?
    .ok_or_else(|| ArtifactoryError::not_found("User not found"))?;
    let password_hash = match local_password_hash(&provider, password_hash) {
        Ok(hash) => hash,
        Err(message) => {
            // R45: a row minted before R41 (or before the user left local
            // auth) must not outlive the refusal.
            let mut conn = state
                .db
                .acquire()
                .await
                .map_err(|e| AppError::Database(e.to_string()))?;
            // Autocommit: the revoke is durable once it returns.
            let revoked = revoke_encrypted_passwords(&mut conn, user.user_id).await?;
            mark_encrypted_passwords_revoked(&revoked);
            return Err(ArtifactoryError::forbidden(message));
        }
    };
    let value = derive_encrypted_password(&state.config.jwt_secret, user.user_id, &password_hash);
    ensure_token(state, user.user_id, &value).await?;
    Ok(value)
}

/// Refused unless the caller presented the password itself. The encrypted
/// password stands in for the password: it never expires on its own, carries
/// the `*` scope and every repository. Handed to a token caller it would
/// widen a scoped or repository-restricted token (R10) and outlive an
/// expiring one, a 1-hour access JWT included (R31). A password caller holds
/// a credential at least as strong already.
const TOKEN_NO_PASSWORD: &str = "The encrypted password requires username and password credentials";

fn encrypted_password_refusal(
    user: &crate::api::middleware::auth::AuthExtension,
) -> Option<&'static str> {
    use crate::models::access_scope::AccessScope;
    let restricted = matches!(user.allowed_repo_ids, AccessScope::Restricted(_));
    let password = super::access_tokens::is_password_caller(user);
    (restricted || !password || !user.has_scope("*")).then_some(TOKEN_NO_PASSWORD)
}

/// Refused for a user without a local password (R41): an LDAP, SAML, OIDC or
/// CI account (an LDAP Basic passthrough login included, which reaches the
/// handler as a password caller) or a local row with a NULL/empty hash. The
/// value is derived from the local hash, which for such a user never changes
/// when the directory password does, and `revoke_encrypted_passwords` only
/// runs on local password changes, so the never-expiring `*` token would
/// survive the rotation that answers a leak.
const NO_LOCAL_PASSWORD: &str =
    "The encrypted password is only available to users with a local password";

/// The local password hash the encrypted password is derived from, or the
/// refusal message when the user has none.
fn local_password_hash(provider: &str, hash: Option<String>) -> Result<String, &'static str> {
    match hash {
        Some(hash) if provider == "local" && !hash.is_empty() => Ok(hash),
        _ => Err(NO_LOCAL_PASSWORD),
    }
}

/// Revoke every encrypted-password token of `user_id` and return the ids of
/// the rows it revoked. Called inside the transaction that replaces a
/// password hash (`change_password_inner`, the admin reset), so the old
/// encrypted password stops working with the old password instead of living
/// on as a never-expiring API token (R31). The callers hand the ids to
/// [`mark_encrypted_passwords_revoked`] after commit (R46), so no cached
/// validation outlives the revocation; before commit the revocation could
/// still roll back.
pub async fn revoke_encrypted_passwords(
    conn: &mut arsenal_store::StoreConnection,
    user_id: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    arsenal_store::query_scalar(
        "UPDATE api_tokens SET revoked_at = NOW() \
         WHERE user_id = $1 AND name = $2 AND revoked_at IS NULL RETURNING id",
    )
    .bind(user_id)
    .bind(ENCRYPTED_PASSWORD_TOKEN_NAME)
    .fetch_all(conn)
    .await
    .map_err(|e| AppError::Database(e.to_string()))
}

/// Reject cached validations of the tokens [`revoke_encrypted_passwords`]
/// revoked (R46). Call once the revoking transaction has committed.
pub fn mark_encrypted_passwords_revoked(ids: &[Uuid]) {
    for id in ids {
        crate::services::auth_service::mark_api_token_revoked(*id);
    }
}

fn text_plain(body: &str) -> Response {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body.to_string(),
    )
        .into_response()
}

fn version_body() -> Value {
    json!({
        "version": ARTIFACTORY_VERSION,
        "revision": crate::build_info::short_sha(),
        "addons": [],
        "license": "arsenal",
        "artifactKeeperVersion": crate::build_info::VERSION,
        "instanceName": instance_name(),
    })
}

/// Environment variable that names this instance in the web UI.
pub const INSTANCE_NAME_ENV: &str = "ARSENAL_INSTANCE_NAME";

/// Longest instance name reported; a longer value is cut at a char boundary.
const INSTANCE_NAME_MAX_CHARS: usize = 64;

/// The name this server reports as `instanceName`: `ARSENAL_INSTANCE_NAME`
/// when set to something non-blank, else the host name. Several instances can
/// sit behind one proxy host name (for example one per site); the UI shows
/// this name so a user can tell which one answered.
pub fn instance_name() -> String {
    pick_instance_name(
        std::env::var(INSTANCE_NAME_ENV).ok().as_deref(),
        super::nexus::system::status::hostname,
    )
}

/// Pure core of [`instance_name`]: the configured name trimmed and capped, or
/// the host name when the configured one is absent or blank.
fn pick_instance_name(configured: Option<&str>, hostname: impl FnOnce() -> String) -> String {
    let name = configured
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| hostname().trim().to_string());
    name.chars().take(INSTANCE_NAME_MAX_CHARS).collect()
}

/// The encrypted password of a user: HMAC-SHA256 over the user id and the
/// current password hash, keyed by the server secret, formatted in the
/// shape of a generated API token (`8 hex '_' 32 hex`). A counter is mixed
/// in until the secret part passes the token store's distinct-digit check,
/// which an HMAC output fails only with negligible probability.
pub fn derive_encrypted_password(secret: &str, user_id: Uuid, password_hash: &str) -> String {
    (0u32..)
        .map(|counter| {
            let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes())
                .expect("HMAC accepts keys of any length");
            mac.update(ENCRYPTED_PASSWORD_DOMAIN.as_bytes());
            mac.update(user_id.as_bytes());
            mac.update(password_hash.as_bytes());
            mac.update(&counter.to_be_bytes());
            let hex = hex::encode(mac.finalize().into_bytes());
            format!("{}_{}", &hex[..8], &hex[8..40])
        })
        .find(|candidate| crate::services::auth_service::validate_supplied_token(candidate).is_ok())
        .expect("an unbounded counter yields a valid candidate")
}

/// Make sure exactly one live encrypted-password token exists for the user
/// and that it carries `value`: reuse it when its prefix matches, else
/// revoke the stale ones (a changed password) and mint `value`.
async fn ensure_token(state: &SharedState, user_id: Uuid, value: &str) -> Result<(), AppError> {
    let live: Vec<(Uuid, String)> = arsenal_store::query_as(
        "SELECT id, token_prefix FROM api_tokens \
         WHERE user_id = $1 AND name = $2 AND revoked_at IS NULL \
           AND (expires_at IS NULL OR expires_at > NOW())",
    )
    .bind(user_id)
    .bind(ENCRYPTED_PASSWORD_TOKEN_NAME)
    .fetch_all(&state.db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))?;

    let (current, stale) = partition_live_tokens(live, &value[..8]);
    let auth_service =
        AuthService::new(state.db.clone(), std::sync::Arc::new(state.config.clone()));
    for id in stale {
        auth_service.revoke_api_token(id, user_id).await?;
    }
    if current {
        return Ok(());
    }
    // The credential stands in for the password, so it carries the full
    // rights of the user (no scope narrowing), exactly like Basic auth.
    auth_service
        .generate_api_token_with_value(
            user_id,
            ENCRYPTED_PASSWORD_TOKEN_NAME,
            vec!["*".to_string()],
            None,
            Some(value.to_string()),
        )
        .await?;
    Ok(())
}

/// Split the live encrypted-password rows into "one already carries the
/// derived value" and the ids to revoke.
fn partition_live_tokens(live: Vec<(Uuid, String)>, prefix: &str) -> (bool, Vec<Uuid>) {
    let mut current = false;
    let mut stale = Vec::new();
    for (id, token_prefix) in live {
        if token_prefix == prefix && !current {
            current = true;
        } else {
            stale.push(id);
        }
    }
    (current, stale)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marking_revoked_encrypted_passwords_rejects_their_cached_validations() {
        let ids = [Uuid::new_v4(), Uuid::new_v4()];
        let other = Uuid::new_v4();
        mark_encrypted_passwords_revoked(&ids);
        for id in ids {
            assert!(crate::services::auth_service::is_api_token_revoked_in_cache(id));
        }
        assert!(!crate::services::auth_service::is_api_token_revoked_in_cache(other));
        mark_encrypted_passwords_revoked(&[]);
    }
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    async fn get_anonymous(path: &str) -> (StatusCode, Option<String>, String) {
        let state = super::super::tests::test_state();
        let app: Router =
            super::super::router(&state, super::super::tests::test_native()).with_state(state);
        let resp = app
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string());
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, ct, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn ping_answers_ok_as_text_plain_without_credentials() {
        let (status, ct, body) = get_anonymous("/artifactory/api/system/ping").await;
        assert_eq!(status, StatusCode::OK);
        assert!(ct.unwrap().starts_with("text/plain"));
        assert_eq!(body, "OK");
    }

    #[tokio::test]
    async fn version_and_encrypted_password_require_credentials() {
        for path in [
            "/artifactory/api/system/version",
            "/artifactory/api/security/encryptedPassword",
        ] {
            let (status, _, body) = get_anonymous(path).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
            assert!(body.contains("\"errors\""), "{path}: {body}");
        }
    }

    #[test]
    fn version_meets_the_release_bundle_client_minimums() {
        let parts: Vec<u32> = ARTIFACTORY_VERSION
            .split('.')
            .map(|p| p.parse().unwrap())
            .collect();
        // release_bundle_v2_cleanup_policy (TF-122), then `jf rba` (JF-CLI-017)
        assert!(parts >= vec![7, 104, 2], "{ARTIFACTORY_VERSION}");
        assert!(parts >= vec![7, 111, 0], "{ARTIFACTORY_VERSION}");
    }

    #[test]
    fn version_body_reports_a_7x_version_with_revision_and_addons() {
        let body = version_body();
        let version = body["version"].as_str().unwrap();
        let major: u32 = version.split('.').next().unwrap().parse().unwrap();
        assert!(major >= 7, "{version}");
        assert!(version.split('.').all(|p| p.parse::<u32>().is_ok()));
        assert!(body["revision"].is_string());
        assert!(body["addons"].is_array());
        assert!(!body["instanceName"].as_str().unwrap().is_empty());
    }

    #[test]
    fn instance_name_prefers_the_configured_name_over_the_host_name() {
        let host = || "ct106".to_string();
        assert_eq!(pick_instance_name(Some("arsenal-htz"), host), "arsenal-htz");
        assert_eq!(
            pick_instance_name(Some("  arsenal-hl \n"), host),
            "arsenal-hl"
        );
    }

    #[test]
    fn instance_name_falls_back_to_the_host_name_when_unset_or_blank() {
        let host = || " arsenal-indentiadb ".to_string();
        assert_eq!(pick_instance_name(None, host), "arsenal-indentiadb");
        assert_eq!(pick_instance_name(Some("   "), host), "arsenal-indentiadb");
    }

    #[test]
    fn instance_name_is_capped_at_64_chars_on_a_char_boundary() {
        let long = "é".repeat(100);
        let name = pick_instance_name(Some(&long), String::new);
        assert_eq!(name.chars().count(), 64);
        assert!(name.chars().all(|c| c == 'é'));
    }

    #[test]
    fn encrypted_password_is_stable_token_shaped_and_bound_to_the_password() {
        let user = Uuid::new_v4();
        let a = derive_encrypted_password("secret-0123456789abcdef0123456789", user, "hash-1");
        let b = derive_encrypted_password("secret-0123456789abcdef0123456789", user, "hash-1");
        assert_eq!(a, b, "same inputs, same value");
        assert!(crate::services::auth_service::validate_supplied_token(&a).is_ok());
        assert_ne!(
            a,
            derive_encrypted_password("secret-0123456789abcdef0123456789", user, "hash-2"),
            "a password change rotates it"
        );
        assert_ne!(
            a,
            derive_encrypted_password(
                "secret-0123456789abcdef0123456789",
                Uuid::new_v4(),
                "hash-1"
            ),
            "per user"
        );
        assert_ne!(
            a,
            derive_encrypted_password("another-secret-0123456789abcdef01", user, "hash-1"),
            "per server secret"
        );
    }

    #[test]
    fn only_a_local_user_with_a_password_hash_gets_an_encrypted_password() {
        assert_eq!(
            local_password_hash("local", Some("$argon2id$h".into())),
            Ok("$argon2id$h".to_string())
        );
        for (provider, hash) in [
            ("ldap", Some("placeholder".to_string())),
            ("saml", Some("h".into())),
            ("oidc", Some("h".into())),
            ("ci", Some("h".into())),
            ("ldap", None),
            ("local", None),
            ("local", Some(String::new())),
        ] {
            assert_eq!(
                local_password_hash(provider, hash.clone()),
                Err(NO_LOCAL_PASSWORD),
                "{provider} {hash:?}"
            );
        }
    }

    #[test]
    fn partition_keeps_one_matching_token_and_revokes_the_rest() {
        let (keep, dup, old) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let (current, stale) = partition_live_tokens(
            vec![
                (old, "deadbeef".into()),
                (keep, "abcdef01".into()),
                (dup, "abcdef01".into()),
            ],
            "abcdef01",
        );
        assert!(current);
        assert_eq!(stale, vec![old, dup]);

        let (current, stale) = partition_live_tokens(vec![(old, "deadbeef".into())], "abcdef01");
        assert!(!current);
        assert_eq!(stale, vec![old]);

        assert_eq!(partition_live_tokens(vec![], "abcdef01"), (false, vec![]));
    }

    fn caller(
        scopes: Option<Vec<&str>>,
        repos: crate::models::access_scope::AccessScope,
    ) -> crate::api::middleware::auth::AuthExtension {
        crate::api::middleware::auth::AuthExtension {
            user_id: Uuid::new_v4(),
            username: "u1".into(),
            is_api_token: scopes.is_some(),
            scopes: scopes.map(|s| s.into_iter().map(String::from).collect()),
            allowed_repo_ids: repos,
            ..Default::default()
        }
    }

    #[test]
    fn encrypted_password_is_refused_to_narrower_credentials() {
        use crate::models::access_scope::AccessScope;
        let restricted = AccessScope::Restricted(vec![Uuid::new_v4()]);
        // Only a password (Basic) caller may have it.
        assert_eq!(
            encrypted_password_refusal(&caller(None, AccessScope::Admin)),
            None
        );
        // Any token is refused: a read-only or write token and any
        // repository-restricted one would be widened (R10); a full wildcard
        // API token or an access JWT would be outlived (R31).
        let mut jwt = caller(None, AccessScope::Admin);
        jwt.iat_ms = Some(1);
        assert_eq!(encrypted_password_refusal(&jwt), Some(TOKEN_NO_PASSWORD));
        for (scopes, repos) in [
            (Some(vec!["*"]), AccessScope::Admin),
            (Some(vec!["read:artifacts"]), AccessScope::Admin),
            (
                Some(vec!["read:artifacts", "write:artifacts"]),
                AccessScope::Admin,
            ),
            (Some(vec!["read:artifacts"]), restricted.clone()),
            (Some(vec!["*"]), restricted.clone()),
            (None, restricted.clone()),
        ] {
            assert_eq!(
                encrypted_password_refusal(&caller(scopes.clone(), repos.clone())),
                Some(TOKEN_NO_PASSWORD),
                "{scopes:?} {repos:?}"
            );
        }
    }

    #[tokio::test]
    async fn repo_restricted_read_token_gets_403_and_no_wider_token() {
        use crate::models::access_scope::AccessScope;
        // The refusal happens before any database access, so no token row
        // can be minted for this caller.
        let state = super::super::tests::test_state();
        let ext = caller(
            Some(vec!["read:artifacts"]),
            AccessScope::Restricted(vec![Uuid::new_v4()]),
        );
        let resp = encrypted_password(State(state), CompatUser(ext))
            .await
            .unwrap_err()
            .into_response();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(body.contains("\"errors\""), "{body}");
        assert!(!body.contains('_'), "no credential in the body: {body}");
    }
}
