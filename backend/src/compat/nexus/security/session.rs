//! UI sessions: `POST|DELETE /service/rapture/session` and the `NXSESSIONID`
//! cookie (REQ-NEXUS-SECURITY-041, 042; REQ-NEXUS-SYSTEM-052).
//!
//! The login form carries `username` and `password`, each Base64-encoded on
//! its own. The pair is verified through the fork's own Basic-password path
//! ([`try_resolve_auth_outcome`]: same bcrypt budget, timing pad, lockout and
//! audit as every other password check), and a verified password gets an
//! opaque server-side session: a row in `nexus_sessions` (migration 646)
//! whose uuid is the cookie value. [`super::super::auth::nexus_auth_middleware`]
//! accepts the cookie as a principal when no `Authorization` credential was
//! presented ([`resolve`]); Basic authentication never creates a session.
//!
//! A session ends on logout, after [`IDLE_TIMEOUT_SECS`] without a request
//! (Nexus's default 30 minute session timeout), when its user is deactivated
//! or deleted, or when the user's password changes after it was created.

use std::sync::Arc;

use arsenal_store::StorePool;
use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::Response,
    routing::post,
    Router,
};
use base64::Engine;
use uuid::Uuid;

use crate::api::middleware::auth::{
    try_resolve_auth_outcome, AuthExtension, AuthOutcome, ExtractedToken,
};
use crate::compat::nexus::sealed::lookup_id;
use crate::models::access_scope::AccessScope;
use crate::services::auth_service::AuthService;

/// The login/logout endpoint (outside `/service/rest`).
pub const SESSION_PATH: &str = "/service/rapture/session";
/// The session cookie name.
pub const COOKIE_NAME: &str = "NXSESSIONID";
/// A session idle for longer than this no longer authenticates.
pub const IDLE_TIMEOUT_SECS: i64 = 30 * 60;
/// `last_seen` is rewritten at most this often per session.
const TOUCH_INTERVAL_SECS: i64 = 60;

/// The cookie that clears the session in the browser (Jetty's shape).
pub const DELETE_COOKIE: &str =
    "NXSESSIONID=deleteMe; Path=/; Max-Age=0; Expires=Thu, 01-Jan-1970 00:00:00 GMT; SameSite=lax";

/// `Set-Cookie` of a new session: `Secure` when the request came in over
/// TLS (plain HTTP, as the oracle runs, has none).
pub fn session_cookie(id: Uuid, secure: bool) -> String {
    let flag = if secure { "; Secure" } else { "" };
    format!("{COOKIE_NAME}={id}; Path=/; HttpOnly; SameSite=lax{flag}")
}

/// Whether the request reached the TLS-terminating proxy over HTTPS. Only
/// ever adds `Secure`, so the header needs no trust.
fn over_tls(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("https"))
}

/// The `NXSESSIONID` cookie of a request, when present and a uuid.
pub fn session_id(headers: &HeaderMap) -> Option<Uuid> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE_NAME)
        .and_then(|(_, value)| Uuid::parse_str(value.trim().trim_matches('"')).ok())
}

/// The `username` and `password` of a login form, each Base64-decoded.
/// `None` when a field is missing, not Base64 or not UTF-8 (all answered
/// `403`; Nexus answers 500 there, see the spec's gap note).
pub fn login_credentials(body: &[u8]) -> Option<(String, String)> {
    let mut username = None;
    let mut password = None;
    for (k, v) in url::form_urlencoded::parse(body) {
        match k.as_ref() {
            "username" => username = Some(decode_field(&v)?),
            "password" => password = Some(decode_field(&v)?),
            _ => {}
        }
    }
    Some((username?, password?))
}

fn decode_field(value: &str) -> Option<String> {
    let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(compact)
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// Whether a resolved login is a plain password login (not a JWT or token
/// presented as the password, which could carry a narrower scope than the
/// full session would).
fn is_password_login(ext: &AuthExtension) -> bool {
    !ext.is_api_token && ext.scopes.is_none() && ext.iat_ms.is_none()
}

/// State of the session routes.
#[derive(Clone)]
pub struct SessionState {
    pub auth_service: Arc<AuthService>,
}

/// `POST` (login) and `DELETE` (logout) on [`SESSION_PATH`]. Mounted outside
/// the Nexus authentication layer: the handlers read the form or the cookie
/// themselves.
pub fn routes<S: Clone + Send + Sync + 'static>(auth_service: Arc<AuthService>) -> Router<S> {
    Router::new()
        .route(SESSION_PATH, post(login).delete(logout))
        .with_state(SessionState { auth_service })
}

fn respond(status: StatusCode, set_cookie: Option<&str>) -> Response {
    let mut resp = Response::builder()
        .status(status)
        .header("X-Frame-Options", "DENY");
    if let Some(c) = set_cookie {
        resp = resp.header(header::SET_COOKIE, c);
    }
    resp.body(Body::empty()).expect("static response parts")
}

fn with_retry_after(mut resp: Response, secs: u64) -> Response {
    resp.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    resp
}

async fn login(State(state): State<SessionState>, headers: HeaderMap, body: Bytes) -> Response {
    let Some((username, password)) = login_credentials(&body) else {
        return respond(StatusCode::FORBIDDEN, None);
    };
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
    let outcome =
        try_resolve_auth_outcome(&state.auth_service, ExtractedToken::Basic(&basic), false).await;
    let user_id = match outcome {
        AuthOutcome::Resolved(ext) if is_password_login(&ext) => ext.user_id,
        AuthOutcome::Overloaded => {
            return with_retry_after(respond(StatusCode::SERVICE_UNAVAILABLE, None), 1)
        }
        AuthOutcome::RateLimited(secs) => {
            return with_retry_after(respond(StatusCode::TOO_MANY_REQUESTS, None), secs)
        }
        _ => return respond(StatusCode::FORBIDDEN, None),
    };
    match create(state.auth_service.db(), user_id).await {
        Ok(id) => {
            crate::api::middleware::request_span::record_user(&username);
            respond(
                StatusCode::NO_CONTENT,
                Some(&session_cookie(id, over_tls(&headers))),
            )
        }
        Err(e) => {
            tracing::warn!(error = %e, "nexus: creating a UI session failed");
            respond(StatusCode::INTERNAL_SERVER_ERROR, None)
        }
    }
}

async fn logout(State(state): State<SessionState>, headers: HeaderMap) -> Response {
    let live = match session_id(&headers) {
        Some(id) => match delete(state.auth_service.db(), id).await {
            Ok(live) => live,
            Err(e) => {
                tracing::warn!(error = %e, "nexus: deleting a UI session failed");
                return respond(StatusCode::INTERNAL_SERVER_ERROR, None);
            }
        },
        None => false,
    };
    respond(StatusCode::NO_CONTENT, live.then_some(DELETE_COOKIE))
}

/// Store a new session for `user_id` and return its id. Expired sessions are
/// purged on the way.
pub async fn create(db: &StorePool, user_id: Uuid) -> arsenal_store::Result<Uuid> {
    arsenal_store::query(
        "DELETE FROM nexus_sessions WHERE last_seen < NOW() - make_interval(secs => $1)",
    )
    .bind(IDLE_TIMEOUT_SECS as f64)
    .execute(db)
    .await?;
    let id = Uuid::new_v4();
    // The row is keyed by a digest of the cookie, never the cookie itself.
    arsenal_store::query("INSERT INTO nexus_sessions (id, user_id) VALUES ($1, $2)")
        .bind(lookup_id(id))
        .bind(user_id)
        .execute(db)
        .await?;
    Ok(id)
}

/// Remove session `id`; true when it was live (existed and not expired).
pub async fn delete(db: &StorePool, id: Uuid) -> arsenal_store::Result<bool> {
    let live: Option<bool> = arsenal_store::query_scalar(
        "DELETE FROM nexus_sessions WHERE id = $1 \
         RETURNING last_seen >= NOW() - make_interval(secs => $2)",
    )
    .bind(lookup_id(id))
    .bind(IDLE_TIMEOUT_SECS as f64)
    .fetch_optional(db)
    .await?;
    Ok(live.unwrap_or(false))
}

type SessionRow = (Uuid, String, String, bool, bool, bool);

/// The principal of live session `id`, refreshing its idle clock. `None`
/// for an unknown, expired or revoked session (the caller then treats the
/// request as carrying no credential).
pub async fn resolve(db: &StorePool, id: Uuid) -> arsenal_store::Result<Option<AuthExtension>> {
    let row: Option<SessionRow> = arsenal_store::query_as(
        "SELECT u.id, u.username, u.email, u.is_admin, u.is_service_account, \
                s.last_seen < NOW() - make_interval(secs => $3) AS stale \
           FROM nexus_sessions s JOIN users u ON u.id = s.user_id \
          WHERE s.id = $1 \
            AND s.last_seen >= NOW() - make_interval(secs => $2) \
            AND u.is_active \
            AND (u.password_changed_at IS NULL OR u.password_changed_at <= s.created_at)",
    )
    .bind(lookup_id(id))
    .bind(IDLE_TIMEOUT_SECS as f64)
    .bind(TOUCH_INTERVAL_SECS as f64)
    .fetch_optional(db)
    .await?;
    let Some((user_id, username, email, is_admin, is_service_account, stale)) = row else {
        return Ok(None);
    };
    if stale {
        arsenal_store::query("UPDATE nexus_sessions SET last_seen = NOW() WHERE id = $1")
            .bind(lookup_id(id))
            .execute(db)
            .await?;
    }
    Ok(Some(AuthExtension {
        user_id,
        username,
        email,
        is_admin,
        is_api_token: false,
        is_service_account,
        scopes: None,
        allowed_repo_ids: AccessScope::Admin,
        iat_ms: None,
    }))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(s)
    }

    fn cookies(values: &[&str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for v in values {
            h.append(header::COOKIE, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn session_cookie_has_the_nexus_shape() {
        let id = Uuid::nil();
        assert_eq!(
            session_cookie(id, false),
            "NXSESSIONID=00000000-0000-0000-0000-000000000000; Path=/; HttpOnly; SameSite=lax"
        );
        assert!(session_cookie(id, true).ends_with("; SameSite=lax; Secure"));
        let mut h = HeaderMap::new();
        assert!(!over_tls(&h));
        h.insert("x-forwarded-proto", "https".parse().unwrap());
        assert!(over_tls(&h));
        assert!(DELETE_COOKIE.starts_with("NXSESSIONID=deleteMe; Path=/; Max-Age=0; Expires="));
        assert!(DELETE_COOKIE.ends_with(" GMT; SameSite=lax"));
    }

    #[test]
    fn session_id_reads_the_cookie_among_others() {
        let id = Uuid::new_v4();
        assert_eq!(
            session_id(&cookies(&[&format!("a=b; NXSESSIONID={id}; c=d")])),
            Some(id)
        );
        assert_eq!(
            session_id(&cookies(&["a=b", &format!("NXSESSIONID=\"{id}\"")])),
            Some(id)
        );
        assert_eq!(session_id(&cookies(&["NXSESSIONID=deleteMe"])), None);
        assert_eq!(session_id(&cookies(&["XNXSESSIONID=x"])), None);
        assert_eq!(session_id(&HeaderMap::new()), None);
    }

    #[test]
    fn login_form_fields_are_base64_each() {
        let body = format!(
            "username={}&password={}&rememberMe=false",
            urlencode(&b64("admin")),
            urlencode(&b64("p@ss:w=rd"))
        );
        assert_eq!(
            login_credentials(body.as_bytes()),
            Some(("admin".into(), "p@ss:w=rd".into()))
        );
    }

    fn urlencode(s: &str) -> String {
        url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
    }

    #[test]
    fn bad_login_forms_are_refused() {
        for body in [
            "".to_string(),
            format!("username={}", b64("admin")),
            format!("password={}", b64("x")),
            format!("username=admin&password={}", b64("x")),
            format!("username={}&password=%%%", b64("admin")),
            format!("username=%2F%2F8%3D&password={}", b64("x")), // not UTF-8
        ] {
            assert_eq!(login_credentials(body.as_bytes()), None, "{body}");
        }
    }

    #[test]
    fn only_password_logins_create_sessions() {
        let base = AuthExtension {
            username: "u".into(),
            ..Default::default()
        };
        assert!(is_password_login(&base));
        assert!(!is_password_login(&AuthExtension {
            iat_ms: Some(1),
            ..base.clone()
        }));
        assert!(!is_password_login(&AuthExtension {
            is_api_token: true,
            ..base.clone()
        }));
        assert!(!is_password_login(&AuthExtension {
            scopes: Some(vec!["read".into()]),
            ..base
        }));
    }

    #[test]
    fn responses_carry_x_frame_options() {
        let r = respond(StatusCode::NO_CONTENT, Some("NXSESSIONID=x"));
        assert_eq!(r.headers()["X-Frame-Options"], "DENY");
        assert_eq!(r.headers()[header::SET_COOKIE], "NXSESSIONID=x");
        let r = with_retry_after(respond(StatusCode::TOO_MANY_REQUESTS, None), 9);
        assert!(r.headers().get(header::SET_COOKIE).is_none());
        assert_eq!(r.headers()[header::RETRY_AFTER], "9");
    }
}
