//! Authentication for the Nexus URL space (REQ-NEXUS-SMOKE-001/002,
//! SYSTEM-001/018, SECURITY-005/027/029).
//!
//! A thin layer over the fork's own credential resolution
//! ([`try_resolve_auth_outcome`], the code path the format routes and the
//! Artifactory layer use): Basic `user:password`, Bearer access tokens and API
//! tokens resolve exactly as they do natively, and a deactivated user
//! (`disabled`/`locked` in Nexus terms) fails to resolve, so it gets `401`
//! (SECURITY-005). What it adds is the Nexus contract:
//!
//! - a few endpoints load balancers poll are served to anyone, credentials
//!   or not ([`is_unauthenticated_endpoint`]);
//! - a request without credentials runs as the configured anonymous user when
//!   Nexus anonymous access is enabled, and is answered `401` with the Nexus
//!   challenge otherwise (`Basic` on `/service/rest`, `BASIC` on
//!   `/repository`);
//! - a credential that does not validate is always `401`, never anonymous
//!   (SECURITY-029).
//!
//! Whether the principal may do what it asks is decided downstream by the
//! privilege engine (`authz`); the handlers take the principal through
//! [`NexusPrincipal`] in the request extensions or the [`NexusUser`]
//! extractor.

use std::sync::Arc;

use axum::{
    async_trait,
    extract::{FromRequestParts, Request, State},
    http::{header, request::Parts, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::api::middleware::auth::{
    extract_token, try_resolve_auth_outcome, AuthExtension, AuthOutcome,
};
use crate::api::SharedState;
use crate::services::auth_service::AuthService;

use super::error::{ChallengeScope, NexusError};
use super::{CONTENT_PREFIX, REST_PREFIX};

/// REST paths (below [`REST_PREFIX`]) Nexus serves without authentication,
/// for `GET`/`HEAD` only (nexus-system conventions).
const UNAUTHENTICATED_ENDPOINTS: [&str; 3] =
    ["/v1/status", "/v1/status/writable", "/v1/lifecycle/phase"];

/// Nexus's anonymous access setting (`/v1/security/anonymous`).
///
/// The oracle ships with anonymous access disabled, production with it
/// enabled; both must work, so the middleware reads the setting on every
/// request rather than at boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnonymousSettings {
    pub enabled: bool,
    pub user_id: String,
    pub realm_name: String,
}

impl Default for AnonymousSettings {
    /// A fresh Nexus 3.97 install: disabled, `anonymous`,
    /// `NexusAuthorizingRealm`.
    fn default() -> Self {
        Self {
            enabled: false,
            user_id: "anonymous".into(),
            realm_name: "NexusAuthorizingRealm".into(),
        }
    }
}

/// Where the middleware reads [`AnonymousSettings`] from. The settings API
/// (N4.6) swaps in its persisted store; until then the install default holds.
#[async_trait]
pub trait AnonymousSource: Send + Sync {
    async fn current(&self) -> AnonymousSettings;
}

/// The install default: anonymous access disabled.
pub struct DefaultAnonymous;

#[async_trait]
impl AnonymousSource for DefaultAnonymous {
    async fn current(&self) -> AnonymousSettings {
        AnonymousSettings::default()
    }
}

/// State of [`nexus_auth_middleware`]: one long-lived [`AuthService`], so its
/// API-token cache is shared across requests and flushed on user
/// deactivation like every other middleware's (#931).
#[derive(Clone)]
pub struct NexusAuthState {
    pub auth_service: Arc<AuthService>,
    pub anonymous: Arc<dyn AnonymousSource>,
}

impl NexusAuthState {
    pub fn new(state: &SharedState, anonymous: Arc<dyn AnonymousSource>) -> Self {
        let auth_service = Arc::new(AuthService::new(
            state.db.clone(),
            Arc::new(state.config.clone()),
        ));
        auth_service.register_for_global_flush();
        Self {
            auth_service,
            anonymous,
        }
    }
}

/// Who is calling a Nexus endpoint. Always present in the request extensions
/// behind [`nexus_auth_middleware`].
#[derive(Debug, Clone)]
pub enum NexusPrincipal {
    /// No credential on an endpoint Nexus serves to anyone.
    Unauthenticated,
    /// No credential, anonymous access enabled: runs as this Nexus user id.
    Anonymous { user_id: String },
    /// A validated credential.
    User(AuthExtension),
}

impl NexusPrincipal {
    pub fn user(&self) -> Option<&AuthExtension> {
        match self {
            Self::User(ext) => Some(ext),
            _ => None,
        }
    }
}

/// Whether `method path` is served without authentication.
pub fn is_unauthenticated_endpoint(method: &Method, path: &str) -> bool {
    (method == Method::GET || method == Method::HEAD)
        && path
            .strip_prefix(REST_PREFIX)
            .map(|rest| rest.trim_end_matches('/'))
            .is_some_and(|rest| UNAUTHENTICATED_ENDPOINTS.contains(&rest))
}

/// The challenge flavour of `path`: `BASIC` on content, `Basic` on REST.
pub fn challenge_scope(path: &str) -> ChallengeScope {
    let content = path
        .strip_prefix(CONTENT_PREFIX)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    if content {
        ChallengeScope::Content
    } else {
        ChallengeScope::Rest
    }
}

/// `401` with the Nexus challenge of `path`'s URL space and no body.
pub fn unauthorized(path: &str) -> Response {
    NexusError::unauthorized(challenge_scope(path)).into_response()
}

/// Resolve the caller and store a [`NexusPrincipal`] in the request
/// extensions, or answer `401`/`429`/`503` without running the handler.
pub async fn nexus_auth_middleware(
    State(state): State<NexusAuthState>,
    mut request: Request,
    next: Next,
) -> Response {
    // SECURITY-044: a cross-site unsafe request is refused whoever sends it.
    if super::security::csrf::sec_fetch_site_refused(request.method(), request.headers()) {
        return super::security::csrf::refused();
    }
    use super::security::realm_tokens::{self, Resolution};
    let content = challenge_scope(request.uri().path()) == ChallengeScope::Content;
    // FMT-A-087: a throttled NuGet key is refused, whatever else comes with it.
    let nuget_key = content
        .then(|| realm_tokens::nuget_throttle_key(request.headers()))
        .flatten();
    if let Some(secs) = nuget_key
        .as_deref()
        .and_then(super::security::basic::blocked)
    {
        return super::security::basic::too_many(secs);
    }
    // SECURITY-053..056: a package realm key, on the content URL space only.
    let realm = if content && !is_unauthenticated_endpoint(request.method(), request.uri().path()) {
        realm_tokens::resolve(&state.auth_service, request.headers()).await
    } else {
        Resolution::NotMine
    };
    let principal = if is_unauthenticated_endpoint(request.method(), request.uri().path()) {
        // Load balancers poll these; Nexus ignores whatever they send.
        NexusPrincipal::Unauthenticated
    } else if let Resolution::User(ext, native, via) = realm {
        // The native handlers behind the dispatcher take their own token.
        realm_tokens::forward_as(request.headers_mut(), &native);
        request.extensions_mut().insert(via);
        NexusPrincipal::User(ext)
    } else {
        use super::security::basic::{self, BasicHeader};
        // The anonymous docker token stands for "no credential": drop it so
        // neither the Basic parser nor the native handlers read it as one.
        if matches!(realm, Resolution::Anonymous) {
            request.headers_mut().remove(header::AUTHORIZATION);
        }
        let header = basic::parse(request.headers());
        let invalid_realm_key = matches!(realm, Resolution::Invalid);
        // A refused NuGet key (sent without `Authorization`) counts as a failure.
        if invalid_realm_key && request.headers().get(header::AUTHORIZATION).is_none() {
            if let Some(secs) = nuget_key
                .as_deref()
                .and_then(super::security::basic::record_failure)
            {
                return super::security::basic::too_many(secs);
            }
        }
        let mut outcome = match &header {
            _ if invalid_realm_key => AuthOutcome::InvalidCredential,
            // SECURITY-045: Nexus's own Basic parsing comes first.
            BasicHeader::Malformed => return basic::malformed(),
            BasicHeader::NoColon => return unauthorized(request.uri().path()),
            BasicHeader::Empty => AuthOutcome::NoCredential,
            BasicHeader::Credentials { username } => {
                // SECURITY-046: a blocked username is refused, right
                // password or not.
                if let Some(secs) = basic::blocked(username) {
                    return basic::too_many(secs);
                }
                try_resolve_auth_outcome(&state.auth_service, extract_token(&request), true).await
            }
            // REQ-NEXUS-FMT-B-026: outside the PubToken realm Nexus has no
            // `Bearer base64(user:password)`; the native fallback stops here.
            BasicHeader::NotBasic if content && password_bearer(request.headers()) => {
                AuthOutcome::InvalidCredential
            }
            BasicHeader::NotBasic => {
                try_resolve_auth_outcome(&state.auth_service, extract_token(&request), true).await
            }
        };
        if let BasicHeader::Credentials { username } = &header {
            if let Some(secs) = throttle_after(username, &outcome) {
                return basic::too_many(secs);
            }
        }
        // A UI session cookie stands in for a missing `Authorization`
        // credential (SECURITY-041); a dead session is no credential.
        if matches!(outcome, AuthOutcome::NoCredential) {
            outcome = session_outcome(&state, request.headers()).await;
            // SECURITY-043: a session-authenticated unsafe request must
            // double-submit the anti-CSRF token.
            if matches!(outcome, AuthOutcome::Resolved(_))
                && super::security::csrf::session_token_mismatch(
                    request.method(),
                    request.headers(),
                )
            {
                return super::security::csrf::refused();
            }
        }
        // SECURITY-058: the rutauth header names the user, no password.
        if matches!(outcome, AuthOutcome::NoCredential) {
            use super::system::capability_effects::{rut_auth, RutAuth};
            let peer = request
                .extensions()
                .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
                .map(|c| c.0.ip());
            let via_connector = request
                .extensions()
                .get::<super::docker::connectors::ViaConnector>()
                .is_some();
            match rut_auth(&state.auth_service, request.headers(), peer, via_connector).await {
                RutAuth::NotMine => {}
                RutAuth::Invalid => outcome = AuthOutcome::InvalidCredential,
                RutAuth::User(ext, native) => {
                    realm_tokens::forward_as(request.headers_mut(), &native);
                    outcome = AuthOutcome::Resolved(ext);
                }
            }
        }
        let anonymous = match outcome {
            AuthOutcome::NoCredential => Some(state.anonymous.current().await),
            _ => None,
        };
        let invalid = matches!(outcome, AuthOutcome::InvalidCredential);
        match principal_for(outcome, anonymous.as_ref(), request.uri().path()) {
            Ok(p) => p,
            // The docker challenge depends on the repository; the docker
            // token and npm login routes answer unauthenticated callers.
            Err(resp)
                if resp.status() == StatusCode::UNAUTHORIZED
                    && realm_tokens::defers(request.method(), request.uri().path()) =>
            {
                request
                    .extensions_mut()
                    .insert(realm_tokens::Deferred { invalid });
                NexusPrincipal::Unauthenticated
            }
            Err(resp) => return resp,
        }
    };
    if let Some(ext) = principal.user() {
        crate::api::middleware::request_span::record_user(&ext.username);
        // Native handlers reached through the Nexus layer read the fork's own
        // extension.
        request.extensions_mut().insert(ext.clone());
    }
    request.extensions_mut().insert(principal);
    next.run(request).await
}

/// The principal of the request's `NXSESSIONID` cookie, if it names a live
/// session; `NoCredential` otherwise. A database failure is a retryable
/// overload, never anonymous.
async fn session_outcome(state: &NexusAuthState, headers: &axum::http::HeaderMap) -> AuthOutcome {
    let Some(id) = super::security::session::session_id(headers) else {
        return AuthOutcome::NoCredential;
    };
    match super::security::session::resolve(state.auth_service.db(), id).await {
        Ok(Some(ext)) => AuthOutcome::Resolved(ext),
        Ok(None) => AuthOutcome::NoCredential,
        Err(e) => {
            tracing::warn!(error = %e, "nexus: resolving a UI session failed");
            AuthOutcome::Overloaded
        }
    }
}

/// Feed a Basic `username`'s resolution into the throttle (SECURITY-046):
/// a failure may start a block (`Some(retry_after)`), a success resets it.
fn throttle_after(username: &str, outcome: &AuthOutcome) -> Option<u64> {
    use super::security::basic;
    match outcome {
        AuthOutcome::InvalidCredential => basic::record_failure(username),
        AuthOutcome::Resolved(_) => {
            basic::record_success(username);
            None
        }
        _ => None,
    }
}

/// The decision of [`nexus_auth_middleware`], separated from the request
/// plumbing so it is unit-testable without a database. `anonymous` is the
/// current setting, read only when no credential was presented.
fn principal_for(
    outcome: AuthOutcome,
    anonymous: Option<&AnonymousSettings>,
    path: &str,
) -> Result<NexusPrincipal, Response> {
    match outcome {
        AuthOutcome::Resolved(ext) => Ok(NexusPrincipal::User(ext)),
        AuthOutcome::NoCredential => match anonymous {
            Some(s) if s.enabled => Ok(NexusPrincipal::Anonymous {
                user_id: s.user_id.clone(),
            }),
            // The HTML browse pages answer 404, not a challenge (CONTENT-095).
            _ if super::content::browse_html::is_browse_page(path) => {
                Ok(NexusPrincipal::Unauthenticated)
            }
            // The API document is anonymous, and so is its 404 (SYSTEM-049).
            _ if super::system::swagger::is_document_path(path) => {
                Ok(NexusPrincipal::Unauthenticated)
            }
            _ => Err(unauthorized(path)),
        },
        // Wrong credentials are never downgraded to anonymous (SECURITY-029).
        AuthOutcome::InvalidCredential => Err(unauthorized(path)),
        AuthOutcome::Overloaded => Err(with_retry_after(
            NexusError::plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "Authentication service is at capacity, retry shortly",
            )
            .into_response(),
            1,
        )),
        AuthOutcome::RateLimited(secs) => Err(with_retry_after(
            NexusError::plain(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many authentication attempts, retry later",
            )
            .into_response(),
            secs,
        )),
    }
}

fn with_retry_after(mut resp: Response, secs: u64) -> Response {
    resp.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    resp
}

fn principal_of(parts: &Parts) -> NexusPrincipal {
    // Missing only if a route was mounted outside the middleware: fail closed.
    parts
        .extensions
        .get::<NexusPrincipal>()
        .cloned()
        .unwrap_or(NexusPrincipal::Unauthenticated)
}

/// An authenticated caller (a validated credential). Anonymous and
/// unauthenticated callers get the `401` challenge.
#[derive(Debug, Clone)]
pub struct NexusUser(pub AuthExtension);

#[async_trait]
impl<S: Send + Sync> FromRequestParts<S> for NexusUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        match principal_of(parts) {
            NexusPrincipal::User(ext) => Ok(Self(ext)),
            _ => Err(unauthorized(parts.uri.path())),
        }
    }
}

/// The caller of a read-only REST endpoint Nexus also serves the anonymous
/// user (the repository list, search): a user, or the anonymous user while
/// anonymous access is on. Their privileges decide what they see.
pub struct NexusCaller(pub NexusPrincipal);

#[async_trait]
impl<S: Send + Sync> FromRequestParts<S> for NexusCaller {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        match principal_of(parts) {
            p @ (NexusPrincipal::User(_) | NexusPrincipal::Anonymous { .. }) => Ok(Self(p)),
            _ => Err(unauthorized(parts.uri.path())),
        }
    }
}

/// Whether `Authorization` is a `Bearer base64(user:password)` (the pub
/// client's credential, valid only through the `PubToken` realm).
fn password_bearer(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(super::security::realm_tokens::parse_pub_bearer)
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_bearers_are_recognised() {
        use base64::Engine;
        let b = base64::engine::general_purpose::STANDARD.encode("admin:pw");
        let mut h = axum::http::HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            format!("Bearer {b}").parse().unwrap(),
        );
        assert!(password_bearer(&h));
        h.insert(header::AUTHORIZATION, "Bearer a.b.c".parse().unwrap());
        assert!(!password_bearer(&h));
        h.insert(header::AUTHORIZATION, format!("Token {b}").parse().unwrap());
        assert!(!password_bearer(&h));
        assert!(!password_bearer(&axum::http::HeaderMap::new()));
    }
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use axum::{routing::get, Router};
    use tower::ServiceExt;

    fn user() -> AuthExtension {
        AuthExtension {
            username: "u1".into(),
            ..Default::default()
        }
    }

    fn enabled(user_id: &str) -> AnonymousSettings {
        AnonymousSettings {
            enabled: true,
            user_id: user_id.into(),
            ..Default::default()
        }
    }

    fn challenge(resp: &Response) -> Option<&str> {
        resp.headers()
            .get(header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok())
    }

    #[test]
    fn health_and_phase_reads_are_unauthenticated() {
        for (m, p) in [
            (Method::GET, "/service/rest/v1/status"),
            (Method::HEAD, "/service/rest/v1/status"),
            (Method::GET, "/service/rest/v1/status/"),
            (Method::GET, "/service/rest/v1/status/writable"),
            (Method::GET, "/service/rest/v1/lifecycle/phase"),
        ] {
            assert!(is_unauthenticated_endpoint(&m, p), "{m} {p}");
        }
        for (m, p) in [
            (Method::PUT, "/service/rest/v1/lifecycle/phase"),
            (Method::POST, "/service/rest/v1/status"),
            (Method::GET, "/service/rest/v1/status/check"),
            (Method::GET, "/service/rest/v1/statusx"),
            (Method::GET, "/service/rest/beta/status"),
            (Method::GET, "/v1/status"),
            (Method::GET, "/repository/v1/status"),
        ] {
            assert!(!is_unauthenticated_endpoint(&m, p), "{m} {p}");
        }
    }

    #[test]
    fn challenge_scope_follows_the_url_space() {
        assert_eq!(
            challenge_scope("/repository/raw/a.txt"),
            ChallengeScope::Content
        );
        assert_eq!(challenge_scope("/repository"), ChallengeScope::Content);
        assert_eq!(
            challenge_scope("/service/rest/v1/repositories"),
            ChallengeScope::Rest
        );
        assert_eq!(challenge_scope("/repositoryx"), ChallengeScope::Rest);
    }

    #[test]
    fn no_credential_with_anonymous_disabled_is_challenged() {
        let off = AnonymousSettings::default();
        for (path, want) in [
            (
                "/service/rest/v1/security/users",
                "Basic realm=\"Sonatype Nexus Repository Manager\"",
            ),
            (
                "/repository/raw/a.txt",
                "BASIC realm=\"Sonatype Nexus Repository Manager\"",
            ),
        ] {
            let resp = principal_for(AuthOutcome::NoCredential, Some(&off), path).unwrap_err();
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{path}");
            assert_eq!(challenge(&resp), Some(want), "{path}");
        }
    }

    #[test]
    fn api_document_without_credentials_runs_unauthenticated() {
        let off = AnonymousSettings::default();
        for path in ["/service/rest/swagger.json", "/service/rest/swagger.YAML"] {
            let p = principal_for(AuthOutcome::NoCredential, Some(&off), path).unwrap();
            assert!(matches!(p, NexusPrincipal::Unauthenticated), "{path}");
            let resp = principal_for(AuthOutcome::InvalidCredential, Some(&off), path).unwrap_err();
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{path}");
        }
    }

    #[test]
    fn browse_pages_without_credentials_run_unauthenticated() {
        let off = AnonymousSettings::default();
        let p = principal_for(
            AuthOutcome::NoCredential,
            Some(&off),
            "/service/rest/repository/browse/r/",
        )
        .unwrap();
        assert!(matches!(p, NexusPrincipal::Unauthenticated));
        let resp = principal_for(
            AuthOutcome::InvalidCredential,
            None,
            "/service/rest/repository/browse/r/",
        )
        .unwrap_err();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn no_credential_with_anonymous_enabled_runs_as_the_configured_user() {
        let p = principal_for(
            AuthOutcome::NoCredential,
            Some(&enabled("guest-u")),
            "/repository/raw/a.txt",
        )
        .unwrap();
        assert!(matches!(p, NexusPrincipal::Anonymous { ref user_id } if user_id == "guest-u"));
        assert!(p.user().is_none());
    }

    #[test]
    fn wrong_credentials_are_never_anonymous() {
        let resp = principal_for(
            AuthOutcome::InvalidCredential,
            Some(&enabled("anonymous")),
            "/service/rest/v1/status/check",
        )
        .unwrap_err();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            challenge(&resp),
            Some("Basic realm=\"Sonatype Nexus Repository Manager\"")
        );
    }

    #[test]
    fn resolved_credentials_are_the_user() {
        let p = principal_for(AuthOutcome::Resolved(user()), None, "/repository/r/x").unwrap();
        assert_eq!(p.user().map(|u| u.username.as_str()), Some("u1"));
    }

    #[test]
    fn overload_and_rate_limit_are_retryable() {
        let resp = principal_for(AuthOutcome::Overloaded, None, "/repository/r/x").unwrap_err();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(resp.headers()[header::RETRY_AFTER], "1");
        let resp =
            principal_for(AuthOutcome::RateLimited(7), None, "/service/rest/v1/x").unwrap_err();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(resp.headers()[header::RETRY_AFTER], "7");
    }

    #[test]
    fn basic_outcomes_drive_the_throttle() {
        let u = "nexus-auth-throttle-after-test";
        crate::compat::nexus::security::basic::record_success(u);
        for _ in 0..3 {
            assert_eq!(throttle_after(u, &AuthOutcome::InvalidCredential), None);
        }
        assert_eq!(throttle_after(u, &AuthOutcome::Overloaded), None);
        assert_eq!(throttle_after(u, &AuthOutcome::Resolved(user())), None);
        for _ in 0..3 {
            assert_eq!(throttle_after(u, &AuthOutcome::InvalidCredential), None);
        }
        assert_eq!(throttle_after(u, &AuthOutcome::InvalidCredential), Some(30));
        crate::compat::nexus::security::basic::record_success(u);
    }

    #[tokio::test]
    async fn default_anonymous_source_is_disabled() {
        let s = DefaultAnonymous.current().await;
        assert_eq!(s, AnonymousSettings::default());
        assert!(!s.enabled);
        assert_eq!(s.user_id, "anonymous");
        assert_eq!(s.realm_name, "NexusAuthorizingRealm");
    }

    async fn status_of(principal: Option<NexusPrincipal>, path: &str) -> (StatusCode, String) {
        let app: Router = Router::new().route(
            "/*rest",
            get(|NexusUser(u): NexusUser| async move { u.username }),
        );
        let mut req = HttpRequest::builder()
            .uri(path)
            .body(Body::empty())
            .unwrap();
        if let Some(p) = principal {
            req.extensions_mut().insert(p);
        }
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let ch = challenge(&resp).unwrap_or_default().to_string();
        (status, ch)
    }

    #[tokio::test]
    async fn nexus_user_extractor_admits_only_validated_credentials() {
        let (s, _) = status_of(Some(NexusPrincipal::User(user())), "/service/rest/v1/x").await;
        assert_eq!(s, StatusCode::OK);
        for p in [
            None,
            Some(NexusPrincipal::Unauthenticated),
            Some(NexusPrincipal::Anonymous {
                user_id: "anonymous".into(),
            }),
        ] {
            let (s, ch) = status_of(p, "/repository/r/x").await;
            assert_eq!(s, StatusCode::UNAUTHORIZED);
            assert!(ch.starts_with("BASIC "), "{ch}");
        }
    }
}
