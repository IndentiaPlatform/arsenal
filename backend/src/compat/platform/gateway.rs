//! Plan task 10.4 (REQ-PLATFORM-038, 039, 042): the OpenID-Connect gateway
//! and the platform logout.
//!
//! The fork is not an OpenID-Connect provider for other services, so the
//! gateway never issues a code, a token or user information. It answers as
//! the original does to everything that is not a registered service:
//!
//! - `GET .../gateway/openid/login` validates its query first, also for an
//!   anonymous caller: no `scope=openid` → `400` "only openid", no
//!   `response_type=code` → `400` "only code"; a valid query names a client
//!   this server does not know → `400`.
//! - `GET .../gateway/openid/logout` → `307` to `<base>/webapp/#/logout`.
//! - `GET .../gateway/openid/userinfo` without a Bearer header → `400`; a
//!   Bearer that is a user token is not an OpenID access token → `401`.
//! - `POST .../gateway/openid/token`: a non-form body → `415`; a form body
//!   → `401` (no client of this server can authenticate).
//! - `GET .../openid/info/<service>` and `POST .../openid/auth/<service>`
//!   are service-to-service: `401` to every caller.
//! - `POST .../system/security/logout` → `204` with no body for any
//!   authenticated caller. Basic callers are stateless and the fork's
//!   session tokens are self-contained JWTs, so there is no server session
//!   to drop; the caller keeps working with its credential.
//!
//! Anonymous reach: `GET` under the gateway and `POST .../openid/token`
//! (see [`super::anonymous`]); no handler here grants anything.

use axum::{
    extract::RawQuery,
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};

use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;

/// The gateway's route prefix.
pub const GATEWAY: &str = "/artifactory/api/system/gateway/openid";

pub const ONLY_OPENID: &str = "Invalid scope: only the 'openid' scope is supported";
pub const ONLY_CODE: &str = "Invalid response type: only response type 'code' is supported";
pub const UNKNOWN_CLIENT: &str = "Unknown client: this server has no registered OpenID clients";
pub const BEARER_REQUIRED: &str =
    "Bearer authentication must be present with an OpenID access token";
pub const NOT_OPENID_TOKEN: &str = "The access token is not an OpenID access token";
pub const FORM_REQUIRED: &str =
    "Unsupported media type: the token request is application/x-www-form-urlencoded";
pub const CLIENT_AUTH_FAILED: &str = "Client authentication failed";
pub const SERVICE_ONLY: &str = "This endpoint is reserved for services";

/// The routes of plan task 10.4. Stateless, so generic over the state.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let g = |s: &str| format!("{GATEWAY}/{s}");
    Router::new()
        .route(&g("login"), get(login))
        .route(&g("logout"), get(logout))
        .route(&g("userinfo"), get(userinfo))
        .route(&g("token"), post(token))
        .route(&g("info/{service}"), get(service_only))
        .route(&g("auth/{service}"), post(service_only))
}

/// The gateway routes that need the application state.
pub fn stateful_routes() -> Router<crate::api::SharedState> {
    Router::new().route(SECURITY_LOGOUT, post(security_logout))
}

/// The platform's session logout route.
pub const SECURITY_LOGOUT: &str = "/artifactory/api/system/security/logout";

/// The values of `key` in a raw query string (form-decoded).
fn query_values(query: Option<&str>, key: &str) -> Vec<String> {
    query
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .filter(|(k, _)| k == key)
                .map(|(_, v)| v.into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The refusal of a login query, in the original's order: scope first,
/// then response type, then the client. Always `Some` on this server.
pub fn login_refusal(query: Option<&str>) -> &'static str {
    let has_openid = query_values(query, "scope")
        .iter()
        .any(|s| s.split_whitespace().any(|t| t == "openid"));
    if !has_openid {
        return ONLY_OPENID;
    }
    if !query_values(query, "response_type")
        .iter()
        .any(|r| r == "code")
    {
        return ONLY_CODE;
    }
    UNKNOWN_CLIENT
}

async fn login(RawQuery(query): RawQuery) -> ArtifactoryError {
    ArtifactoryError::bad_request(login_refusal(query.as_deref()))
}

/// Where the gateway logout sends the browser.
pub fn logout_location(base: &str) -> String {
    format!("{}/webapp/#/logout", base.trim_end_matches('/'))
}

async fn logout(headers: HeaderMap, uri: Uri) -> Response {
    let base = crate::api::extractors::request_base_url_from_request(&headers, Some(&uri));
    (
        StatusCode::TEMPORARY_REDIRECT,
        [(header::LOCATION, logout_location(&base))],
    )
        .into_response()
}

fn header_str(headers: &HeaderMap, name: header::HeaderName) -> &str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// Whether the `Authorization` header carries a Bearer credential.
pub fn has_bearer(headers: &HeaderMap) -> bool {
    let auth = header_str(headers, header::AUTHORIZATION);
    auth.len() > 7 && auth[..7].eq_ignore_ascii_case("bearer ")
}

async fn userinfo(headers: HeaderMap) -> ArtifactoryError {
    if has_bearer(&headers) {
        ArtifactoryError::unauthorized(NOT_OPENID_TOKEN)
    } else {
        ArtifactoryError::bad_request(BEARER_REQUIRED)
    }
}

/// Whether the `Content-Type` is a form body.
pub fn is_form(headers: &HeaderMap) -> bool {
    header_str(headers, header::CONTENT_TYPE)
        .split(';')
        .next()
        .is_some_and(|m| {
            m.trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        })
}

async fn token(headers: HeaderMap) -> ArtifactoryError {
    if is_form(&headers) {
        ArtifactoryError::unauthorized(CLIENT_AUTH_FAILED)
    } else {
        ArtifactoryError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, FORM_REQUIRED)
    }
}

async fn service_only() -> ArtifactoryError {
    ArtifactoryError::unauthorized(SERVICE_ONLY)
}

/// `POST api/system/security/logout`: the native logout (the session's
/// refresh-token family revoked, the session cookies cleared, an audit
/// row), answered `204` without a body (review m17). A Basic caller has no
/// session, so it keeps working.
async fn security_logout(
    axum::extract::State(state): axum::extract::State<crate::api::SharedState>,
    headers: HeaderMap,
    CompatUser(user): CompatUser,
) -> Response {
    let native = crate::api::handlers::auth::logout(
        axum::extract::State(state),
        headers,
        axum::Extension(Some(user)),
        None,
    )
    .await
    .unwrap_or_else(IntoResponse::into_response);
    with_cookies_of(&native, StatusCode::NO_CONTENT.into_response())
}

/// `out` with the `Set-Cookie` headers of `native`.
fn with_cookies_of(native: &Response, mut out: Response) -> Response {
    for v in native.headers().get_all(header::SET_COOKIE) {
        out.headers_mut().append(header::SET_COOKIE, v.clone());
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use crate::compat::auth::CompatPrincipal;
    use crate::models::access_scope::AccessScope;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    fn app(auth: Option<AuthExtension>) -> Router {
        let r: Router = routes();
        r.layer(axum::middleware::from_fn(
            move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                let auth = auth.clone();
                async move {
                    let p = match auth {
                        Some(a) => CompatPrincipal::User(a),
                        None => CompatPrincipal::Anonymous,
                    };
                    req.extensions_mut().insert(p);
                    next.run(req).await
                }
            },
        ))
    }

    fn admin() -> AuthExtension {
        AuthExtension {
            username: "admin".into(),
            is_admin: true,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        }
    }

    async fn call(
        app: Router,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (StatusCode, HeaderMap, String) {
        let mut b = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let res = app
            .oneshot(b.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let h = res.headers().clone();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(res.into_body(), 64 * 1024).await.unwrap();
        (status, h, String::from_utf8_lossy(&body).into_owned())
    }

    fn message(body: &str) -> String {
        let v: Value = serde_json::from_str(body).unwrap();
        v["errors"][0]["message"].as_str().unwrap().to_owned()
    }

    #[test]
    fn login_validates_scope_then_response_type() {
        assert_eq!(login_refusal(None), ONLY_OPENID);
        assert_eq!(login_refusal(Some("")), ONLY_OPENID);
        assert_eq!(login_refusal(Some("scope=profile")), ONLY_OPENID);
        assert_eq!(login_refusal(Some("response_type=code")), ONLY_OPENID);
        assert_eq!(login_refusal(Some("scope=openid")), ONLY_CODE);
        assert_eq!(
            login_refusal(Some("scope=openid&response_type=token")),
            ONLY_CODE
        );
        assert_eq!(
            login_refusal(Some("scope=openid+profile&response_type=code")),
            UNKNOWN_CLIENT
        );
        assert!(ONLY_OPENID.contains("openid"));
        assert!(ONLY_CODE.contains("response type") && ONLY_CODE.contains("code"));
    }

    #[test]
    fn bearer_and_form_detection() {
        let mut h = HeaderMap::new();
        assert!(!has_bearer(&h) && !is_form(&h));
        h.insert(header::AUTHORIZATION, "Basic YTpi".parse().unwrap());
        assert!(!has_bearer(&h));
        h.insert(header::AUTHORIZATION, "bearer abc".parse().unwrap());
        assert!(has_bearer(&h));
        h.insert(header::AUTHORIZATION, "Bearer ".parse().unwrap());
        assert!(!has_bearer(&h));
        h.insert(
            header::CONTENT_TYPE,
            "application/x-www-form-urlencoded; charset=UTF-8"
                .parse()
                .unwrap(),
        );
        assert!(is_form(&h));
        h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        assert!(!is_form(&h));
        assert_eq!(logout_location("http://h:1/"), "http://h:1/webapp/#/logout");
    }

    #[tokio::test]
    async fn gateway_refuses_every_caller() {
        let g = |s: &str| format!("{GATEWAY}/{s}");
        for auth in [None, Some(admin())] {
            let a = app(auth.clone());
            let (s, _, b) = call(a.clone(), "GET", &g("login"), &[], "").await;
            assert_eq!(s, StatusCode::BAD_REQUEST);
            assert_eq!(message(&b), ONLY_OPENID);
            let (s, _, b) = call(a.clone(), "GET", &g("login?scope=openid"), &[], "").await;
            assert_eq!(s, StatusCode::BAD_REQUEST);
            assert_eq!(message(&b), ONLY_CODE);

            let (s, h, _) = call(a.clone(), "GET", &g("logout"), &[], "").await;
            assert_eq!(s, StatusCode::TEMPORARY_REDIRECT);
            let loc = h[header::LOCATION].to_str().unwrap();
            assert!(loc.ends_with("/webapp/#/logout"), "{loc}");

            let (s, _, b) = call(a.clone(), "GET", &g("userinfo"), &[], "").await;
            assert_eq!(s, StatusCode::BAD_REQUEST);
            assert!(message(&b).contains("Bearer"));
            let bearer = [("authorization", "Bearer x.y.z")];
            let (s, _, _) = call(a.clone(), "GET", &g("userinfo"), &bearer, "").await;
            assert_eq!(s, StatusCode::UNAUTHORIZED);

            let json = [("content-type", "application/json")];
            let (s, _, _) = call(a.clone(), "POST", &g("token"), &json, "{}").await;
            assert_eq!(s, StatusCode::UNSUPPORTED_MEDIA_TYPE);
            let form = [("content-type", "application/x-www-form-urlencoded")];
            let body = "grant_type=authorization_code&code=x";
            let (s, _, _) = call(a.clone(), "POST", &g("token"), &form, body).await;
            assert_eq!(s, StatusCode::UNAUTHORIZED);

            let (s, _, _) = call(a.clone(), "GET", &g("info/svc"), &[], "").await;
            assert_eq!(s, StatusCode::UNAUTHORIZED, "{auth:?}");
            let (s, _, _) = call(a, "POST", &g("auth/svc"), &json, "{}").await;
            assert_eq!(s, StatusCode::UNAUTHORIZED);
        }
    }

    #[test]
    fn logout_keeps_the_native_cookie_clearing() {
        let mut native = StatusCode::OK.into_response();
        for c in [
            "ak_access_token=; Max-Age=0",
            "ak_refresh_token=; Max-Age=0",
        ] {
            native
                .headers_mut()
                .append(header::SET_COOKIE, c.parse().unwrap());
        }
        let out = with_cookies_of(&native, StatusCode::NO_CONTENT.into_response());
        assert_eq!(out.status(), StatusCode::NO_CONTENT);
        assert_eq!(out.headers().get_all(header::SET_COOKIE).iter().count(), 2);
    }
}
