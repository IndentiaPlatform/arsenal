//! npm registry endpoints Artifactory serves that the fork's npm handler
//! does not (REQ-NPM-030/031/032/034/035):
//!
//! - legacy login `PUT <key>/-/user/org.couchdb.user:<u>` (`npm login
//!   --auth-type=legacy`, `npm adduser`): the body's credentials are
//!   verified like a Basic login and answered with a bearer token minted by
//!   the access-token core;
//! - `GET /artifactory/api/npm/auth`: the caller's `.npmrc` `_auth` line;
//! - `GET <key>/-/v1/search` on a repository with no upstream to ask, from
//!   the hosted packages (the native handler answers `501` there);
//! - `POST /artifactory/api/npm/<key>/reindex`: Artifactory's metadata
//!   recalculation. The fork builds packuments from the database on every
//!   read, so there is nothing to recalculate; the call is acknowledged.
//!
//! Every other npm request is forwarded to the native handler untouched.

use std::collections::BTreeMap;

use axum::{
    extract::{FromRequest, Request},
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use base64::Engine;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::api::middleware::auth::{
    extract_token, try_resolve_auth_outcome, AuthExtension, AuthOutcome, ExtractedToken,
};
use crate::api::SharedState;
use crate::models::repository::RepositoryVisibility;
use uuid::Uuid;

use super::access_tokens::{is_password_caller, mint, Applied, Caller, MintRequest};
use super::auth::{unauthorized, CompatAuthState, AUTH_REQUIRED, BAD_CREDENTIALS};
use super::error::ArtifactoryError;

/// Largest page `-/v1/search` returns (the public registry's cap).
pub const MAX_SEARCH_SIZE: usize = 250;
/// Page size when the client sends none.
pub const DEFAULT_SEARCH_SIZE: usize = 20;
/// Prefix of the legacy login document id.
const COUCHDB_USER: &str = "org.couchdb.user:";

/// An npm request this module answers itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// `GET /artifactory/api/npm/auth`.
    Auth,
    /// `PUT <key>/-/user/org.couchdb.user:<name>` (name still encoded).
    Login(String),
    /// `GET <key>/-/v1/search`.
    Search,
    /// `POST /artifactory/api/npm/<key>/reindex`.
    Reindex,
}

/// Classify `/artifactory/api/npm/<key>/<rest>`.
pub fn classify(method: &Method, key: &str, rest: &str) -> Option<Endpoint> {
    let rest = rest.trim_end_matches('/');
    match (method, key, rest) {
        (&Method::GET, "auth", "") => Some(Endpoint::Auth),
        (&Method::POST, _, "reindex") => Some(Endpoint::Reindex),
        (&Method::GET, _, "-/v1/search") => Some(Endpoint::Search),
        (&Method::PUT, _, r) => r
            .strip_prefix("-/user/")
            .and_then(|u| {
                u.strip_prefix(COUCHDB_USER)
                    .or_else(|| u.strip_prefix("org.couchdb.user%3A"))
                    .or_else(|| u.strip_prefix("org.couchdb.user%3a"))
            })
            .filter(|u| !u.is_empty() && !u.contains('/'))
            .map(|u| Endpoint::Login(u.to_string())),
        _ => None,
    }
}

/// Serve an endpoint. `native` answers the forwarded probe of [`search`].
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    request: Request,
    key: &str,
    endpoint: Endpoint,
    forwarded: impl FnOnce(Request) -> Result<Request, Response>,
) -> Response {
    match endpoint {
        Endpoint::Auth => npm_auth(auth, request).await,
        Endpoint::Login(user) => login(state, auth, request, &user).await,
        Endpoint::Reindex => reindex(state, auth, request, key, "npm", super::npm::is_npm).await,
        Endpoint::Search => search(state, auth, native, request, key, forwarded).await,
    }
}

fn path_of(request: &Request) -> String {
    request.uri().path().to_string()
}

fn text_plain(status: StatusCode, body: String) -> Response {
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        body,
    )
        .into_response()
}

/// The answer to a credential that did not resolve to a user.
pub(crate) fn refusal(path: &str, outcome: AuthOutcome) -> Response {
    match outcome {
        AuthOutcome::Resolved(_) => unreachable!("refusal of a resolved credential"),
        AuthOutcome::NoCredential => unauthorized(path, AUTH_REQUIRED),
        AuthOutcome::InvalidCredential => unauthorized(path, BAD_CREDENTIALS),
        AuthOutcome::Overloaded => ArtifactoryError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Authentication service is at capacity, retry shortly",
        )
        .into_response(),
        AuthOutcome::RateLimited(secs) => {
            let mut resp = ArtifactoryError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many authentication attempts, retry later",
            )
            .into_response();
            resp.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(secs));
            resp
        }
    }
}

// ------------------------------------------------------------- api/npm/auth

/// The `_auth` value for the presented credential: a Basic credential is
/// returned as sent (it was just verified), a token as `<user>:<token>`,
/// which the fork accepts as Basic too.
pub(crate) fn auth_value(extracted: &ExtractedToken<'_>, username: &str) -> Option<String> {
    match extracted {
        ExtractedToken::Basic(b64) => Some(b64.trim().to_string()),
        ExtractedToken::Bearer(t) | ExtractedToken::ApiKey(t) => {
            Some(base64::engine::general_purpose::STANDARD.encode(format!("{username}:{t}")))
        }
        ExtractedToken::None | ExtractedToken::Invalid => None,
    }
}

/// The `.npmrc` lines Artifactory answers `api/npm/auth` with.
pub fn npmrc_body(auth: &str, _email: &str) -> String {
    crate::compat::later::format_ops::npm_auth_fragment(auth) // H20
}

async fn npm_auth(auth: &CompatAuthState, request: Request) -> Response {
    let path = path_of(&request);
    let extracted = extract_token(&request);
    let outcome = try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await;
    let AuthOutcome::Resolved(user) = outcome else {
        return refusal(&path, outcome);
    };
    match auth_value(&extracted, &user.username) {
        Some(v) => text_plain(StatusCode::OK, npmrc_body(&v, &user.email)),
        None => unauthorized(&path, AUTH_REQUIRED),
    }
}

// -------------------------------------------------------------- legacy login

/// The credentials of a legacy login document. The name falls back to the
/// URL's `org.couchdb.user:<name>`; a document naming someone else is
/// refused (`None`).
pub fn login_credentials(doc: &Value, url_user: &str) -> Option<(String, String)> {
    let url_user = urlencoding::decode(url_user)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| url_user.to_string());
    let name = doc
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&url_user)
        .to_string();
    let password = doc.get("password").and_then(Value::as_str)?.to_string();
    (name == url_user && !name.is_empty() && !password.is_empty()).then_some((name, password))
}

/// The CouchDB-style answer npm reads the token from.
pub fn login_body(name: &str, token: &str) -> Value {
    json!({
        "ok": true,
        "id": format!("{COUCHDB_USER}{name}"),
        "rev": "_we_dont_use_revs_any_more",
        "token": token,
    })
}

async fn login(
    state: &SharedState,
    auth: &CompatAuthState,
    request: Request,
    url_user: &str,
) -> Response {
    let path = path_of(&request);
    let Ok(Json(doc)) = Json::<Value>::from_request(request, state).await else {
        return ArtifactoryError::bad_request("Expected a JSON login document").into_response();
    };
    let Some((name, password)) = login_credentials(&doc, url_user) else {
        return unauthorized(&path, BAD_CREDENTIALS);
    };
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{name}:{password}"));
    let outcome =
        try_resolve_auth_outcome(&auth.auth_service, ExtractedToken::Basic(&basic), true).await;
    let AuthOutcome::Resolved(user) = outcome else {
        return refusal(&path, outcome);
    };
    match mint_login_token(state, &user, password).await {
        Ok(token) => (StatusCode::CREATED, Json(login_body(&name, &token))).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn mint_login_token(
    state: &SharedState,
    user: &AuthExtension,
    password: String,
) -> Result<String, ArtifactoryError> {
    let req = MintRequest {
        username: None,
        applied: Applied::User,
        scope: "applied-permissions/user".to_string(),
        expires_in: None,
        refreshable: false,
        reference: false,
        force_revocable: false,
        description: Some("npm login".to_string()),
        audience: None,
    };
    let caller = Caller {
        ext: user,
        password_equivalent: is_password_caller(user),
        secret: Some(password),
    };
    Ok(mint(state, &caller, &req).await?.pair.access_token)
}

// ------------------------------------------------------------------ reindex

/// `POST /artifactory/api/<format>/<key>/reindex` (REQ-NPM-*, REQ-PYPI-027):
/// admin only; `200 text/plain` for a repository of the format `is_format`
/// accepts. The fork builds its indexes from the database on every read, so
/// there is nothing to recalculate.
pub async fn reindex(
    state: &SharedState,
    auth: &CompatAuthState,
    request: Request,
    key: &str,
    format_name: &str,
    is_format: fn(&str) -> bool,
) -> Response {
    let path = path_of(&request);
    let outcome = try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await;
    let AuthOutcome::Resolved(user) = outcome else {
        return refusal(&path, outcome);
    };
    if let Some(message) = super::auth::unscoped_admin_refusal(&user) {
        return ArtifactoryError::forbidden(message).into_response();
    }
    let key = urlencoding::decode(key)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| key.to_string());
    let format: Option<String> =
        arsenal_store::query_scalar("SELECT format::text FROM repositories WHERE key = $1")
            .bind(&key)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    match format {
        Some(f) if is_format(&f) => text_plain(
            StatusCode::OK,
            format!("Recalculating index for {format_name} repository {key} scheduled to run"),
        ),
        Some(_) => ArtifactoryError::bad_request(format!(
            "Repository {key} is not a {format_name} repository"
        ))
        .into_response(),
        None => ArtifactoryError::not_found(format!("Repository {key} not found")).into_response(),
    }
}

// ------------------------------------------------------------------- search

/// The `text`, `size` and `from` of a search query string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub size: usize,
    pub from: usize,
}

pub fn parse_search_query(query: Option<&str>) -> SearchQuery {
    let mut q = SearchQuery {
        text: String::new(),
        size: DEFAULT_SEARCH_SIZE,
        from: 0,
    };
    for pair in query.unwrap_or_default().split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = urlencoding::decode(&v.replace('+', " "))
            .map(|s| s.into_owned())
            .unwrap_or_default();
        match k {
            "text" => q.text = v.trim().to_string(),
            "size" => {
                q.size = v
                    .parse()
                    .unwrap_or(DEFAULT_SEARCH_SIZE)
                    .clamp(1, MAX_SEARCH_SIZE)
            }
            "from" => q.from = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    q
}

/// One hosted version row: name, version, description, publish time.
pub type VersionRow = (String, Option<String>, Option<String>, DateTime<Utc>);

/// Group version rows per package and keep the highest version (stable
/// SemVer first, as `dist-tags.latest` does), ordered by name.
pub fn latest_per_package(rows: Vec<VersionRow>) -> Vec<VersionRow> {
    let mut best: BTreeMap<String, VersionRow> = BTreeMap::new();
    for row in rows {
        let Some(version) = row.1.as_deref() else {
            continue;
        };
        let rank = version_rank(version);
        let replace = match best.get(&row.0) {
            None => true,
            Some(cur) => rank > version_rank(cur.1.as_deref().unwrap_or_default()),
        };
        if replace {
            best.insert(row.0.clone(), row);
        }
    }
    best.into_values().collect()
}

/// Ordering key of a version: valid stable > valid prerelease > unparsable.
fn version_rank(v: &str) -> (u8, Option<semver::Version>) {
    match semver::Version::parse(v) {
        Ok(s) if s.pre.is_empty() => (2, Some(s)),
        Ok(s) => (1, Some(s)),
        Err(_) => (0, None),
    }
}

/// The `-/v1/search` document for one page of packages.
pub fn search_body(packages: &[VersionRow], q: &SearchQuery) -> Value {
    let objects: Vec<Value> = packages
        .iter()
        .skip(q.from)
        .take(q.size)
        .map(|(name, version, description, date)| {
            json!({
                "package": {
                    "name": name,
                    "version": version,
                    "description": description.clone().unwrap_or_default(),
                    "keywords": [],
                    "date": date.to_rfc3339(),
                    "links": {},
                    "publisher": {},
                    "maintainers": [],
                },
                "score": {
                    "final": 1.0,
                    "detail": {"quality": 1.0, "popularity": 1.0, "maintenance": 1.0},
                },
                "searchScore": 1.0,
            })
        })
        .collect();
    json!({
        "objects": objects,
        "total": packages.len(),
        "time": Utc::now().to_rfc2822(),
    })
}

/// `%`, `_` and `\` escaped for an `ILIKE ... ESCAPE '\'` pattern.
pub fn like_pattern(text: &str) -> String {
    let mut out = String::from("%");
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// The repositories a search over `key` reads: the repository itself (the
/// native route already authorized the caller for it) and the virtual
/// members in `visible`, the subset of `members` the caller may read
/// (R13: a member the caller cannot read contributes nothing).
pub fn search_scope(own: Uuid, members: &[Uuid], visible: &[Uuid]) -> Vec<Uuid> {
    let mut out = vec![own];
    out.extend(
        members
            .iter()
            .filter(|m| **m != own && visible.contains(m))
            .copied(),
    );
    out
}

/// The search caller: `None` for an anonymous caller (public members only);
/// any other unresolved credential is refused (the native route already
/// answered such a request, so this is defence).
fn search_caller(outcome: AuthOutcome, path: &str) -> Result<Option<AuthExtension>, Response> {
    match outcome {
        AuthOutcome::Resolved(user) => Ok(Some(user)),
        AuthOutcome::NoCredential => Ok(None),
        other => Err(refusal(path, other)),
    }
}

/// A copy of the request's URI and headers, enough to re-read its credential
/// after the request itself was forwarded.
fn credential_probe(request: &Request) -> Request {
    let mut probe = Request::new(axum::body::Body::empty());
    *probe.uri_mut() = request.uri().clone();
    *probe.headers_mut() = request.headers().clone();
    probe
}

/// Search is forwarded first: the native route authenticates the caller and
/// answers a repository with an upstream. Only its `501` (nothing to forward
/// to) is replaced by a search over the hosted packages of the repository
/// and, for a virtual, of the members the caller may read.
async fn search(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    request: Request,
    key: &str,
    forwarded: impl FnOnce(Request) -> Result<Request, Response>,
) -> Response {
    let q = parse_search_query(request.uri().query());
    let creds = credential_probe(&request);
    let probe = match forwarded(request) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let response = match native.oneshot(probe).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    if response.status() != StatusCode::NOT_IMPLEMENTED {
        return response;
    }
    let key = urlencoding::decode(key)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| key.to_string());
    let outcome = match super::security::path_grants::recall(extract_token(&creds)) {
        Some(user) => AuthOutcome::Resolved(user),
        None => try_resolve_auth_outcome(&auth.auth_service, extract_token(&creds), true).await,
    };
    let caller = match search_caller(outcome, &path_of(&creds)) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match search_rows(state, &key, &q, caller.as_ref()).await {
        Ok(rows) => Json(search_body(&latest_per_package(rows), &q)).into_response(),
        Err(e) => {
            tracing::warn!(error = %e, repo = %key, "npm search query failed");
            ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "Search failed")
                .into_response()
        }
    }
}

/// The hosted package versions of `key` (and its readable members) matching
/// the query text.
async fn search_rows(
    state: &SharedState,
    key: &str,
    q: &SearchQuery,
    caller: Option<&AuthExtension>,
) -> crate::error::Result<Vec<VersionRow>> {
    let db_err = |e: arsenal_store::Error| crate::error::AppError::Database(e.to_string());
    let Some(own): Option<Uuid> =
        arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
            .bind(key)
            .fetch_optional(&state.db)
            .await
            .map_err(db_err)?
    else {
        return Ok(Vec::new());
    };
    let candidates: Vec<(Uuid, RepositoryVisibility)> = arsenal_store::query_as(
        "SELECT r.id, r.visibility FROM virtual_repo_members m \
         JOIN repositories r ON r.id = m.member_repo_id \
         WHERE m.virtual_repo_id = $1 ORDER BY m.priority",
    )
    .bind(own)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let members: Vec<Uuid> = candidates.iter().map(|(id, _)| *id).collect();
    // R15: the token restriction AND a read entitlement, never either alone.
    let visible = super::auth::readable_repo_ids(state, caller, &candidates).await?;
    let repos = search_scope(own, &members, &visible);
    arsenal_store::query_as(
        "SELECT a.name, a.version, am.metadata->'version_data'->>'description', a.created_at \
         FROM artifacts a LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = ANY($1) AND a.is_deleted = false \
           AND a.path LIKE '%.tgz' \
           AND (a.name ILIKE $2 ESCAPE '\\' \
                OR am.metadata->'version_data'->>'description' ILIKE $2 ESCAPE '\\')",
    )
    .bind(&repos)
    .bind(like_pattern(&q.text))
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_compat_npm_endpoints() {
        let c = |m: Method, k: &str, r: &str| classify(&m, k, r);
        assert_eq!(c(Method::GET, "auth", ""), Some(Endpoint::Auth));
        assert_eq!(c(Method::GET, "auth", "x"), None);
        assert_eq!(c(Method::POST, "r", "reindex"), Some(Endpoint::Reindex));
        assert_eq!(c(Method::GET, "r", "reindex"), None);
        assert_eq!(c(Method::GET, "r", "-/v1/search"), Some(Endpoint::Search));
        assert_eq!(
            c(Method::PUT, "r", "-/user/org.couchdb.user:alice"),
            Some(Endpoint::Login("alice".into()))
        );
        assert_eq!(
            c(Method::PUT, "r", "-/user/org.couchdb.user%3Aa%40b"),
            Some(Endpoint::Login("a%40b".into()))
        );
        assert_eq!(c(Method::PUT, "r", "-/user/org.couchdb.user:"), None);
        assert_eq!(c(Method::PUT, "r", "pkg"), None);
        assert_eq!(c(Method::GET, "r", "pkg"), None);
    }

    #[test]
    fn auth_value_echoes_basic_and_wraps_tokens() {
        assert_eq!(
            auth_value(&ExtractedToken::Basic("YTpi"), "a").as_deref(),
            Some("YTpi")
        );
        let b = auth_value(&ExtractedToken::Bearer("tok"), "alice").unwrap();
        let decoded = base64::engine::general_purpose::STANDARD.decode(b).unwrap();
        assert_eq!(decoded, b"alice:tok");
        assert!(auth_value(&ExtractedToken::ApiKey("k"), "a").is_some());
        assert!(auth_value(&ExtractedToken::None, "a").is_none());
        assert!(auth_value(&ExtractedToken::Invalid, "a").is_none());
    }

    #[test]
    fn npmrc_body_has_the_auth_line_first() {
        let b = npmrc_body("YTpi", "a@x");
        assert!(b.starts_with("_auth = YTpi\n"));
        assert!(!b.contains("always-auth"));
        assert!(!b.contains("email"));
    }

    #[test]
    fn login_credentials_need_a_matching_name_and_a_password() {
        let doc = json!({"name": "alice", "password": "pw"});
        assert_eq!(
            login_credentials(&doc, "alice"),
            Some(("alice".into(), "pw".into()))
        );
        assert_eq!(login_credentials(&doc, "bob"), None);
        assert_eq!(
            login_credentials(&json!({"password": "pw"}), "a%40b"),
            Some(("a@b".into(), "pw".into()))
        );
        assert_eq!(login_credentials(&json!({"name": "alice"}), "alice"), None);
        assert_eq!(
            login_credentials(&json!({"name": "alice", "password": ""}), "alice"),
            None
        );
    }

    #[test]
    fn login_body_carries_the_token() {
        let b = login_body("alice", "t");
        assert_eq!(b["token"], "t");
        assert_eq!(b["ok"], true);
        assert_eq!(b["id"], "org.couchdb.user:alice");
    }

    #[test]
    fn search_query_defaults_and_clamps() {
        assert_eq!(
            parse_search_query(None),
            SearchQuery {
                text: String::new(),
                size: DEFAULT_SEARCH_SIZE,
                from: 0
            }
        );
        let q = parse_search_query(Some("text=ep%20find+me&size=9999&from=3&x=1"));
        assert_eq!(q.text, "ep find me");
        assert_eq!(q.size, MAX_SEARCH_SIZE);
        assert_eq!(q.from, 3);
        assert_eq!(parse_search_query(Some("size=0")).size, 1);
        assert_eq!(
            parse_search_query(Some("size=abc")).size,
            DEFAULT_SEARCH_SIZE
        );
    }

    #[test]
    fn like_pattern_escapes_wildcards() {
        assert_eq!(like_pattern("a_b%c\\"), "%a\\_b\\%c\\\\%");
        assert_eq!(like_pattern(""), "%%");
    }

    fn row(n: &str, v: &str) -> VersionRow {
        (
            n.into(),
            Some(v.into()),
            Some(format!("{n} {v}")),
            Utc::now(),
        )
    }

    #[test]
    fn latest_prefers_highest_stable_version() {
        let rows = vec![
            row("b", "1.0.0"),
            row("a", "1.2.0"),
            row("a", "2.0.0-rc.1"),
            row("a", "1.10.0"),
            row("b", "junk"),
            ("c".into(), None, None, Utc::now()),
        ];
        let out = latest_per_package(rows);
        let got: Vec<(&str, &str)> = out
            .iter()
            .map(|r| (r.0.as_str(), r.1.as_deref().unwrap()))
            .collect();
        assert_eq!(got, vec![("a", "1.10.0"), ("b", "1.0.0")]);
        let only_pre = latest_per_package(vec![row("p", "1.0.0-a"), row("p", "0.9.0-b")]);
        assert_eq!(only_pre[0].1.as_deref(), Some("1.0.0-a"));
    }

    #[test]
    fn search_body_pages_and_counts() {
        let pkgs: Vec<VersionRow> = (0..5).map(|i| row(&format!("p{i}"), "1.0.0")).collect();
        let body = search_body(
            &pkgs,
            &SearchQuery {
                text: "p".into(),
                size: 2,
                from: 1,
            },
        );
        assert_eq!(body["total"], 5);
        let objs = body["objects"].as_array().unwrap();
        assert_eq!(objs.len(), 2);
        assert_eq!(objs[0]["package"]["name"], "p1");
        assert_eq!(objs[0]["package"]["version"], "1.0.0");
        assert_eq!(objs[0]["package"]["description"], "p1 1.0.0");
    }

    #[test]
    fn search_scope_drops_members_the_caller_cannot_read() {
        let (own, readable, hidden) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let scope = search_scope(own, &[readable, hidden], &[readable]);
        assert_eq!(scope, vec![own, readable]);
        assert!(!scope.contains(&hidden));
        // Nothing visible: only the repository the route authorized.
        assert_eq!(search_scope(own, &[readable, hidden], &[]), vec![own]);
        // A visible id that is not a member never widens the scope.
        assert_eq!(search_scope(own, &[], &[hidden]), vec![own]);
    }

    #[test]
    fn search_caller_follows_the_credential() {
        assert!(matches!(
            search_caller(AuthOutcome::NoCredential, "/p"),
            Ok(None)
        ));
        let refused = search_caller(AuthOutcome::InvalidCredential, "/p").unwrap_err();
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    }
}
