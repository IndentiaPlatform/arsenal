//! Authentication for the compat URL space (REQ-SECURITY-001..005, 041,
//! REQ-REPOS-023, REQ-MAVEN-018/019, REQ-PYPI-018).
//!
//! A thin layer over the fork's own credential resolution
//! ([`try_resolve_auth_outcome`], the same code path the format routes use):
//! Basic `user:password`, Bearer access tokens, API tokens and `X-Api-Key`
//! all resolve exactly as they do on `/maven` or `/npm`. What it adds is the
//! Artifactory contract on top:
//!
//! - an access token (JWT or API token) is accepted as the Basic *password*,
//!   the way `jf`, Maven and pip send it (`allow_basic_api_token = true`);
//! - a `401` carries `WWW-Authenticate: Basic realm="Artifactory Realm"` and
//!   the error envelope of the path's URL space (`/artifactory`, `/access`,
//!   `/xray`), with the observed message `Bad Credentials` for a credential
//!   that does not validate;
//! - a request without credentials becomes the [`CompatPrincipal::Anonymous`]
//!   principal, but only where anonymous callers may get an answer at all:
//!   the ping endpoints and artifact *reads*. Whether the anonymous principal
//!   may read a given repository is decided downstream by the repository's
//!   own anonymous-read rules (DEEP-REPO-060: being unauthenticated grants
//!   nothing by itself). Management APIs and every write answer `401`
//!   straight away, so a client that only sends credentials after a
//!   challenge (Maven deploy, pip) gets to send them.
//!
//! Handlers take the principal through the [`CompatUser`] (authenticated) or
//! [`CompatAdmin`] (authenticated admin, else `403`) extractors.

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

use super::error::error_for_path;

/// The realm every compat `401` challenges with.
pub const REALM_CHALLENGE: &str = "Basic realm=\"Artifactory Realm\"";

/// Message of a `401` for a credential that failed to validate (observed).
pub const BAD_CREDENTIALS: &str = "Bad Credentials";

/// Message of a `401` for a request that carried no credential.
pub const AUTH_REQUIRED: &str = "Authentication is required";

/// Message of a `403` for a non-admin on an admin-only API.
pub const ADMIN_REQUIRED: &str = "Only admin users are allowed to perform this action";

/// Message of a `403` for a repository-restricted token on an instance-wide
/// admin API (token scope binds ahead of admin, #3901/#4273).
pub const SCOPED_TOKEN_REFUSED: &str =
    "A repository-restricted token cannot use an instance-wide admin API";

/// Why `user` may not use an instance-wide admin API, or `None` when it may.
///
/// The native instance-wide gate ([`AuthExtension::require_unscoped_admin`]):
/// an effective admin (`is_admin` is already gated on the `admin` token scope)
/// whose credential is not restricted to some repositories.
pub fn unscoped_admin_refusal(user: &AuthExtension) -> Option<&'static str> {
    if !user.is_admin {
        Some(ADMIN_REQUIRED)
    } else if user.require_unscoped_admin("instance-wide APIs").is_err() {
        Some(SCOPED_TOKEN_REFUSED)
    } else {
        None
    }
}

/// Whether `user` is an instance-wide admin (see [`unscoped_admin_refusal`]).
pub fn is_unscoped_admin(user: &AuthExtension) -> bool {
    unscoped_admin_refusal(user).is_none()
}

/// Whether `user` may perform native `action` on repository `repo_id`: the
/// native visibility predicate `in_scope AND (is_admin OR grants)`. The
/// token's repository restriction binds ahead of admin, so a
/// repository-restricted admin token is refused every repository outside
/// its list. Always a capability question, never the action-blind tenant
/// gate (#3331).
pub async fn may_access_repo(
    state: &SharedState,
    user: &AuthExtension,
    repo_id: uuid::Uuid,
    action: &'static str,
) -> crate::error::Result<bool> {
    use crate::services::repository_service::RepoAccess;
    if !user.can_access_repo(repo_id) {
        return Ok(false);
    }
    if user.is_admin {
        return Ok(true);
    }
    state
        .create_repository_service()
        .user_can_access_repo(repo_id, user.user_id, RepoAccess::Action(action))
        .await
}

/// The broad listing a caller's readable set is cut from: everything for an
/// admin, public/internal plus any-grant repositories for a user, public
/// repositories for an anonymous caller. Never the answer on its own: pass
/// the result through [`readable_repo_ids`] / [`readable_repos`] (R15).
pub fn listing_superset(
    user: Option<&AuthExtension>,
) -> crate::services::repository_service::RepoVisibility {
    use crate::services::repository_service::RepoVisibility;
    match user {
        None => RepoVisibility::PublicOnly,
        Some(u) if u.is_admin => RepoVisibility::All,
        Some(u) => RepoVisibility::User(u.user_id),
    }
}

/// What [`readable_repo_ids`] still has to ask the database about one
/// candidate repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadCheck {
    /// Refused without a lookup.
    Refuse,
    /// Admitted without a lookup.
    Admit,
    /// Admitted only with a `read` entitlement on the repository.
    NeedsRead,
}

/// The pure half of the readable-repository rule (R15). A repository-restricted
/// token confines every caller, admins included, to its list, and never widens
/// what the user may read: inside the list, an admin reads everything, a user
/// reads non-private repositories and the private ones it holds `read` on.
/// Anonymous callers read public repositories only.
pub fn read_check(
    user: Option<&AuthExtension>,
    repo_id: uuid::Uuid,
    visibility: crate::models::repository::RepositoryVisibility,
) -> ReadCheck {
    use crate::models::repository::RepositoryVisibility as V;
    match user {
        None if visibility == V::Public => ReadCheck::Admit,
        None => ReadCheck::Refuse,
        Some(u) if !u.can_access_repo(repo_id) => ReadCheck::Refuse,
        Some(u) if u.is_admin => ReadCheck::Admit,
        Some(_) if visibility == V::Private => ReadCheck::NeedsRead,
        Some(_) => ReadCheck::Admit,
    }
}

/// The subset of `candidates` (id, visibility) the caller may read, in
/// input order: [`read_check`], with `read` resolved through the native
/// [`RepositoryService::user_can_access_repo`] (role assignments, permission
/// rules and compat path grants), never an arbitrary grant.
///
/// [`RepositoryService::user_can_access_repo`]: crate::services::repository_service::RepositoryService::user_can_access_repo
pub async fn readable_repo_ids(
    state: &SharedState,
    user: Option<&AuthExtension>,
    candidates: &[(uuid::Uuid, crate::models::repository::RepositoryVisibility)],
) -> crate::error::Result<Vec<uuid::Uuid>> {
    use crate::services::repository_service::RepoAccess;
    let service = state.create_repository_service();
    let mut out = Vec::with_capacity(candidates.len());
    for (id, visibility) in candidates {
        let admit = match read_check(user, *id, *visibility) {
            ReadCheck::Refuse => false,
            ReadCheck::Admit => true,
            ReadCheck::NeedsRead => match user {
                Some(u) => {
                    service
                        .user_can_access_repo(*id, u.user_id, RepoAccess::READ)
                        .await?
                }
                None => false,
            },
        };
        if admit {
            out.push(*id);
        }
    }
    Ok(out)
}

/// The repositories `user` may read: the [`listing_superset`] cut down by
/// [`readable_repo_ids`] (R15).
pub async fn readable_repos(
    state: &SharedState,
    user: Option<&AuthExtension>,
    cap: i64,
) -> crate::error::Result<Vec<crate::models::repository::Repository>> {
    Ok(readable_repos_counted(state, user, cap).await?.0)
}

/// [`readable_repos`] with the size of the whole listing superset, so a
/// caller can tell when `cap` cut it short (R36).
pub async fn readable_repos_counted(
    state: &SharedState,
    user: Option<&AuthExtension>,
    cap: i64,
) -> crate::error::Result<(Vec<crate::models::repository::Repository>, i64)> {
    let (repos, total) = state
        .create_repository_service()
        .list(0, cap, None, None, listing_superset(user), None, None)
        .await?;
    let candidates: Vec<_> = repos.iter().map(|r| (r.id, r.visibility)).collect();
    let keep: std::collections::HashSet<uuid::Uuid> = readable_repo_ids(state, user, &candidates)
        .await?
        .into_iter()
        .collect();
    let readable = repos.into_iter().filter(|r| keep.contains(&r.id)).collect();
    Ok((readable, total))
}

/// The repositories named `keys` that `user` may read, as `(id, key)`:
/// the [`listing_superset`] restricted to those keys, cut down by
/// [`readable_repo_ids`] like [`readable_repos_counted`]. Reads at most
/// `keys.len()` rows whatever the size of the instance (R44, B6).
pub async fn readable_repos_named(
    state: &SharedState,
    user: Option<&AuthExtension>,
    keys: &[String],
) -> crate::error::Result<Vec<(uuid::Uuid, String)>> {
    use crate::services::repository_service::{build_visibility_clause_for, VisibilityBind};
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let (clause, bind) = build_visibility_clause_for(&listing_superset(user), "repositories", 2);
    let sql = format!(
        "SELECT id, key, visibility FROM repositories \
         WHERE key = ANY($1) AND ({clause}) AND key NOT LIKE '~deleting~%' \
           AND NOT EXISTS (SELECT 1 FROM repository_delete_jobs j \
                           WHERE j.repository_id = repositories.id \
                             AND j.status IN ('pending', 'running')) \
         ORDER BY key"
    );
    let query = arsenal_store::query_as::<
        _,
        (
            uuid::Uuid,
            String,
            crate::models::repository::RepositoryVisibility,
        ),
    >(arsenal_store::AssertSqlSafe(sql))
    .bind(keys);
    let query = match bind {
        VisibilityBind::User(id) => query.bind(id),
        VisibilityBind::Ids(ids) => query.bind(ids),
    };
    let rows = query
        .fetch_all(&state.db)
        .await
        .map_err(|e| crate::error::AppError::Database(e.to_string()))?;
    let candidates: Vec<_> = rows.iter().map(|(id, _, v)| (*id, *v)).collect();
    let keep: std::collections::HashSet<uuid::Uuid> = readable_repo_ids(state, user, &candidates)
        .await?
        .into_iter()
        .collect();
    Ok(rows
        .into_iter()
        .filter(|(id, _, _)| keep.contains(id))
        .map(|(id, key, _)| (id, key))
        .collect())
}

/// The token half of a repository action: the credential carries `scope`
/// (`write:artifacts`, `delete:artifacts`, ...) and, when `repo` is given, is
/// not restricted away from it. Checked before any entitlement (admin or
/// permission target), because token scope binds ahead of both.
pub fn token_allows(user: &AuthExtension, scope: &str, repo: Option<uuid::Uuid>) -> bool {
    user.has_scope(scope) && repo.is_none_or(|id| user.can_access_repo(id))
}

/// Endpoints any caller may reach without credentials (REQ-SECURITY-001;
/// the Xray probes: REQ-SCAN-001, 002).
const ANONYMOUS_ENDPOINTS: [&str; 6] = [
    "/artifactory/api/system/ping",
    "/access/api/v1/system/ping",
    "/xray/api/v1/system/ping",
    "/xray/api/v1/system/version",
    "/xray/api/v1/system/liveness",
    "/xray/api/v1/system/readiness",
];

/// `/artifactory/api/<format>/...` prefixes whose reads are package-client
/// content (npm, pip, docker, ...), not management calls.
const FORMAT_API_SEGMENTS: [&str; 11] = [
    "npm", "pypi", "docker", "nuget", "go", "helm", "gems", "cargo", "conan", "composer", "conda",
];

/// State of [`compat_auth_middleware`]: one long-lived [`AuthService`], so
/// its API-token cache is shared across requests and flushed on user
/// deactivation like every other middleware's (#931).
#[derive(Clone)]
pub struct CompatAuthState {
    pub auth_service: Arc<AuthService>,
}

impl CompatAuthState {
    pub fn new(state: &SharedState) -> Self {
        let auth_service = Arc::new(AuthService::new(
            state.db.clone(),
            Arc::new(state.config.clone()),
        ));
        auth_service.register_for_global_flush();
        Self { auth_service }
    }
}

/// Who is calling a compat endpoint. Always present in the request
/// extensions behind [`compat_auth_middleware`].
#[derive(Debug, Clone)]
pub enum CompatPrincipal {
    /// No credential was presented, on a path anonymous callers may reach.
    Anonymous,
    /// A validated credential.
    User(AuthExtension),
}

impl CompatPrincipal {
    pub fn user(&self) -> Option<&AuthExtension> {
        match self {
            Self::Anonymous => None,
            Self::User(ext) => Some(ext),
        }
    }

    /// The Artifactory user name; the built-in `anonymous` principal
    /// (DEEP-REPO-059) when unauthenticated.
    pub fn username(&self) -> &str {
        match self {
            Self::Anonymous => "anonymous",
            Self::User(ext) => &ext.username,
        }
    }
}

/// Marker extension: the request carried a credential that failed to
/// validate and was let through as anonymous (token endpoint only).
#[derive(Debug, Clone, Copy)]
pub struct CredentialRejected;

fn is_token_endpoint(method: &Method, path: &str) -> bool {
    (method == Method::POST && path.trim_end_matches('/') == super::tokens::TOKEN_ENDPOINT)
        || super::access_tokens::is_access_token_endpoint(method, path)
        || super::access_ext::is_credentialless_endpoint(method, path)
}

/// Whether a request without credentials may proceed as
/// [`CompatPrincipal::Anonymous`].
pub fn anonymous_may_reach(method: &Method, path: &str) -> bool {
    let path = path.trim_end_matches('/');
    if ANONYMOUS_ENDPOINTS.contains(&path)
        || is_token_endpoint(method, path)
        || super::platform::anonymous::may_reach(method, path)
    {
        return true;
    }
    if !(method == Method::GET || method == Method::HEAD) {
        return false;
    }
    let Some(rest) = path.strip_prefix("/artifactory/") else {
        return false;
    };
    match rest.strip_prefix("api/") {
        // Content of a repository: `/artifactory/<repo>/<path>`.
        None => !rest.is_empty() && rest != "api",
        Some(api) => {
            let segment = api.split('/').next().unwrap_or_default();
            FORMAT_API_SEGMENTS.contains(&segment)
        }
    }
}

/// A `401` in the path's envelope, with the Artifactory Basic challenge
/// (a bearer-only platform service answers its own body instead, see
/// [`super::platform::auth::middleware_refusal`]).
pub fn unauthorized(path: &str, message: &str) -> Response {
    if let Some(resp) = super::platform::auth::middleware_refusal(path) {
        return resp;
    }
    let mut resp = error_for_path(path, StatusCode::UNAUTHORIZED, message);
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static(REALM_CHALLENGE),
    );
    resp
}

/// Resolve the caller and store a [`CompatPrincipal`] in the request
/// extensions, or answer `401`/`429`/`503` without running the handler.
pub async fn compat_auth_middleware(
    State(state): State<CompatAuthState>,
    mut request: Request,
    next: Next,
) -> Response {
    // Bearer-only spaces refuse Basic before the credential is resolved
    // (REQ-INTEGRATIONS-019, 026; REQ-PLATFORM-011, 043).
    if let Some(resp) = super::bearer::basic_refusal(request.uri().path(), request.headers()) {
        return resp;
    }
    let token = extract_token(&request);
    let kind = super::platform::auth::CredentialKind::of(&token, request.headers());
    let outcome = try_resolve_auth_outcome(&state.auth_service, token, true).await;
    let path = request.uri().path();
    let rejected = matches!(outcome, AuthOutcome::InvalidCredential);
    let principal = match principal_for(outcome, request.method(), path) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    // REQ-ACCESS-013: members of an `admin_privileges` group are admins.
    // One lookup per request, here only. Scope (review m2): the promotion
    // holds in compat handlers and in the native handlers they call with this
    // extension. A native route reached directly, or through
    // `content::dispatch` (which re-authenticates natively), does not see it,
    // so a group admin is not a native admin there. Grant native admin
    // through `users.is_admin` when that is needed.
    let principal = match principal {
        CompatPrincipal::User(ext) => CompatPrincipal::User(
            super::access::groups::promote_group_admin(state.auth_service.db(), ext).await,
        ),
        anonymous => anonymous,
    };
    if rejected {
        // Only reachable on the token endpoint (see `principal_for`).
        request.extensions_mut().insert(CredentialRejected);
    }
    if let Some(ext) = principal.user() {
        crate::api::middleware::request_span::record_user(&ext.username);
        // Existing handlers reached through the compat layer read the
        // fork's own extension.
        request.extensions_mut().insert(ext.clone());
    }
    request.extensions_mut().insert(principal);
    request.extensions_mut().insert(kind);
    next.run(request).await
}

/// The decision of [`compat_auth_middleware`], separated from the request
/// plumbing so it is unit-testable without a database.
fn principal_for(
    outcome: AuthOutcome,
    method: &Method,
    path: &str,
) -> Result<CompatPrincipal, Response> {
    match outcome {
        AuthOutcome::Resolved(ext) => Ok(CompatPrincipal::User(ext)),
        AuthOutcome::NoCredential if anonymous_may_reach(method, path) => {
            Ok(CompatPrincipal::Anonymous)
        }
        AuthOutcome::NoCredential => Err(unauthorized(path, AUTH_REQUIRED)),
        // The CLI refreshes its session with a form that carries the refresh
        // token, usually alongside the expired Bearer it replaces: the token
        // endpoint decides per grant (super::tokens).
        AuthOutcome::InvalidCredential if is_token_endpoint(method, path) => {
            Ok(CompatPrincipal::Anonymous)
        }
        AuthOutcome::InvalidCredential => Err(unauthorized(path, BAD_CREDENTIALS)),
        AuthOutcome::Overloaded => Err(with_retry_after(
            error_for_path(
                path,
                StatusCode::SERVICE_UNAVAILABLE,
                "Authentication service is at capacity, retry shortly",
            ),
            1,
        )),
        AuthOutcome::RateLimited(secs) => Err(with_retry_after(
            error_for_path(
                path,
                StatusCode::TOO_MANY_REQUESTS,
                "Too many authentication attempts, retry later",
            ),
            secs,
        )),
    }
}

fn with_retry_after(mut resp: Response, secs: u64) -> Response {
    resp.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    resp
}

fn principal_of(parts: &Parts) -> CompatPrincipal {
    // Missing only if a route was mounted outside the compat middleware;
    // fail closed as anonymous.
    parts
        .extensions
        .get::<CompatPrincipal>()
        .cloned()
        .unwrap_or(CompatPrincipal::Anonymous)
}

/// An authenticated caller; anonymous callers get a `401` challenge.
#[derive(Debug, Clone)]
pub struct CompatUser(pub AuthExtension);

#[async_trait]
impl<S: Send + Sync> FromRequestParts<S> for CompatUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        match principal_of(parts) {
            CompatPrincipal::User(ext) => Ok(Self(ext)),
            CompatPrincipal::Anonymous => Err(unauthorized(parts.uri.path(), AUTH_REQUIRED)),
        }
    }
}

/// An authenticated instance-wide admin: anonymous gets `401`, a non-admin
/// or a repository-restricted token `403` (REQ-SECURITY-005).
#[derive(Debug, Clone)]
pub struct CompatAdmin(pub AuthExtension);

#[async_trait]
impl<S: Send + Sync> FromRequestParts<S> for CompatAdmin {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let CompatUser(ext) = CompatUser::from_request_parts(parts, state).await?;
        match unscoped_admin_refusal(&ext) {
            None => Ok(Self(ext)),
            Some(message) => Err(
                error_for_path(parts.uri.path(), StatusCode::FORBIDDEN, message).into_response(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::access_scope::AccessScope;
    use axum::body::{to_bytes, Body};
    use axum::http::Request as HttpRequest;
    use axum::{routing::get, Router};
    use serde_json::Value;
    use tower::ServiceExt;

    fn user(is_admin: bool) -> AuthExtension {
        AuthExtension {
            username: "u1".into(),
            is_admin,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        }
    }

    /// An admin-owned, admin-scoped token restricted to one repository.
    fn restricted_admin() -> AuthExtension {
        AuthExtension {
            allowed_repo_ids: AccessScope::Restricted(vec![uuid::Uuid::new_v4()]),
            scopes: Some(vec!["admin".into()]),
            ..user(true)
        }
    }

    #[test]
    fn instance_wide_admin_refuses_repo_restricted_tokens() {
        assert_eq!(unscoped_admin_refusal(&user(true)), None);
        assert_eq!(unscoped_admin_refusal(&user(false)), Some(ADMIN_REQUIRED));
        assert_eq!(
            unscoped_admin_refusal(&restricted_admin()),
            Some(SCOPED_TOKEN_REFUSED)
        );
        assert!(!is_unscoped_admin(&restricted_admin()));
    }

    #[test]
    fn token_allows_needs_scope_and_repo() {
        let repo = uuid::Uuid::new_v4();
        let read_only = AuthExtension {
            scopes: Some(vec!["read:artifacts".into()]),
            ..user(true)
        };
        assert!(!token_allows(&read_only, "write:artifacts", Some(repo)));
        assert!(!token_allows(&read_only, "delete:artifacts", None));
        assert!(token_allows(&read_only, "read:artifacts", Some(repo)));
        // Interactive / Basic password: no scope ceiling, every repo.
        assert!(token_allows(&user(false), "delete:artifacts", Some(repo)));
        let restricted = restricted_admin();
        assert!(!token_allows(&restricted, "delete:artifacts", Some(repo)));
        let own = match &restricted.allowed_repo_ids {
            AccessScope::Restricted(ids) => ids[0],
            AccessScope::Admin => unreachable!(),
        };
        assert!(token_allows(&restricted, "delete:artifacts", Some(own)));
    }

    #[test]
    fn read_check_never_lets_a_token_widen_the_users_reads() {
        use crate::models::repository::RepositoryVisibility as V;
        let any = uuid::Uuid::new_v4();
        // Anonymous: public only.
        assert_eq!(read_check(None, any, V::Public), ReadCheck::Admit);
        assert_eq!(read_check(None, any, V::Internal), ReadCheck::Refuse);
        assert_eq!(read_check(None, any, V::Private), ReadCheck::Refuse);
        // A plain user: private repositories need a read entitlement.
        let plain = user(false);
        assert_eq!(
            read_check(Some(&plain), any, V::Private),
            ReadCheck::NeedsRead
        );
        assert_eq!(read_check(Some(&plain), any, V::Internal), ReadCheck::Admit);
        // A user's repository-restricted token (e.g. `match_pattern:"*"`): the
        // restriction narrows, it never admits a private repo on its own.
        let wide = AuthExtension {
            allowed_repo_ids: AccessScope::from(Some(vec![any])),
            ..user(false)
        };
        assert_eq!(
            read_check(Some(&wide), any, V::Private),
            ReadCheck::NeedsRead
        );
        let other = uuid::Uuid::new_v4();
        assert_eq!(read_check(Some(&wide), other, V::Public), ReadCheck::Refuse);
        // Admins: everything, but still inside their token's list.
        assert_eq!(
            read_check(Some(&user(true)), any, V::Private),
            ReadCheck::Admit
        );
        let restricted = restricted_admin();
        assert_eq!(
            read_check(Some(&restricted), any, V::Public),
            ReadCheck::Refuse
        );
        let own = match &restricted.allowed_repo_ids {
            AccessScope::Restricted(ids) => ids[0],
            AccessScope::Admin => unreachable!(),
        };
        assert_eq!(
            read_check(Some(&restricted), own, V::Private),
            ReadCheck::Admit
        );
    }

    #[test]
    fn listing_superset_follows_the_caller() {
        use crate::services::repository_service::RepoVisibility;
        assert!(matches!(listing_superset(None), RepoVisibility::PublicOnly));
        assert!(matches!(
            listing_superset(Some(&user(true))),
            RepoVisibility::All
        ));
        let plain = user(false);
        assert!(matches!(
            listing_superset(Some(&plain)),
            RepoVisibility::User(u) if u == plain.user_id
        ));
    }

    async fn json_of(resp: Response) -> (StatusCode, axum::http::HeaderMap, Value) {
        let status = resp.status();
        let headers = resp.headers().clone();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, headers, serde_json::from_slice(&body).unwrap())
    }

    #[test]
    fn anonymous_reaches_ping_and_content_reads_only() {
        for (m, p) in [
            (Method::GET, "/artifactory/api/system/ping"),
            (Method::GET, "/artifactory/api/system/ping/"),
            (Method::POST, "/access/api/v1/system/ping"),
            (Method::GET, "/xray/api/v1/system/ping"),
            (Method::GET, "/xray/api/v1/system/version"),
            (Method::GET, "/xray/api/v1/system/liveness"),
            (Method::GET, "/xray/api/v1/system/readiness"),
            (Method::GET, "/artifactory/libs-release/org/a/1/a-1.jar"),
            (Method::HEAD, "/artifactory/libs-release/org/a/1/a-1.jar"),
            (Method::GET, "/artifactory/api/npm/npm-local/lodash"),
            (Method::GET, "/artifactory/api/pypi/pypi-local/simple/foo/"),
            (Method::POST, "/artifactory/api/security/token"),
            (Method::POST, "/access/api/v1/oidc/token"),
            (Method::POST, "/access/api/v1/aws/token"),
        ] {
            assert!(anonymous_may_reach(&m, p), "{m} {p}");
        }
        for (m, p) in [
            (Method::GET, "/artifactory/api/repositories"),
            (Method::GET, "/artifactory/api/security/users"),
            (Method::GET, "/artifactory/api/system/version"),
            (Method::GET, "/artifactory/api"),
            (Method::GET, "/artifactory"),
            (Method::GET, "/artifactory/"),
            (Method::PUT, "/artifactory/libs-release/org/a/1/a-1.jar"),
            (Method::DELETE, "/artifactory/libs-release/org"),
            (Method::PUT, "/artifactory/api/npm/npm-local/lodash"),
            (Method::GET, "/access/api/v1/tokens"),
            (Method::GET, "/xray/api/v1/watches"),
            (Method::GET, "/artifactory/api/security/token"),
            (Method::GET, "/access/api/v1/aws/token"),
        ] {
            assert!(!anonymous_may_reach(&m, p), "{m} {p}");
        }
    }

    #[tokio::test]
    async fn missing_credentials_on_management_api_is_a_basic_challenge() {
        let resp = principal_for(
            AuthOutcome::NoCredential,
            &Method::GET,
            "/artifactory/api/repositories",
        )
        .unwrap_err();
        let (status, headers, body) = json_of(resp).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(headers[header::WWW_AUTHENTICATE], REALM_CHALLENGE);
        assert_eq!(body["errors"][0]["status"], 401);
        assert_eq!(body["errors"][0]["message"], AUTH_REQUIRED);
    }

    #[tokio::test]
    async fn event_service_refusals_use_its_own_body_without_a_challenge() {
        // REQ-PLATFORM-011: missing or bad credentials on the event service.
        for outcome in [AuthOutcome::NoCredential, AuthOutcome::InvalidCredential] {
            let resp =
                principal_for(outcome, &Method::GET, "/event/api/v1/subscriptions").unwrap_err();
            let (status, headers, body) = json_of(resp).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert!(headers.get(header::WWW_AUTHENTICATE).is_none());
            assert_eq!(body["code"], "AUTHENTICATION_REQUIRED");
        }
        // Only the `/event` service: a look-alike prefix keeps the envelope.
        let resp = principal_for(AuthOutcome::NoCredential, &Method::GET, "/events/x").unwrap_err();
        let (_, headers, body) = json_of(resp).await;
        assert_eq!(headers[header::WWW_AUTHENTICATE], REALM_CHALLENGE);
        assert_eq!(body["errors"][0]["message"], AUTH_REQUIRED);
    }

    #[tokio::test]
    async fn invalid_credentials_answer_bad_credentials_in_each_envelope() {
        for path in [
            "/artifactory/api/system/ping",
            "/artifactory/libs/a.jar",
            "/access/api/v1/tokens",
            "/xray/api/v1/watches",
        ] {
            let resp =
                principal_for(AuthOutcome::InvalidCredential, &Method::GET, path).unwrap_err();
            let (status, headers, body) = json_of(resp).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
            assert_eq!(headers[header::WWW_AUTHENTICATE], REALM_CHALLENGE);
            let msg = if path.starts_with("/xray") {
                body["error"].clone()
            } else {
                body["errors"][0]["message"].clone()
            };
            assert_eq!(msg, BAD_CREDENTIALS, "{path}");
        }
    }

    #[test]
    fn rejected_credential_reaches_only_the_token_endpoint() {
        let p = principal_for(
            AuthOutcome::InvalidCredential,
            &Method::POST,
            "/artifactory/api/security/token",
        )
        .unwrap();
        assert!(p.user().is_none());
        for (m, path) in [
            (Method::GET, "/artifactory/api/security/token"),
            (Method::POST, "/artifactory/api/security/users/x"),
        ] {
            assert!(principal_for(AuthOutcome::InvalidCredential, &m, path).is_err());
        }
    }

    #[tokio::test]
    async fn overload_and_rate_limit_are_retryable() {
        let resp =
            principal_for(AuthOutcome::Overloaded, &Method::GET, "/artifactory/x").unwrap_err();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(resp.headers()[header::RETRY_AFTER], "1");
        let resp =
            principal_for(AuthOutcome::RateLimited(7), &Method::GET, "/artifactory/x").unwrap_err();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(resp.headers()[header::RETRY_AFTER], "7");
    }

    #[test]
    fn resolved_and_anonymous_principals() {
        let p = principal_for(
            AuthOutcome::Resolved(user(false)),
            &Method::PUT,
            "/artifactory/api/repositories/x",
        )
        .unwrap();
        assert_eq!(p.username(), "u1");
        let p = principal_for(
            AuthOutcome::NoCredential,
            &Method::GET,
            "/artifactory/r/a.txt",
        )
        .unwrap();
        assert!(p.user().is_none());
        assert_eq!(p.username(), "anonymous");
    }

    async fn whoami(CompatUser(u): CompatUser) -> String {
        u.username
    }

    async fn admin_only(CompatAdmin(u): CompatAdmin) -> String {
        u.username
    }

    async fn call(principal: Option<CompatPrincipal>, path: &str) -> (StatusCode, Vec<u8>) {
        let app: Router = Router::new()
            .route("/artifactory/whoami", get(whoami))
            .route("/artifactory/admin", get(admin_only));
        let mut req = HttpRequest::builder()
            .uri(path)
            .body(Body::empty())
            .unwrap();
        if let Some(p) = principal {
            req.extensions_mut().insert(p);
        }
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, body.to_vec())
    }

    #[tokio::test]
    async fn extractors_gate_on_principal() {
        let (s, b) = call(
            Some(CompatPrincipal::User(user(false))),
            "/artifactory/whoami",
        )
        .await;
        assert_eq!((s, b.as_slice()), (StatusCode::OK, b"u1".as_slice()));
        let (s, _) = call(Some(CompatPrincipal::Anonymous), "/artifactory/whoami").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        // Mounted outside the middleware: fail closed.
        let (s, _) = call(None, "/artifactory/whoami").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);

        let (s, b) = call(
            Some(CompatPrincipal::User(user(false))),
            "/artifactory/admin",
        )
        .await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        let body: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(body["errors"][0]["message"], ADMIN_REQUIRED);
        let (s, _) = call(
            Some(CompatPrincipal::User(user(true))),
            "/artifactory/admin",
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        // Token scope binds ahead of admin (#3901): a repository-restricted
        // admin-scope token is refused the instance-wide APIs.
        let (s, b) = call(
            Some(CompatPrincipal::User(restricted_admin())),
            "/artifactory/admin",
        )
        .await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        let body: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(body["errors"][0]["message"], SCOPED_TOKEN_REFUSED);
        let (s, _) = call(Some(CompatPrincipal::Anonymous), "/artifactory/admin").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
}
