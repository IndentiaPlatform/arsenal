//! Web-UI gateway login and logout (plan task 12.1).
//!
//! **Security-critical.** `POST /ui/api/v1/ui/auth/login` takes
//! `{user,password,type}` and is the only anonymous route of the gateway
//! (`platform::anonymous`). It does not verify anything itself: it hands the
//! credentials to the fork's own web login ([`auth::login`]), so lockout,
//! the SSO local-login policy, TOTP, the bcrypt timing pad and the audit rows
//! all apply unchanged, and the answer's session is the native `HttpOnly`,
//! `SameSite=Strict` `ak_access_token` cookie. A cookie-authenticated
//! mutation therefore still falls under the native CSRF contract
//! (`X-Requested-With`), and the session authorizes exactly what a native web
//! login authorizes.
//!
//! The native login route sits behind the login rate limiter, which this
//! path does not; the HTTP Basic password budget stands in for it: a spent
//! `(username, IP)` failure budget answers `429` before any bcrypt, and each
//! refused login is charged to it and to the per-IP pad budget shared with
//! `/api/v1/auth/login`.
//!
//! The tokens stay in the cookies: the body never carries them. A login that
//! needs a second factor gets the native answer unchanged (no cookie, a
//! TOTP ticket), so the UI can finish it on the native routes.

use axum::{
    body::Bytes,
    extract::State,
    http::{
        header::{RETRY_AFTER, SET_COOKIE},
        HeaderMap, HeaderValue, StatusCode,
    },
    response::{IntoResponse, Response},
    routing::post,
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::json;

use crate::api::handlers::auth::{self, LoginRequest};
use crate::api::middleware::rate_limit::{
    basic_password_budget, BasicPasswordBudget, LoginPadBudget,
};
use crate::api::SharedState;
use crate::compat::access::common::access_error;
use crate::compat::auth::CompatUser;

/// The gateway's login route.
pub const LOGIN: &str = "/ui/api/v1/ui/auth/login";
/// The gateway's logout route.
pub const LOGOUT: &str = "/ui/api/v1/ui/auth/logout";

/// Refusal of a login without the UI's `X-Requested-With` header.
pub const XHR_REQUIRED: &str = "X-Requested-With header is required";
/// Refusal of a body that is not `{user,password}`.
pub const BAD_BODY: &str = "Body must contain user and password";
/// Refusal of wrong credentials (uniform for every reason).
pub const BAD_CREDENTIALS: &str = "Bad credentials";
/// Refusal once the failure budget is spent.
pub const TOO_MANY: &str = "Too many authentication attempts, retry later";

/// The routes of task 12.1.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(LOGIN, post(login))
        .route(LOGOUT, post(logout))
}

/// The login body. `type` is `"login"` from the UI; nothing else is offered.
#[derive(Debug, Deserialize)]
struct UiLogin {
    user: String,
    password: String,
}

/// Parse and check a login request's shape, before any credential work.
fn parse_login(headers: &HeaderMap, body: &[u8]) -> Result<UiLogin, Response> {
    if !headers.contains_key("x-requested-with") {
        return Err(access_error(StatusCode::BAD_REQUEST, XHR_REQUIRED));
    }
    match serde_json::from_slice::<UiLogin>(body) {
        // `\0` would reach the driver as a bound parameter (#3673).
        Ok(l) if !l.user.is_empty() && !l.user.contains('\0') => Ok(l),
        _ => Err(access_error(StatusCode::BAD_REQUEST, BAD_BODY)),
    }
}

async fn login(State(state): State<SharedState>, headers: HeaderMap, body: Bytes) -> Response {
    let req = match parse_login(&headers, &body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let budget = basic_password_budget(&req.user).await;
    if let BasicPasswordBudget::Refused(secs) = budget {
        let mut resp = access_error(StatusCode::TOO_MANY_REQUESTS, TOO_MANY);
        resp.headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from(secs));
        return resp;
    }
    let pad = LoginPadBudget {
        within_budget: budget.pad_allowed(),
    };
    let native = auth::login(
        State(state),
        headers,
        Some(Extension(pad)),
        crate::api::extractors::Json(LoginRequest {
            username: req.user.clone(),
            password: req.password,
        }),
    )
    .await
    .unwrap_or_else(IntoResponse::into_response);
    if native.status() == StatusCode::UNAUTHORIZED {
        budget.record_failure().await;
    }
    session_answer(native, &req.user)
}

/// The gateway's answer to the native login answer `native`.
///
/// - a session (`200` with cookies): `200 {"name":user}` with the cookies
///   and nothing else, so no token reaches the body;
/// - `401`: the Access envelope, one text for every reason;
/// - anything else (a TOTP challenge, `403`, `429`, `503`): unchanged.
fn session_answer(native: Response, user: &str) -> Response {
    let cookies: Vec<HeaderValue> = native
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .cloned()
        .collect();
    match native.status() {
        StatusCode::OK if !cookies.is_empty() => {
            let mut resp = Json(json!({ "name": user })).into_response();
            for c in cookies {
                resp.headers_mut().append(SET_COOKIE, c);
            }
            resp
        }
        StatusCode::UNAUTHORIZED => access_error(StatusCode::UNAUTHORIZED, BAD_CREDENTIALS),
        _ => native,
    }
}

/// `POST /ui/api/v1/ui/auth/logout`: the native logout (revokes the
/// session's refresh-token family, clears the cookies, audit row).
async fn logout(
    State(state): State<SharedState>,
    headers: HeaderMap,
    CompatUser(user): CompatUser,
) -> Response {
    auth::logout(State(state), headers, Extension(Some(user)), None)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn body_of(resp: Response) -> Bytes {
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded JSON body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        body
    }

    fn xhr() -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            "x-requested-with",
            HeaderValue::from_static("XMLHttpRequest"),
        );
        h
    }

    #[test]
    fn login_needs_the_ui_header_and_a_user() {
        let body = br#"{"user":"admin","password":"pw","type":"login"}"#;
        assert!(parse_login(&xhr(), body).is_ok());
        assert_eq!(
            parse_login(&HeaderMap::new(), body).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        for bad in [
            &b""[..],
            br#"{"user":"admin"}"#,
            br#"{"username":"admin","password":"pw"}"#,
            br#"{"user":"","password":"pw"}"#,
            b"{\"user\":\"a\\u0000b\",\"password\":\"pw\"}",
        ] {
            assert_eq!(
                parse_login(&xhr(), bad).unwrap_err().status(),
                StatusCode::BAD_REQUEST,
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    /// A native session answer as `auth::login` builds it.
    fn native_session() -> Response {
        let mut headers = HeaderMap::new();
        auth::set_auth_cookies(&mut headers, "acc.ess.tok", "ref.resh.tok", 1800, false);
        let mut resp = Json(json!({
            "access_token": "acc.ess.tok",
            "refresh_token": "ref.resh.tok",
        }))
        .into_response();
        resp.headers_mut().extend(headers);
        resp
    }

    #[tokio::test]
    async fn a_session_keeps_the_native_cookie_flags_and_no_token_in_the_body() {
        let resp = session_answer(native_session(), "admin");
        assert_eq!(resp.status(), StatusCode::OK);
        let cookies: Vec<String> = resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        let access = cookies
            .iter()
            .find(|c| c.starts_with("ak_access_token="))
            .expect("session cookie");
        assert!(access.contains("HttpOnly"), "{access}");
        assert!(access.contains("SameSite=Strict"), "{access}");
        assert!(access.contains("Path=/;"), "{access}");
        let body = body_of(resp).await;
        let text = String::from_utf8_lossy(&body);
        assert!(!text.contains("tok"), "{text}");
        assert_eq!(text, r#"{"name":"admin"}"#);
    }

    #[tokio::test]
    async fn a_wrong_password_is_a_uniform_401_without_a_cookie() {
        let native =
            crate::error::AppError::Authentication("Invalid credentials".into()).into_response();
        let resp = session_answer(native, "admin");
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert!(resp.headers().get(SET_COOKIE).is_none());
        let body = body_of(resp).await;
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["errors"][0]["message"], BAD_CREDENTIALS);
    }

    #[test]
    fn a_challenge_without_a_session_passes_through() {
        // A TOTP challenge is a 200 without cookies: the UI needs its ticket.
        let native = Json(json!({"totp_required": true, "totp_token": "t"})).into_response();
        let resp = session_answer(native, "admin");
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers().get(SET_COOKIE).is_none());
        let refused = StatusCode::FORBIDDEN.into_response();
        assert_eq!(session_answer(refused, "u").status(), StatusCode::FORBIDDEN);
    }

    /// The session is the native web session: the cookie it sets is the one
    /// the native extractor reads, and only `login` is anonymous.
    #[test]
    fn only_login_is_anonymous() {
        use crate::compat::auth::anonymous_may_reach;
        use axum::http::Method;
        assert!(anonymous_may_reach(&Method::POST, LOGIN));
        assert!(!anonymous_may_reach(&Method::POST, LOGOUT));
        assert!(!anonymous_may_reach(
            &Method::GET,
            "/ui/api/v1/access/api/ui/user/current"
        ));
        assert!(!anonymous_may_reach(
            &Method::GET,
            "/access/api/ui/user/current"
        ));
    }
}
