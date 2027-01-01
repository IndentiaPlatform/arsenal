//! Caller extractors of the lifecycle routes.
//!
//! The evidence API accepts tokens only: a `Basic` (username/password)
//! credential is refused with `401` even when it is valid
//! (REQ-LIFECYCLE-031). The compat middleware has already resolved the
//! caller and recorded the credential kind; [`BearerOnly`] admits an
//! access token only (Basic and API keys are refused), and refuses an
//! anonymous caller as [`CompatUser`] does.

use axum::{
    http::{header, request::Parts, HeaderMap, StatusCode},
    response::Response,
};

use super::error::lc_error;
use crate::compat::auth::CompatPrincipal;
#[cfg(doc)]
use crate::compat::auth::CompatUser;
use crate::compat::platform::auth::{kind_of, principal_of, CredentialKind, Refusal};

/// Public message of a refused username/password credential.
pub const TOKEN_REQUIRED: &str = "Basic authentication is not supported, use an access token";

/// Whether the request authenticates with the `Basic` scheme.
pub fn is_basic(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.split_whitespace().next())
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("basic"))
}

/// Public message of a refused API key (`X-API-Key`, `X-JFrog-Art-Api`).
pub const API_KEY_REFUSED: &str = "API key authentication is not supported, use an access token";

/// The refusal of the evidence API: anonymous callers get the compat
/// layer's `401` (as [`CompatUser`] answers it), a Basic credential
/// [`TOKEN_REQUIRED`], any other non-token credential [`API_KEY_REFUSED`],
/// in the lifecycle envelope of the path.
pub struct TokenRequired;

impl Refusal for TokenRequired {
    fn response() -> Response {
        lc_error("", StatusCode::UNAUTHORIZED, TOKEN_REQUIRED)
    }

    fn refuse(parts: &Parts) -> Response {
        let path = parts.uri.path();
        if matches!(principal_of(parts), CompatPrincipal::Anonymous) {
            return crate::compat::auth::unauthorized(path, crate::compat::auth::AUTH_REQUIRED);
        }
        let message = if is_basic(&parts.headers) || kind_of(parts) == CredentialKind::Basic {
            TOKEN_REQUIRED
        } else {
            API_KEY_REFUSED
        };
        lc_error(path, StatusCode::UNAUTHORIZED, message)
    }
}

/// An authenticated caller that presented an access token: the compat
/// layer's one bearer-only extractor
/// ([`crate::compat::platform::auth::BearerOnly`], review A2) with the
/// evidence API's refusal.
pub type BearerOnly = crate::compat::platform::auth::BearerOnly<TokenRequired>;

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use axum::body::{to_bytes, Body};
    use axum::http::{HeaderValue, Request};
    use axum::{routing::get, Router};
    use serde_json::Value;
    use tower::ServiceExt;

    fn headers(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_str(v).unwrap());
        h
    }

    #[test]
    fn basic_scheme_detection() {
        assert!(is_basic(&headers("Basic dTpw")));
        assert!(is_basic(&headers("basic dTpw")));
        assert!(!is_basic(&headers("Bearer abc")));
        assert!(!is_basic(&headers("abc")));
        assert!(!is_basic(&HeaderMap::new()));
    }

    /// The credential kind the compat middleware records for `auth`.
    fn kind_of_header(auth: Option<&str>) -> CredentialKind {
        match auth.and_then(|a| a.split_whitespace().next()) {
            None => CredentialKind::None,
            Some(s) if s.eq_ignore_ascii_case("basic") => CredentialKind::Basic,
            Some(s) if s.eq_ignore_ascii_case("apikey") => CredentialKind::ApiKey,
            Some(_) => CredentialKind::Bearer,
        }
    }

    async fn call(auth: Option<&str>, principal: Option<CompatPrincipal>) -> (StatusCode, Value) {
        let app = Router::new().route(
            "/evidence/api/v1/x",
            get(|BearerOnly { 0: u, .. }: BearerOnly| async move { u.username }),
        );
        let mut req = Request::builder().uri("/evidence/api/v1/x");
        if let Some(a) = auth {
            req = req.header(header::AUTHORIZATION, a);
        }
        let mut req = req.body(Body::empty()).unwrap();
        if let Some(p) = principal {
            req.extensions_mut().insert(p);
        }
        req.extensions_mut().insert(kind_of_header(auth));
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        let body = serde_json::from_slice(&bytes)
            .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (status, body)
    }

    fn admin() -> CompatPrincipal {
        CompatPrincipal::User(AuthExtension {
            username: "admin".into(),
            is_admin: true,
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn basic_is_refused_even_when_resolved() {
        let (s, b) = call(Some("Basic YWRtaW46cA=="), Some(admin())).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert_eq!(b["errors"][0]["message"], TOKEN_REQUIRED);
    }

    #[tokio::test]
    async fn bearer_user_passes_and_anonymous_is_401() {
        let (s, b) = call(Some("Bearer t"), Some(admin())).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(b, Value::String("admin".into()));
        let (s, _) = call(None, None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let (s, _) = call(None, Some(CompatPrincipal::Anonymous)).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn an_api_key_is_refused_even_when_resolved() {
        // Review A1/A2: one CredentialKind rule for every bearer-only API.
        let (s, b) = call(Some("ApiKey k"), Some(admin())).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert_eq!(b["errors"][0]["message"], API_KEY_REFUSED);
    }
}
