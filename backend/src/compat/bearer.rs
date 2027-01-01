//! Bearer-only URL spaces (REQ-INTEGRATIONS-019, 026).
//!
//! The Event service (`/event`), OneModel GraphQL (`/onemodel`), Access
//! log shipping (`/access/api/v1/logshipping`) and the Access security
//! configuration (`/access/api/v1/config/security`, REQ-XRAY-POLICIES-073)
//! accept access tokens only: a
//! Basic credential answers `401` even when the user and password are valid,
//! in the envelope of the service:
//!
//! - Access: `{"errors":[..,"message":"Unsupported authentication method
//!   Basic"]}` ([`access_plain`]: the Access envelope without `detail`);
//! - Event: `{"code":"AUTHENTICATION_REQUIRED",..}`, as for an anonymous
//!   call (REQ-PLATFORM-011, 043);
//! - OneModel: the flat `{"code":"Unauthorized","message":"Bearer
//!   authentication required"}`.
//!
//! The check runs in [`super::auth::compat_auth_middleware`] before the
//! credential is resolved, so it holds for every route under those prefixes
//! (placeholders included). Handlers take [`BearerOnly`], which also refuses
//! API keys: only an access token (or the web-UI session) passes.

use axum::{
    http::{header, request::Parts, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

use super::platform::auth::Refusal;

/// Message of the Access / Event refusal of a Basic credential (observed).
pub const UNSUPPORTED_BASIC: &str = "Unsupported authentication method Basic";

/// Message of the OneModel refusal of a Basic credential (observed).
pub const BEARER_REQUIRED: &str = "Bearer authentication required";

/// Challenge sent with every Bearer-only `401`.
const BEARER_CHALLENGE: &str = "Bearer";

/// The service whose envelope a Bearer-only refusal uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BearerRealm {
    /// `/access/api/v1/logshipping`: Access envelope.
    Access,
    /// `/event`: the platform `{"code":"AUTHENTICATION_REQUIRED"}` body.
    Event,
    /// `/onemodel`: flat `{code,message}`.
    OneModel,
}

fn under(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The Bearer-only realm `path` belongs to, if any.
pub fn bearer_realm(path: &str) -> Option<BearerRealm> {
    if under(path, "/event") {
        Some(BearerRealm::Event)
    } else if under(path, "/onemodel") {
        Some(BearerRealm::OneModel)
    } else if under(path, "/access/api/v1/logshipping")
        || under(path, "/access/api/v1/config/security")
    {
        Some(BearerRealm::Access)
    } else {
        None
    }
}

/// An Access error envelope without the optional `detail` key, as the
/// original answers a Basic refusal (REQ-XRAY-POLICIES-073):
/// `{"errors":[{"code":"UNAUTHORIZED","message":".."}]}`.
pub fn access_plain(status: StatusCode, message: &str) -> Response {
    let code = super::error::AccessError::new(status, "").body()["errors"][0]["code"].clone();
    let mut resp = (
        status,
        Json(json!({ "errors": [{ "code": code, "message": message }] })),
    )
        .into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(super::error::ACCESS_CONTENT_TYPE),
    );
    resp
}

/// Whether the request authenticates with the Basic scheme.
pub fn is_basic(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.split_ascii_whitespace().next())
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("basic"))
}

/// The `401` a Basic credential gets in `realm`.
pub fn basic_refused(realm: BearerRealm, _path: &str) -> Response {
    let mut resp = match realm {
        BearerRealm::OneModel => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "code": "Unauthorized", "message": BEARER_REQUIRED })),
        )
            .into_response(),
        // The event service answers Basic like an anonymous call
        // (REQ-PLATFORM-011, 043; `platform::auth::AuthRequired`).
        BearerRealm::Event => super::platform::auth::AuthRequired::response(),
        BearerRealm::Access => access_plain(StatusCode::UNAUTHORIZED, UNSUPPORTED_BASIC),
    };
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static(BEARER_CHALLENGE),
    );
    resp
}

/// The refusal for a request on `path` with `headers`, or `None` when the
/// path is not Bearer-only or the credential is not Basic.
pub fn basic_refusal(path: &str, headers: &HeaderMap) -> Option<Response> {
    let realm = bearer_realm(path)?;
    is_basic(headers).then(|| basic_refused(realm, path))
}

/// The refusal of a Bearer-only realm: anonymous callers get the compat
/// layer's usual `401` (as [`super::auth::CompatUser`] answers it); any
/// other credential that is not a token (Basic, API key, `X-JFrog-Art-Api`)
/// gets the realm's Bearer refusal.
pub struct RealmRefusal;

impl Refusal for RealmRefusal {
    fn response() -> Response {
        super::platform::auth::AuthRequired::response()
    }

    fn refuse(parts: &Parts) -> Response {
        let path = parts.uri.path();
        if matches!(
            super::platform::auth::principal_of(parts),
            super::auth::CompatPrincipal::Anonymous
        ) {
            return super::auth::unauthorized(path, super::auth::AUTH_REQUIRED);
        }
        match bearer_realm(path) {
            Some(realm) => basic_refused(realm, path),
            None => Self::response(),
        }
    }
}

/// Extractor: an authenticated caller that presented an access token
/// (`Authorization: Bearer`, or the web-UI session). Basic, `X-API-Key`,
/// `Authorization: ApiKey` and `X-JFrog-Art-Api` are refused with the
/// realm's `401` (review A1): the decision is the compat layer's one
/// [`CredentialKind`](super::platform::auth::CredentialKind) check.
pub type BearerOnly = super::platform::auth::BearerOnly<RealmRefusal>;

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::platform::auth::CredentialKind;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use axum::{routing::get, Router};
    use serde_json::Value;
    use tower::ServiceExt;

    fn headers(auth: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(v) = auth {
            h.insert(header::AUTHORIZATION, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    async fn render(resp: Response) -> (StatusCode, HeaderMap, Value) {
        let status = resp.status();
        let h = resp.headers().clone();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, h, serde_json::from_slice(&body).unwrap())
    }

    #[test]
    fn realms_cover_exactly_the_bearer_only_prefixes() {
        assert_eq!(
            bearer_realm("/event/api/v1/subscriptions"),
            Some(BearerRealm::Event)
        );
        assert_eq!(bearer_realm("/event"), Some(BearerRealm::Event));
        assert_eq!(
            bearer_realm("/onemodel/api/v1/graphql"),
            Some(BearerRealm::OneModel)
        );
        assert_eq!(
            bearer_realm("/access/api/v1/logshipping/config"),
            Some(BearerRealm::Access)
        );
        assert_eq!(
            bearer_realm("/access/api/v1/config/security/password_policy"),
            Some(BearerRealm::Access)
        );
        for other in [
            "/access/api/v1/tokens",
            "/access/api/v1/config",
            "/access/api/v1/logshippingx",
            "/artifactory/api/repositories",
            "/eventual",
            "/metadata/api/v1/query",
        ] {
            assert_eq!(bearer_realm(other), None, "{other}");
        }
    }

    #[test]
    fn only_the_basic_scheme_is_refused() {
        assert!(is_basic(&headers(Some("Basic YTpi"))));
        assert!(is_basic(&headers(Some("basic YTpi"))));
        assert!(!is_basic(&headers(Some("Bearer abc"))));
        assert!(!is_basic(&headers(Some("abc"))));
        assert!(!is_basic(&headers(None)));
        let p = "/event/api/v1/subscriptions";
        assert!(basic_refusal(p, &headers(Some("Bearer abc"))).is_none());
        assert!(basic_refusal(p, &headers(None)).is_none());
        assert!(basic_refusal("/artifactory/api/x", &headers(Some("Basic YTpi"))).is_none());
    }

    #[tokio::test]
    async fn access_refusal_uses_the_access_envelope() {
        let p = "/access/api/v1/logshipping/config";
        let resp = basic_refusal(p, &headers(Some("Basic YTpi"))).unwrap();
        let (status, h, body) = render(resp).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(h[header::WWW_AUTHENTICATE], BEARER_CHALLENGE);
        assert_eq!(body["errors"][0]["message"], UNSUPPORTED_BASIC);
        assert_eq!(body["errors"][0]["code"], "UNAUTHORIZED");
    }

    #[tokio::test]
    async fn event_refusal_uses_the_platform_envelope() {
        // REQ-PLATFORM-011: `{"code":"AUTHENTICATION_REQUIRED",..}`.
        let resp = basic_refusal("/event/api/v1/subscriptions", &headers(Some("Basic YTpi")));
        let (status, h, body) = render(resp.unwrap()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(h[header::WWW_AUTHENTICATE], BEARER_CHALLENGE);
        assert_eq!(body["code"], "AUTHENTICATION_REQUIRED");
        assert_eq!(body["message"], "Authentication is required");
    }

    #[tokio::test]
    async fn onemodel_refusal_is_flat() {
        let resp = basic_refusal("/onemodel/api/v1/graphql", &headers(Some("Basic YTpi")));
        let (status, h, body) = render(resp.unwrap()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(h[header::WWW_AUTHENTICATE], BEARER_CHALLENGE);
        assert_eq!(
            body,
            json!({ "code": "Unauthorized", "message": BEARER_REQUIRED })
        );
    }

    fn admin() -> crate::api::middleware::auth::AuthExtension {
        crate::api::middleware::auth::AuthExtension {
            username: "admin".into(),
            is_admin: true,
            ..Default::default()
        }
    }

    /// One request through [`BearerOnly`] on `path`, with the extensions the
    /// compat auth middleware records.
    async fn through_extractor(
        path: &str,
        principal: crate::compat::auth::CompatPrincipal,
        kind: Option<CredentialKind>,
    ) -> (StatusCode, Value) {
        let app: Router = Router::new().route(path, get(|_: BearerOnly| async { "\"ok\"" }));
        let mut req = Request::builder().uri(path).body(Body::empty()).unwrap();
        req.extensions_mut().insert(principal);
        if let Some(kind) = kind {
            req.extensions_mut().insert(kind);
        }
        let (status, _, body) = render(app.oneshot(req).await.unwrap()).await;
        (status, body)
    }

    #[tokio::test]
    async fn extractor_admits_only_access_tokens() {
        use crate::compat::auth::CompatPrincipal;
        // Review A1: an API key (X-API-Key, `Authorization: ApiKey`,
        // X-JFrog-Art-Api) resolves to a user but is no access token.
        for path in [
            "/event/api/v1/subscriptions",
            "/onemodel/api/v1/graphql",
            "/access/api/v1/logshipping/config",
        ] {
            for kind in [CredentialKind::Bearer, CredentialKind::Session] {
                let (s, _) =
                    through_extractor(path, CompatPrincipal::User(admin()), Some(kind)).await;
                assert_eq!(s, StatusCode::OK, "{path} {kind:?}");
            }
            for kind in [
                Some(CredentialKind::ApiKey),
                Some(CredentialKind::Basic),
                Some(CredentialKind::None),
                None,
            ] {
                let (s, _) = through_extractor(path, CompatPrincipal::User(admin()), kind).await;
                assert_eq!(s, StatusCode::UNAUTHORIZED, "{path} {kind:?}");
            }
            let (s, _) =
                through_extractor(path, CompatPrincipal::Anonymous, Some(CredentialKind::None))
                    .await;
            assert_eq!(s, StatusCode::UNAUTHORIZED, "{path} anonymous");
        }
    }

    #[tokio::test]
    async fn an_api_key_gets_the_realm_envelope() {
        use crate::compat::auth::CompatPrincipal;
        let user = || CompatPrincipal::User(admin());
        let api_key = Some(CredentialKind::ApiKey);
        let (_, b) = through_extractor("/event/api/v1/subscriptions", user(), api_key).await;
        assert_eq!(b["code"], "AUTHENTICATION_REQUIRED");
        let (_, b) = through_extractor("/onemodel/api/v1/graphql", user(), api_key).await;
        assert_eq!(
            b,
            json!({ "code": "Unauthorized", "message": BEARER_REQUIRED })
        );
        let (_, b) = through_extractor("/access/api/v1/logshipping/config", user(), api_key).await;
        assert_eq!(b["errors"][0]["code"], "UNAUTHORIZED");
    }
}
