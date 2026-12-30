//! The legacy Artifactory token endpoint, `POST /artifactory/api/security/token`
//! (REQ-CLI-003/004/005, the CLI's session token).
//!
//! `jf` configured with a user and password calls this once, form-encoded,
//! with `username=<self>`, `scope=member-of-groups:*`, `expires_in` and
//! `refreshable=true`, then sends `Authorization: Bearer <access_token>` on
//! every call and refreshes with `grant_type=refresh_token`. The layer maps
//! both onto the fork's own login session: the pair is an ordinary access
//! and refresh JWT pair ([`AuthService::generate_tokens_with_scope`]), its
//! refresh `jti` is recorded, and a refresh goes through
//! [`AuthService::refresh_tokens`], so rotation and replay detection (a used
//! refresh token stops working) are the fork's.
//!
//! Limits, kept fail-closed until the access-token API (PLAN 1.7) lands:
//! - only a caller authenticated by its password, or by its encrypted
//!   password (what `jf config add` stores), may mint a pair. A caller
//!   holding any other token (JWT or API token) is refused, because the fork's
//!   lifetime cap (#3460) needs the presenting credential's expiry, which the
//!   auth extension does not carry;
//! - a `member-of-groups:<g>` scope narrows the token to the groups' rights
//!   (REQ-SECURITY-040): it is minted by the access-token core
//!   ([`super::access_tokens::mint`]), like an `applied-permissions/groups:`
//!   token, and recorded so it can be listed and revoked;
//! - the minted token carries the caller's own scope ceiling and repository
//!   allow-list, so it can never be wider than the credential that asked.
//!   `expires_in` is validated but the access token lives the configured
//!   session TTL, which the response reports.

use axum::{
    extract::{FromRequest, Request, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Extension, Form, Json, Router,
};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::error::AppError;
use crate::services::auth_service::{AuthService, TokenPair};

use super::access_tokens::{
    self, mint, parse_expires_in, parse_legacy_scope, Applied, Caller, MintRequest,
};
use super::auth::{CompatPrincipal, CredentialRejected, BAD_CREDENTIALS};
use super::error::ArtifactoryError;
use super::system::derive_encrypted_password;

/// The legacy token endpoint. The auth layer lets requests without (or with
/// a rejected) credential through here, so the refresh grant can be served.
pub const TOKEN_ENDPOINT: &str = "/artifactory/api/security/token";

/// Scope reported when the caller sent none.
pub const DEFAULT_SCOPE: &str = "member-of-groups:*";

/// The routes, mounted by [`super::router`].
pub fn routes() -> Router<SharedState> {
    Router::new().route(TOKEN_ENDPOINT, post(create_or_refresh).get(list))
}

/// `GET api/security/token`: the legacy token list `{tokens:[...]}`
/// (REQ-ACCESS-038), the same metadata as `GET /access/api/v1/tokens`
/// (an admin sees every user's persisted tokens, anyone else their own).
/// Only the `POST` is reachable without a credential ([`super::auth`]).
async fn list(
    State(state): State<SharedState>,
    Extension(principal): Extension<CompatPrincipal>,
) -> Result<Response, ArtifactoryError> {
    let ext = principal
        .user()
        .ok_or_else(|| ArtifactoryError::unauthorized(super::auth::AUTH_REQUIRED))?;
    let tokens = access_tokens::listed_tokens(&state.db, ext).await?;
    Ok(Json(json!({ "tokens": tokens })).into_response())
}

/// Form fields of `POST api/security/token` (DEEP-REST-008).
#[derive(Debug, Default, Deserialize)]
pub struct TokenForm {
    pub grant_type: Option<String>,
    pub username: Option<String>,
    pub scope: Option<String>,
    pub expires_in: Option<String>,
    pub refreshable: Option<String>,
    pub refresh_token: Option<String>,
    pub access_token: Option<String>,
    pub audience: Option<String>,
}

/// What a validated form asks for.
#[derive(Debug, PartialEq, Eq)]
enum Grant {
    Create {
        refreshable: bool,
        scope: String,
        applied: Applied,
    },
    Refresh {
        refresh_token: String,
    },
}

async fn create_or_refresh(
    State(state): State<SharedState>,
    Extension(principal): Extension<CompatPrincipal>,
    rejected: Option<Extension<CredentialRejected>>,
    request: Request,
) -> Result<Response, ArtifactoryError> {
    let basic_password = basic_password(request.headers());
    let form = parse_form(request).await?;
    let auth = AuthService::new(state.db.clone(), Arc::new(state.config.clone()));
    match validate(&form)? {
        Grant::Refresh { refresh_token }
            if crate::compat::access::refresh::is_opaque(&refresh_token) =>
        {
            // A compat access token's opaque refresh secret (REQ-ACCESS-036).
            let policy_max = super::access_tokens::policy_max_secs(&state).await;
            let r = crate::compat::access::refresh::refresh(&state, &refresh_token, policy_max)
                .await
                .map_err(|_| ArtifactoryError::unauthorized("Invalid refresh token"))?;
            Ok(token_response(&r.pair, true, &r.scope))
        }
        Grant::Refresh { refresh_token } => {
            let (_user, pair) = auth
                .refresh_tokens(&refresh_token)
                .await
                .map_err(|_| ArtifactoryError::unauthorized("Invalid refresh token"))?;
            Ok(token_response(&pair, true, DEFAULT_SCOPE))
        }
        Grant::Create {
            refreshable,
            scope,
            applied,
        } => {
            let caller = match principal.user() {
                Some(ext) => ext.clone(),
                None if rejected.is_some() => {
                    return Err(ArtifactoryError::unauthorized(BAD_CREDENTIALS))
                }
                None => return Err(ArtifactoryError::unauthorized(super::auth::AUTH_REQUIRED)),
            };
            let password_equivalent = (!caller.is_api_token && caller.iat_ms.is_none())
                || is_encrypted_password(&state, &caller, basic_password.as_deref()).await?;
            check_caller(&caller, form.username.as_deref(), password_equivalent)?;
            if let Applied::Groups(_) = applied {
                return mint_narrowed(&state, &caller, &form, refreshable, scope, applied).await;
            }
            let user = auth.load_active_user(caller.user_id).await?;
            let allowed: Option<Vec<Uuid>> = caller.allowed_repo_ids.clone().into();
            let pair = auth.generate_tokens_with_scope(&user, caller.scopes.clone(), allowed)?;
            if refreshable {
                auth.persist_refresh_jti_from_pair(&pair, user.id).await?;
            }
            Ok(token_response(&pair, refreshable, &scope))
        }
    }
}

/// The form body. Content type is not enforced beyond what `Form` checks;
/// a missing body is an empty form.
async fn parse_form(request: Request) -> Result<TokenForm, ArtifactoryError> {
    let is_form = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/x-www-form-urlencoded"));
    if !is_form {
        return Err(ArtifactoryError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Expected application/x-www-form-urlencoded",
        ));
    }
    let Form(form) = Form::<TokenForm>::from_request(request, &())
        .await
        .map_err(|e| ArtifactoryError::bad_request(e.body_text()))?;
    Ok(form)
}

fn parse_bool(field: &str, value: Option<&str>) -> Result<bool, ArtifactoryError> {
    match value.map(str::trim) {
        None | Some("") => Ok(false),
        Some(v) if v.eq_ignore_ascii_case("true") => Ok(true),
        Some(v) if v.eq_ignore_ascii_case("false") => Ok(false),
        Some(v) => Err(ArtifactoryError::bad_request(format!(
            "Invalid value for {field}: {v}"
        ))),
    }
}

/// Validate the form into a [`Grant`], without touching the database.
fn validate(form: &TokenForm) -> Result<Grant, ArtifactoryError> {
    if let Some(e) = form.expires_in.as_deref().map(str::trim) {
        if !e.is_empty() && e.parse::<u64>().is_err() {
            return Err(ArtifactoryError::bad_request(format!(
                "Invalid value for expires_in: {e}"
            )));
        }
    }
    let refreshable = parse_bool("refreshable", form.refreshable.as_deref())?;
    match form.grant_type.as_deref().map(str::trim) {
        Some("refresh_token") => {
            let refresh_token = form
                .refresh_token
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| ArtifactoryError::bad_request("Missing refresh_token"))?;
            Ok(Grant::Refresh {
                refresh_token: refresh_token.to_string(),
            })
        }
        None | Some("") | Some("client_credentials") => {
            let scope = form
                .scope
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let (applied, scope) = parse_legacy_scope(scope)?;
            Ok(Grant::Create {
                refreshable,
                scope,
                applied,
            })
        }
        Some(other) => Err(ArtifactoryError::bad_request(format!(
            "Unsupported grant_type: {other}"
        ))),
    }
}

/// A `member-of-groups:<g>` token, through the access-token core. The caller
/// already passed [`check_caller`] (itself, by password or equivalent).
async fn mint_narrowed(
    state: &SharedState,
    caller: &AuthExtension,
    form: &TokenForm,
    refreshable: bool,
    scope: String,
    applied: Applied,
) -> Result<Response, ArtifactoryError> {
    let req = MintRequest {
        username: None,
        applied,
        scope,
        expires_in: parse_expires_in(form.expires_in.as_deref().map(str::trim))?,
        refreshable,
        reference: false,
        force_revocable: false,
        description: None,
        audience: form.audience.clone(),
    };
    let minted = mint(
        state,
        &Caller {
            ext: caller,
            password_equivalent: true,
            secret: None,
        },
        &req,
    )
    .await?;
    Ok(access_tokens::token_response(access_tokens::token_body(
        &minted.pair,
        minted.expires_in,
        refreshable,
        &req.scope,
        Some(minted.token_id),
        None,
    )))
}

/// The password of a Basic `Authorization` header, if any.
fn basic_password(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, encoded) = value.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let decoded = String::from_utf8(decoded).ok()?;
    decoded.split_once(':').map(|(_, pw)| pw.to_string())
}

/// Whether an API-token caller presented its *encrypted password*
/// (`api/security/encryptedPassword`, which `jf config add` stores and sends
/// as the Basic password). That value is derived from the current password
/// hash and rotates with it, so it stands for the password itself.
async fn is_encrypted_password(
    state: &SharedState,
    caller: &AuthExtension,
    presented: Option<&str>,
) -> Result<bool, ArtifactoryError> {
    let Some(presented) = presented.filter(|_| caller.is_api_token) else {
        return Ok(false);
    };
    let password_hash: Option<String> =
        arsenal_store::query_scalar("SELECT password_hash FROM users WHERE id = $1")
            .bind(caller.user_id)
            .fetch_optional(&state.db)
            .await
            .map_err(|e| AppError::Database(e.to_string()))?
            .flatten();
    let expected = derive_encrypted_password(
        &state.config.jwt_secret,
        caller.user_id,
        password_hash.as_deref().unwrap_or_default(),
    );
    Ok(constant_time_eq(expected.as_bytes(), presented.as_bytes()))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A caller may mint only for itself, and only from a password (or an
/// equivalent) credential.
fn check_caller(
    caller: &AuthExtension,
    username: Option<&str>,
    password_equivalent: bool,
) -> Result<(), ArtifactoryError> {
    if let Some(name) = username.map(str::trim).filter(|n| !n.is_empty()) {
        if name != caller.username {
            return Err(ArtifactoryError::forbidden(format!(
                "User {} may not create a token for {name}",
                caller.username
            )));
        }
    }
    if !password_equivalent {
        return Err(ArtifactoryError::forbidden(
            "Token creation requires username and password credentials",
        ));
    }
    Ok(())
}

fn token_response(pair: &TokenPair, refreshable: bool, scope: &str) -> Response {
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(token_body(pair, refreshable, scope)),
    )
        .into_response()
}

/// The OAuth-style body (DEEP-REST-064): `refresh_token` only when asked for.
fn token_body(pair: &TokenPair, refreshable: bool, scope: &str) -> Value {
    let mut body = json!({
        "access_token": pair.access_token,
        "expires_in": pair.expires_in,
        "scope": scope,
        "token_type": "Bearer",
    });
    if refreshable {
        body["refresh_token"] = json!(pair.refresh_token);
    }
    body
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_token_list_needs_a_credential() {
        // REQ-ACCESS-038: only the POST (refresh grant) passes without one.
        use axum::http::Method;
        assert!(!super::super::auth::anonymous_may_reach(
            &Method::GET,
            TOKEN_ENDPOINT
        ));
        assert!(super::super::auth::anonymous_may_reach(
            &Method::POST,
            TOKEN_ENDPOINT
        ));
    }

    fn form(pairs: &[(&str, &str)]) -> TokenForm {
        let encoded = serde_urlencoded::to_string(pairs).unwrap();
        serde_urlencoded::from_str(&encoded).unwrap()
    }

    #[test]
    fn cli_session_form_is_a_refreshable_create() {
        let f = form(&[
            ("username", "admin"),
            ("scope", "member-of-groups:*"),
            ("expires_in", "3600"),
            ("refreshable", "true"),
        ]);
        assert_eq!(
            validate(&f).unwrap(),
            Grant::Create {
                refreshable: true,
                scope: "member-of-groups:*".into(),
                applied: Applied::User,
            }
        );
    }

    #[test]
    fn refreshable_defaults_to_false_and_scope_to_all_groups() {
        assert_eq!(
            validate(&TokenForm::default()).unwrap(),
            Grant::Create {
                refreshable: false,
                scope: DEFAULT_SCOPE.into(),
                applied: Applied::User,
            }
        );
    }

    #[test]
    fn refresh_grant_needs_a_refresh_token() {
        let f = form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", "r"),
            ("access_token", "a"),
        ]);
        assert_eq!(
            validate(&f).unwrap(),
            Grant::Refresh {
                refresh_token: "r".into()
            }
        );
        let f = form(&[("grant_type", "refresh_token")]);
        assert_eq!(validate(&f).unwrap_err().status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn bad_fields_are_400() {
        for f in [
            form(&[("expires_in", "soon")]),
            form(&[("refreshable", "maybe")]),
            form(&[("grant_type", "password")]),
            form(&[("scope", "member-of-groups:")]),
            form(&[("scope", "applied-permissions/admin")]),
        ] {
            assert_eq!(validate(&f).unwrap_err().status, StatusCode::BAD_REQUEST);
        }
        let f = form(&[("scope", "api:* member-of-groups:*")]);
        assert!(validate(&f).is_ok());
        let f = form(&[("scope", "member-of-groups:readers")]);
        assert!(matches!(
            validate(&f).unwrap(),
            Grant::Create { applied: Applied::Groups(g), .. } if g == ["readers"]
        ));
    }

    fn alice() -> AuthExtension {
        AuthExtension {
            username: "alice".into(),
            ..Default::default()
        }
    }

    #[test]
    fn only_password_callers_mint_for_themselves() {
        assert!(check_caller(&alice(), Some("alice"), true).is_ok());
        assert!(check_caller(&alice(), None, true).is_ok());
        let e = check_caller(&alice(), Some("bob"), true).unwrap_err();
        assert_eq!(e.status, StatusCode::FORBIDDEN);
        let e = check_caller(&alice(), None, false).unwrap_err();
        assert_eq!(e.status, StatusCode::FORBIDDEN);
    }

    #[test]
    fn basic_password_is_read_from_the_header() {
        use base64::engine::general_purpose::STANDARD;
        let mut h = HeaderMap::new();
        assert_eq!(basic_password(&h), None);
        let v = format!("Basic {}", STANDARD.encode("alice:p:w"));
        h.insert(header::AUTHORIZATION, v.parse().unwrap());
        assert_eq!(basic_password(&h).as_deref(), Some("p:w"));
        h.insert(header::AUTHORIZATION, "Bearer abc".parse().unwrap());
        assert_eq!(basic_password(&h), None);
    }

    #[test]
    fn constant_time_eq_compares_whole_values() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }

    #[test]
    fn body_has_refresh_token_only_when_refreshable() {
        let pair = TokenPair {
            access_token: "a".into(),
            refresh_token: "r".into(),
            expires_in: 1800,
        };
        let b = token_body(&pair, true, DEFAULT_SCOPE);
        assert_eq!(b["refresh_token"], "r");
        assert_eq!(b["token_type"], "Bearer");
        assert_eq!(b["expires_in"], 1800);
        let b = token_body(&pair, false, DEFAULT_SCOPE);
        assert!(b.get("refresh_token").is_none());
        assert_eq!(b["access_token"], "a");
    }
}
