//! The JFBus authentication gate (REQ-OTHER-PRODUCTS-003, 004, 007, 008, 009,
//! 025).
//!
//! The original deploys JFBus under `/jfbus/` but serves only internal
//! service tokens. Every route, known or not, authenticates before routing:
//! - no `Authorization` header, or Basic credentials: `401` AUTH_001;
//! - a bearer value that is not a valid platform token: `401` AUTH_005;
//! - `system/metrics` (GET/HEAD) with a valid platform token: `401` AUTH_005
//!   (the bus does not verify platform tokens for metrics);
//! - any other route with a valid platform token lacking a bus scope: `403`
//!   AUTH_002, decided before any body is read.
//!
//! The broker itself ([LATER], REQ-OTHER-PRODUCTS-026..032) is not served:
//! a token can only carry a bus scope if it was minted with one, which the
//! token API refuses, so a token that does gets the router 404.
//!
//! Platform access tokens minted through `/access/api/v1/tokens` carry their
//! requested scope as the JWT `scp` claim, like the original's ([`stamp_scp`]);
//! the scope refusal reports it back as `tokenScopes`.

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, Method};
use axum::response::Response;
use axum::routing::any;
use axum::Router;
use base64::Engine as _;
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header};
use serde_json::Value;
use std::sync::Arc;

use super::edge::{bus_no_token, bus_scope_denied, bus_token_failed, router_404, split_scopes};
use crate::api::middleware::auth::{
    try_resolve_auth_outcome, AuthExtension, AuthOutcome, ExtractedToken,
};
use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::error::AppError;
use crate::services::auth_service::{self_minted_validation, AuthService, TokenPair};

/// Path prefix of the bus behind the platform router.
pub const PREFIX: &str = "/jfbus";

/// Scopes that admit a token to the bus.
pub const BUS_SCOPES: &[&str] = &[
    "internal:event-stream:x",
    "system:supportbundle:x",
    "system:tenant-migration:x",
];

/// What the bus answers before any service logic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// `401` AUTH_001.
    NoToken,
    /// `401` AUTH_005.
    TokenFailed,
    /// `403` AUTH_002 with the token's scopes.
    ScopeDenied(Vec<String>),
    /// A bus-scoped token: the broker is not served (router 404).
    Admitted,
}

/// The bearer value of an `Authorization` header; Basic and other schemes
/// are not tokens to the bus.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

/// Whether the request reads the metrics route, which never verifies a
/// platform token.
pub fn is_metrics(method: &Method, path: &str) -> bool {
    (method == Method::GET || method == Method::HEAD)
        && path.trim_end_matches('/') == "/jfbus/system/metrics"
}

/// The scopes of a token: the JWT `scp` claim when present, else the
/// platform scope its holder has (`applied-permissions/admin|user`).
pub fn token_scopes(token: &str, ext: &AuthExtension) -> Vec<String> {
    let from_claim = jwt_payload(token)
        .and_then(|p| match p.get("scp")? {
            Value::String(s) => Some(split_scopes(s)),
            Value::Array(a) => Some(
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect(),
            ),
            _ => None,
        })
        .filter(|s| !s.is_empty());
    from_claim.unwrap_or_else(|| {
        let role = if ext.is_admin { "admin" } else { "user" };
        vec![format!("applied-permissions/{role}")]
    })
}

/// The (unverified) payload of a JWT; `None` for other token forms.
fn jwt_payload(token: &str) -> Option<Value> {
    let mut parts = token.split('.');
    let (_, payload, _) = (parts.next()?, parts.next()?, parts.next()?);
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The gate's decision for a verified (or refused) credential.
pub fn decide(
    method: &Method,
    path: &str,
    token: Option<&str>,
    verified: Option<&AuthExtension>,
) -> Decision {
    let Some(token) = token else {
        return Decision::NoToken;
    };
    let Some(ext) = verified else {
        return Decision::TokenFailed;
    };
    if is_metrics(method, path) {
        return Decision::TokenFailed;
    }
    let scopes = token_scopes(token, ext);
    if scopes.iter().any(|s| BUS_SCOPES.contains(&s.as_str())) {
        Decision::Admitted
    } else {
        Decision::ScopeDenied(scopes)
    }
}

/// Answers every `/jfbus` request; never reads the body.
async fn gate(State(state): State<SharedState>, req: Request) -> Response {
    let token = bearer(req.headers());
    let verified = match token {
        Some(t) => verify(&state, t).await,
        None => None,
    };
    let path = req.uri().path();
    match decide(req.method(), path, token, verified.as_ref()) {
        Decision::NoToken => bus_no_token(),
        Decision::TokenFailed => bus_token_failed(),
        Decision::ScopeDenied(scopes) => bus_scope_denied(&tenant(&state).await, path, &scopes),
        Decision::Admitted => router_404(),
    }
}

/// Verifies a bearer value as a platform token (JWT or API token).
pub(crate) async fn verify(state: &SharedState, token: &str) -> Option<AuthExtension> {
    let auth = AuthService::new(state.db.clone(), Arc::new(state.config.clone()));
    match try_resolve_auth_outcome(&auth, ExtractedToken::Bearer(token), false).await {
        AuthOutcome::Resolved(ext) => Some(ext),
        _ => None,
    }
}

/// The caller's tenant: this installation's stable node id.
async fn tenant(state: &SharedState) -> String {
    crate::compat::nexus::system::status::node_id(&state.db)
        .await
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| "default".to_string())
}

/// Routes of the bus, merged into [`super::edge_routes`].
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(PREFIX, any(gate))
        .route("/jfbus/", any(gate))
        .route("/jfbus/{*rest}", any(gate))
}

/// Re-signs a freshly minted access token with its requested scope as the
/// JWT `scp` claim (hook in `compat::access_tokens::mint`). Verification
/// ignores the extra claim.
pub fn stamp_scp(
    jwt_secret: &str,
    mut pair: TokenPair,
    scope: &str,
) -> Result<TokenPair, ArtifactoryError> {
    let scope = scope.trim();
    if scope.is_empty() {
        return Ok(pair);
    }
    let internal = |e: jsonwebtoken::errors::Error| {
        ArtifactoryError::from(AppError::Internal(format!("token scope stamp: {e}")))
    };
    let mut claims = decode::<Value>(
        &pair.access_token,
        &DecodingKey::from_secret(jwt_secret.as_bytes()).map_err(internal)?,
        &self_minted_validation(),
    )
    .map_err(internal)?
    .claims;
    if let Some(obj) = claims.as_object_mut() {
        obj.insert("scp".into(), Value::String(scope.to_string()));
    }
    pair.access_token = encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(jwt_secret.as_bytes()).map_err(internal)?,
    )
    .map_err(internal)?;
    Ok(pair)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::edge::tests::parts;
    use crate::compat::tests::test_state;
    use crate::services::auth_service::Claims;
    use axum::body::Body;
    use axum::http::{HeaderValue, StatusCode};
    use tower::ServiceExt;

    fn ext(is_admin: bool) -> AuthExtension {
        AuthExtension {
            username: "u1".into(),
            is_admin,
            ..Default::default()
        }
    }

    fn jwt_with(payload: &Value) -> String {
        let b = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!(
            "{}.{}.sig",
            b.encode(br#"{"alg":"HS256"}"#),
            b.encode(payload.to_string())
        )
    }

    fn headers(auth: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_str(auth).unwrap());
        h
    }

    #[test]
    fn only_bearer_is_a_token() {
        assert_eq!(bearer(&headers("Bearer abc")), Some("abc"));
        assert_eq!(bearer(&headers("bearer abc")), Some("abc"));
        assert_eq!(bearer(&headers("Basic YWRtaW46eA==")), None);
        assert_eq!(bearer(&headers("Bearer ")), None);
        assert_eq!(bearer(&HeaderMap::new()), None);
    }

    #[test]
    fn metrics_route_matches_get_and_head_only() {
        assert!(is_metrics(&Method::GET, "/jfbus/system/metrics"));
        assert!(is_metrics(&Method::HEAD, "/jfbus/system/metrics/"));
        assert!(!is_metrics(&Method::POST, "/jfbus/system/metrics"));
        assert!(!is_metrics(&Method::GET, "/jfbus/system/info"));
    }

    #[test]
    fn scopes_come_from_the_scp_claim() {
        let t = jwt_with(&serde_json::json!({"scp": "applied-permissions/admin api:*"}));
        assert_eq!(
            token_scopes(&t, &ext(true)),
            vec!["applied-permissions/admin", "api:*"]
        );
        let t = jwt_with(&serde_json::json!({"scp": ["a", "b"]}));
        assert_eq!(token_scopes(&t, &ext(false)), vec!["a", "b"]);
    }

    #[test]
    fn scopes_fall_back_to_the_platform_role() {
        let t = jwt_with(&serde_json::json!({"sub": "x"}));
        assert_eq!(
            token_scopes(&t, &ext(true)),
            vec!["applied-permissions/admin"]
        );
        assert_eq!(
            token_scopes("ak_api_token", &ext(false)),
            vec!["applied-permissions/user"]
        );
    }

    #[test]
    fn decisions() {
        let admin = ext(true);
        let t = jwt_with(&serde_json::json!({"scp": "applied-permissions/admin"}));
        assert_eq!(
            decide(&Method::GET, "/jfbus/x", None, None),
            Decision::NoToken
        );
        assert_eq!(
            decide(&Method::GET, "/jfbus/x", Some("bad"), None),
            Decision::TokenFailed
        );
        assert_eq!(
            decide(
                &Method::GET,
                "/jfbus/system/metrics",
                Some(&t),
                Some(&admin)
            ),
            Decision::TokenFailed
        );
        assert_eq!(
            decide(
                &Method::POST,
                "/jfbus/events/send/n/t",
                Some(&t),
                Some(&admin)
            ),
            Decision::ScopeDenied(vec!["applied-permissions/admin".into()])
        );
        let bus = jwt_with(&serde_json::json!({"scp": "internal:event-stream:x"}));
        assert_eq!(
            decide(&Method::GET, "/jfbus/system/info", Some(&bus), Some(&admin)),
            Decision::Admitted
        );
    }

    async fn call(method: Method, path: &str, auth: Option<&str>) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(path);
        if let Some(a) = auth {
            req = req.header(header::AUTHORIZATION, a);
        }
        let resp = routes()
            .with_state(test_state())
            .oneshot(req.body(Body::from("{not json")).unwrap())
            .await
            .unwrap();
        let (status, ct, body) = parts(resp).await;
        assert_eq!(ct.as_deref(), Some("application/json"));
        (status, serde_json::from_str(&body).unwrap())
    }

    #[tokio::test]
    async fn anonymous_and_basic_get_auth_001_on_any_path() {
        for path in [
            "/jfbus",
            "/jfbus/",
            "/jfbus/no/such/route",
            "/jfbus/system/metrics",
        ] {
            for auth in [None, Some("Basic YWRtaW46cGFzc3dvcmQ=")] {
                let (status, body) = call(Method::GET, path, auth).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
                assert_eq!(body["errorCode"], "AUTH_001");
            }
        }
    }

    #[tokio::test]
    async fn an_unverifiable_bearer_gets_auth_005() {
        let (status, body) = call(
            Method::POST,
            "/jfbus/admin/topics/ns",
            Some("Bearer not-a-token"),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["errorCode"], "AUTH_005");
        assert_eq!(body.as_object().unwrap().len(), 3);
    }

    #[test]
    fn stamp_adds_scp_and_keeps_the_token_valid() {
        let secret = "test-secret-key-that-is-at-least-32-bytes";
        let now = chrono::Utc::now().timestamp();
        let claims = serde_json::json!({
            "sub": uuid::Uuid::nil(), "username": "admin", "email": "a@b",
            "is_admin": true, "iat": now, "exp": now + 600, "token_type": "access",
        });
        let token = encode(
            &Header::default(),
            &claims,
            &EncodingKey::from_secret(secret.as_bytes()).unwrap(),
        )
        .unwrap();
        let pair = TokenPair {
            access_token: token,
            refresh_token: String::new(),
            expires_in: 600,
        };
        let pair = stamp_scp(secret, pair, " applied-permissions/admin ").unwrap();
        let back = decode::<Claims>(
            &pair.access_token,
            &DecodingKey::from_secret(secret.as_bytes()).unwrap(),
            &self_minted_validation(),
        )
        .unwrap()
        .claims;
        assert_eq!(back.username, "admin");
        assert_eq!(
            jwt_payload(&pair.access_token).unwrap()["scp"],
            "applied-permissions/admin"
        );
        // empty scope: unchanged
        let same = stamp_scp(secret, pair.clone_for_test(), "").unwrap();
        assert_eq!(same.access_token, pair.access_token);
        // a foreign signature is refused
        assert!(stamp_scp("another-secret-key-of-at-least-32-bytes", pair, "x").is_err());
    }

    trait CloneForTest {
        fn clone_for_test(&self) -> Self;
    }
    impl CloneForTest for TokenPair {
        fn clone_for_test(&self) -> Self {
            TokenPair {
                access_token: self.access_token.clone(),
                refresh_token: self.refresh_token.clone(),
                expires_in: self.expires_in,
            }
        }
    }
}
