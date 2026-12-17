//! How the caller authenticated, and the bearer-only services built on it
//! (plan task 0.5).
//!
//! **Security-critical.** Several platform services refuse HTTP Basic even
//! with valid credentials and accept only a bearer token: the event
//! service and webhook API (REQ-PLATFORM-011, 043), JFConnect and OneModel
//! (REQ-PLATFORM-003, 004), the event bus (REQ-PLATFORM-046). The fork's
//! [`AuthExtension`] does not record the credential kind, so
//! [`crate::compat::auth::compat_auth_middleware`] inserts a
//! [`CredentialKind`] next to the principal; the extractors here read both.
//! A missing [`CredentialKind`] fails closed as [`CredentialKind::None`].

use std::marker::PhantomData;

use async_trait::async_trait;
use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

use crate::api::middleware::auth::{AuthExtension, ExtractedToken};
use crate::compat::auth::CompatPrincipal;

/// The credential a request presented, as the compat middleware resolved it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialKind {
    /// No (usable) credential.
    None,
    /// `Authorization: Basic`, whatever the password is (a token too).
    Basic,
    /// A token in the `Authorization` header (`Bearer`, `Token`, scheme-less).
    Bearer,
    /// `Authorization: ApiKey` or `X-API-Key`.
    ApiKey,
    /// The web-UI session cookie.
    Session,
}

impl CredentialKind {
    /// Classify `token`, the result of the fork's `extract_token` on a
    /// request with `headers`. `extract_token` answers `Bearer` both for an
    /// `Authorization` token and for the session cookie; the two are told
    /// apart by where the borrowed token lives: inside the `Authorization`
    /// header value, or not.
    pub(crate) fn of(token: &ExtractedToken<'_>, headers: &HeaderMap) -> Self {
        match token {
            ExtractedToken::None | ExtractedToken::Invalid => Self::None,
            ExtractedToken::Basic(_) => Self::Basic,
            ExtractedToken::ApiKey(_) => Self::ApiKey,
            ExtractedToken::Bearer(t) if borrowed_from_authorization(t, headers) => Self::Bearer,
            ExtractedToken::Bearer(_) => Self::Session,
        }
    }

    /// A bearer-only service accepts this kind: a header token, or the
    /// web-UI session (whose credential is the same access token).
    pub fn is_bearer(self) -> bool {
        matches!(self, Self::Bearer | Self::Session)
    }
}

fn borrowed_from_authorization(token: &str, headers: &HeaderMap) -> bool {
    headers.get(header::AUTHORIZATION).is_some_and(|value| {
        let range = value.as_bytes().as_ptr_range();
        let start = token.as_ptr();
        range.contains(&start) && token.as_bytes().as_ptr_range().end <= range.end
    })
}

/// The refusal body of a bearer-only service.
pub trait Refusal: Send + Sync + 'static {
    fn response() -> Response;

    /// The refusal of the request `parts`: [`Self::response`] unless the
    /// service's envelope depends on the path or the caller (the realms of
    /// [`crate::compat::bearer`], the lifecycle evidence API).
    fn refuse(_parts: &Parts) -> Response {
        Self::response()
    }
}

/// Event service, webhook API, JFConnect, OneModel: `401`
/// `{"code":"AUTHENTICATION_REQUIRED","message":..}` (REQ-PLATFORM-011, 043).
pub struct AuthRequired;

impl Refusal for AuthRequired {
    fn response() -> Response {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "code": "AUTHENTICATION_REQUIRED",
                "message": "Authentication is required",
            })),
        )
            .into_response()
    }
}

/// Event bus: `401 {"error":"Authentication failed","errorCode":"AUTH_001",
/// "message":"No authentication token provided"}` (REQ-PLATFORM-046).
pub struct BusNoToken;

impl Refusal for BusNoToken {
    fn response() -> Response {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": "Authentication failed",
                "errorCode": "AUTH_001",
                "message": "No authentication token provided",
            })),
        )
            .into_response()
    }
}

/// The `401` the compat auth layer answers for `path` when the request
/// carries no usable credential, where a bearer-only service has its own
/// body: the event service answers [`AuthRequired`] without a Basic
/// challenge (REQ-PLATFORM-011), the event bus [`BusNoToken`]
/// (REQ-PLATFORM-046). `None` keeps the path's usual envelope.
///
/// Only the body changes; the caller has already refused the request.
pub fn middleware_refusal(path: &str) -> Option<Response> {
    let under = |prefix: &str| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    if under("/event") {
        Some(AuthRequired::response())
    } else if under(super::bus::PREFIX) {
        Some(BusNoToken::response())
    } else {
        None
    }
}

pub(crate) fn kind_of(parts: &Parts) -> CredentialKind {
    parts
        .extensions
        .get::<CredentialKind>()
        .copied()
        .unwrap_or(CredentialKind::None)
}

pub(crate) fn principal_of(parts: &Parts) -> CompatPrincipal {
    parts
        .extensions
        .get::<CompatPrincipal>()
        .cloned()
        .unwrap_or(CompatPrincipal::Anonymous)
}

/// An authenticated caller that presented a bearer token; anything else
/// (anonymous, Basic, API key) gets `R`'s `401`.
///
/// This is the one bearer-only extractor of the compat layer (review A2):
/// [`crate::compat::bearer::BearerOnly`] and the lifecycle evidence API's
/// `BearerOnly` are this type with their own [`Refusal`].
pub struct BearerOnly<R: Refusal = AuthRequired>(pub AuthExtension, PhantomData<R>);

/// The decision of [`BearerOnly`], unit-testable without a request.
fn bearer_only(principal: CompatPrincipal, kind: CredentialKind) -> Option<AuthExtension> {
    match principal {
        CompatPrincipal::User(ext) if kind.is_bearer() => Some(ext),
        _ => None,
    }
}

#[async_trait]
impl<S: Send + Sync, R: Refusal> FromRequestParts<S> for BearerOnly<R> {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        bearer_only(principal_of(parts), kind_of(parts))
            .map(|ext| Self(ext, PhantomData))
            .ok_or_else(|| R::refuse(parts))
    }
}

/// Anonymous or a bearer caller; a Basic or API-key credential gets `R`'s
/// `401` even when valid (the probes of REQ-PLATFORM-003, 004, 043). The
/// path must be on the anonymous allowlist for an anonymous caller to get
/// here at all.
pub struct NoBasic<R: Refusal = AuthRequired>(pub Option<AuthExtension>, PhantomData<R>);

/// The decision of [`NoBasic`]: `Err(())` refuses.
fn no_basic(principal: CompatPrincipal, kind: CredentialKind) -> Result<Option<AuthExtension>, ()> {
    match principal {
        CompatPrincipal::Anonymous if kind == CredentialKind::None => Ok(None),
        CompatPrincipal::User(ext) if kind.is_bearer() => Ok(Some(ext)),
        _ => Err(()),
    }
}

#[async_trait]
impl<S: Send + Sync, R: Refusal> FromRequestParts<S> for NoBasic<R> {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        no_basic(principal_of(parts), kind_of(parts))
            .map(|ext| Self(ext, PhantomData))
            .map_err(|()| R::response())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::{HeaderValue, Request};
    use axum::{routing::get, Router};
    use tower::ServiceExt;

    use crate::api::middleware::auth::extract_token;

    fn kind_for(headers: &[(&str, &str)]) -> CredentialKind {
        let mut builder = Request::builder().uri("/event/api/v1/subscriptions");
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        let req = builder.body(Body::empty()).unwrap();
        CredentialKind::of(&extract_token(&req), req.headers())
    }

    #[test]
    fn every_credential_carrier_yields_its_kind() {
        assert_eq!(kind_for(&[]), CredentialKind::None);
        assert_eq!(
            kind_for(&[("authorization", "Basic YWRtaW46cGFzc3dvcmQ=")]),
            CredentialKind::Basic
        );
        assert_eq!(
            kind_for(&[("authorization", "Bearer eyJhbGciOi.x.y")]),
            CredentialKind::Bearer
        );
        assert_eq!(
            kind_for(&[("authorization", "ApiKey abc")]),
            CredentialKind::ApiKey
        );
        assert_eq!(kind_for(&[("x-api-key", "abc")]), CredentialKind::ApiKey);
        assert_eq!(
            kind_for(&[("cookie", "ak_access_token=eyJhbGciOi.x.y")]),
            CredentialKind::Session
        );
        // A header credential wins over the cookie, as in `extract_token`.
        assert_eq!(
            kind_for(&[
                ("authorization", "Basic YWRtaW46cGFzc3dvcmQ="),
                ("cookie", "ak_access_token=eyJhbGciOi.x.y"),
            ]),
            CredentialKind::Basic
        );
        assert_eq!(
            kind_for(&[
                ("authorization", "Bearer abc.def.ghi"),
                ("cookie", "ak_access_token=abc.def.ghi"),
            ]),
            CredentialKind::Bearer
        );
    }

    #[test]
    fn a_cookie_token_equal_to_the_header_text_is_still_a_session() {
        // Same text, different storage: the pointer test is about where
        // the borrowed token lives, not about its value.
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Unknown t"));
        let cookie_value = String::from("t");
        let token = ExtractedToken::Bearer(&cookie_value);
        assert_eq!(
            CredentialKind::of(&token, &headers),
            CredentialKind::Session
        );
    }

    fn admin() -> AuthExtension {
        AuthExtension {
            username: "admin".into(),
            is_admin: true,
            ..Default::default()
        }
    }

    #[test]
    fn bearer_only_admits_bearer_and_session_users_only() {
        use CredentialKind::*;
        for kind in [Bearer, Session] {
            assert!(bearer_only(CompatPrincipal::User(admin()), kind).is_some());
        }
        for kind in [None, Basic, ApiKey] {
            assert!(bearer_only(CompatPrincipal::User(admin()), kind).is_none());
        }
        assert!(bearer_only(CompatPrincipal::Anonymous, None).is_none());
        assert!(bearer_only(CompatPrincipal::Anonymous, Bearer).is_none());
    }

    #[test]
    fn no_basic_admits_anonymous_and_bearer_but_refuses_basic() {
        use CredentialKind::*;
        assert_eq!(
            no_basic(CompatPrincipal::Anonymous, None).map(|e| e.is_none()),
            Ok(true)
        );
        for kind in [Bearer, Session] {
            assert!(no_basic(CompatPrincipal::User(admin()), kind).is_ok());
        }
        for kind in [Basic, ApiKey, None] {
            assert!(no_basic(CompatPrincipal::User(admin()), kind).is_err());
        }
        // An anonymous principal never comes with a credential kind; if it
        // did, refuse rather than guess.
        for kind in [Basic, ApiKey, Bearer, Session] {
            assert!(no_basic(CompatPrincipal::Anonymous, kind).is_err());
        }
    }

    async fn call(
        app: Router,
        principal: CompatPrincipal,
        kind: Option<CredentialKind>,
    ) -> (StatusCode, serde_json::Value) {
        let mut req = Request::builder().uri("/x").body(Body::empty()).unwrap();
        req.extensions_mut().insert(principal);
        if let Some(kind) = kind {
            req.extensions_mut().insert(kind);
        }
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    #[tokio::test]
    async fn extractors_answer_each_refusal_body() {
        let event: Router = Router::new().route("/x", get(|_: BearerOnly| async { "ok" }));
        let bus: Router =
            Router::new().route("/x", get(|_: BearerOnly<BusNoToken>| async { "ok" }));
        let probe: Router = Router::new().route("/x", get(|_: NoBasic| async { "ok" }));

        let (s, b) = call(
            event.clone(),
            CompatPrincipal::User(admin()),
            Some(CredentialKind::Basic),
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert_eq!(b["code"], "AUTHENTICATION_REQUIRED");
        let (s, _) = call(
            event.clone(),
            CompatPrincipal::User(admin()),
            Some(CredentialKind::Bearer),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        // No CredentialKind recorded (route outside the middleware): closed.
        let (s, _) = call(event, CompatPrincipal::User(admin()), None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);

        let (s, b) = call(bus, CompatPrincipal::Anonymous, Some(CredentialKind::None)).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let keys: Vec<_> = b.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["error", "errorCode", "message"]);
        assert_eq!(b["errorCode"], "AUTH_001");

        let (s, _) = call(
            probe.clone(),
            CompatPrincipal::Anonymous,
            Some(CredentialKind::None),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let (s, b) = call(
            probe,
            CompatPrincipal::User(admin()),
            Some(CredentialKind::Basic),
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert_eq!(b["code"], "AUTHENTICATION_REQUIRED");
    }

    #[test]
    fn middleware_refusal_follows_the_service_prefix() {
        for (path, status) in [
            ("/event", Some("AUTHENTICATION_REQUIRED")),
            (
                "/event/api/v1/system/caches/domains",
                Some("AUTHENTICATION_REQUIRED"),
            ),
            ("/jfbus", Some("AUTH_001")),
            ("/jfbus/system/metrics", Some("AUTH_001")),
            ("/events/x", None),
            ("/jfbusy/x", None),
            ("/artifactory/api/repositories", None),
        ] {
            let resp = middleware_refusal(path);
            assert_eq!(resp.is_some(), status.is_some(), "{path}");
            if let Some(resp) = resp {
                assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{path}");
                assert!(!resp.headers().contains_key(header::WWW_AUTHENTICATE));
            }
        }
    }
}
