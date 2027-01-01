//! Small singleton endpoints (plan task 3.13).
//!
//! - `GET /artifactory/api/admin/repositories/<r>/projectScopedConsumers`
//!   answers `{"consumers":[]}`: no repository is shared into a project
//!   until the access wave's project sharing is merged (REQ-LATER-MISC-019).
//! - `POST /artifactory/api/docker/<r>/v2/parentManifests` lists the manifest
//!   lists / OCI indexes of `<r>` that reference the manifest behind
//!   `<dockerRepository>:<tag>` (REQ-LATER-MISC-049).
//! - `POST /artifactory/api/nimmodel/<r>/auth/v3/keys/get-caller-info`
//!   forwards the NGC CLI's key check to `<remote url>/v3/keys/get-caller-info`;
//!   a refusal answers `401` naming that URL (REQ-LATER-MISC-055).
//! - OAuth login discovery (REQ-LATER-MISC-017, [`edge_routes`], outside the
//!   compat auth layer because `loginRequest` is anonymous): no provider is
//!   configured, so `loginRequest` lists none, `authorize` without parameters
//!   is a `400` and `loginResponse` without a code redirects to the login page.
//! - Global Packages Settings, disabled state (REQ-LATER-MISC-045, hook H16 in
//!   `compat/content/mod.rs`): while `packages.pypi_simple_json` is off a
//!   PyPI simple-index read is negotiated as HTML ([`pypi_simple_accept`]),
//!   and the page carries the `Simple Index` title ([`pypi_simple_title`]).
//! - `GET /artifactory/api/v1/uploads/config` (`{"supported":false}`, so
//!   `jf rt u` falls back to a single PUT, REQ-JF-CLI-LATER-009) is the access
//!   wave's `platform/api_reads.rs` since the R.2 merge.

use std::collections::{BTreeMap, HashMap};

use axum::{
    body::{to_bytes, Body, Bytes},
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::settings;
use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::oci_storage::{self, TagRow};

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/artifactory/api/admin/repositories/{repo}/projectScopedConsumers",
            get(project_scoped_consumers),
        )
        .route(
            "/artifactory/api/docker/{repo}/v2/parentManifests",
            post(parent_manifests),
        )
        .route(
            "/artifactory/api/nimmodel/{repo}/auth/v3/keys/get-caller-info",
            post(nim_caller_info),
        )
}

/// Routes that run outside the compat auth layer.
pub fn edge_routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/artifactory/api/oauth2/loginRequest",
            get(oauth_login_request),
        )
        .route("/artifactory/api/oauth2/authorize", get(oauth_authorize))
        .route(
            "/artifactory/api/oauth2/loginResponse",
            get(oauth_login_response),
        )
}

// ------------------------------------------------------------ repositories --

/// `(id, format, repo_type)` of the live repository `key`.
async fn repo_row(state: &SharedState, key: &str) -> Option<(Uuid, String, String)> {
    arsenal_store::query_as(
        "SELECT id, format::text, repo_type::text FROM repositories \
         WHERE key = $1 AND key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

fn not_found() -> Response {
    ArtifactoryError::not_found("Not Found").into_response()
}

async fn project_scoped_consumers(
    State(state): State<SharedState>,
    _admin: CompatAdmin,
    Path(key): Path<String>,
) -> Response {
    match repo_row(&state, &key).await {
        Some(_) => Json(json!({ "consumers": [] })).into_response(),
        None => ArtifactoryError::bad_request(format!("Repository {key} does not exist"))
            .into_response(),
    }
}

// --------------------------------------------------------- parent manifests --

pub const BLANK_PARENT_REQUEST: &str = "Invalid request: dockerRepo or tag is blank.";

/// The `(dockerRepository, tag)` of a parentManifests body, both non-blank.
pub fn parent_request(body: &[u8]) -> Option<(String, String)> {
    let doc: Value = serde_json::from_slice(body).ok()?;
    let field = |k: &str| {
        doc.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some((field("dockerRepository")?, field("tag")?))
}

/// Whether `tag` is a real tag (not a by-digest reference row).
fn named_tag(tag: &str) -> bool {
    !tag.contains(':')
}

/// The manifest lists among `rows` whose children (by index digest) include
/// `target`, one entry per `(image, index digest)` with its tags.
pub fn parent_lists(
    rows: &[TagRow],
    children: &HashMap<String, Vec<String>>,
    target: &str,
) -> Vec<Value> {
    let mut found: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for row in rows {
        if !oci_storage::is_index_type(&row.content_type)
            || !children
                .get(&row.digest)
                .is_some_and(|c| c.iter().any(|d| d == target))
        {
            continue;
        }
        let tags = found
            .entry((row.name.clone(), row.digest.clone()))
            .or_default();
        if named_tag(&row.tag) {
            tags.push(row.tag.clone());
        }
    }
    found
        .into_iter()
        .map(|((name, digest), tags)| {
            json!({ "dockerRepository": name, "digest": digest, "tags": tags })
        })
        .collect()
}

fn text(status: StatusCode, body: &'static str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn parent_manifests(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(key): Path<String>,
    body: Bytes,
) -> Response {
    let id = match repo_row(&state, &key).await {
        Some((id, format, _)) if oci_storage::is_container_format(&format) => id,
        _ => return not_found(),
    };
    // A repository the caller cannot read answers like an unknown one.
    if !readable(&state, &user, id).await {
        return not_found();
    }
    let Some((image, tag)) = parent_request(&body) else {
        return text(StatusCode::BAD_REQUEST, BLANK_PARENT_REQUEST);
    };
    let rows = oci_storage::tags(&state, id, "").await;
    let Some(target) = rows
        .iter()
        .find(|r| r.name == image && r.tag == tag)
        .map(|r| r.digest.clone())
    else {
        return Json(json!({ "parentManifestLists": [] })).into_response();
    };
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    for row in rows
        .iter()
        .filter(|r| oci_storage::is_index_type(&r.content_type))
    {
        if !children.contains_key(&row.digest) {
            let c = oci_storage::index_children(&state, id, &row.digest).await;
            children.insert(row.digest.clone(), c);
        }
    }
    Json(json!({ "parentManifestLists": parent_lists(&rows, &children, &target) })).into_response()
}

/// Whether `user` may read repository `id`: the native read predicate
/// (visibility, token list, `read` grant). A lookup error reads as no.
async fn readable(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    id: Uuid,
) -> bool {
    use crate::models::repository::RepositoryVisibility;
    let visibility: Option<RepositoryVisibility> =
        arsenal_store::query_scalar("SELECT visibility FROM repositories WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let Some(visibility) = visibility else {
        return false;
    };
    crate::compat::auth::readable_repo_ids(state, Some(user), &[(id, visibility)])
        .await
        .is_ok_and(|ids| ids.contains(&id))
}

// ------------------------------------------------------- NGC caller info --

/// The upstream caller-info URL of a nimmodel remote whose URL is `remote`.
pub fn caller_info_url(remote: &str) -> String {
    format!("{}/v3/keys/get-caller-info", remote.trim_end_matches('/'))
}

/// Largest caller-info document passed through.
const CALLER_INFO_CAP: usize = 1024 * 1024;

pub fn caller_info_refusal(url: &str) -> String {
    format!("Failed to retrieve callerInfo from remote server {url}.")
}

async fn nim_caller_info(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(key): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let row: Option<(Uuid, Option<String>)> = arsenal_store::query_as(
        "SELECT r.id, r.upstream_url FROM repositories r \
         JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = $1 AND r.repo_type::text = 'remote' AND c.package_type = 'nimmodel'",
    )
    .bind(&key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some((id, Some(upstream))) = row else {
        return not_found();
    };
    if !readable(&state, &user, id).await {
        return not_found();
    }
    let url = caller_info_url(&upstream);
    let refused = || ArtifactoryError::unauthorized(caller_info_refusal(&url)).into_response();
    if body.is_empty() {
        return refused();
    }
    let content_type =
        headers
            .get(header::CONTENT_TYPE)
            .cloned()
            .unwrap_or(HeaderValue::from_static(
                "application/x-www-form-urlencoded",
            ));
    let sent = crate::services::http_client::proxy_client()
        .post(&url)
        .header(header::CONTENT_TYPE, content_type)
        .body(body)
        .send()
        .await;
    let Ok(resp) = sent else {
        return refused();
    };
    if !resp.status().is_success() {
        return refused();
    }
    let ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .cloned()
        .unwrap_or(HeaderValue::from_static("application/json"));
    match crate::services::http_client::read_body_capped(resp, CALLER_INFO_CAP).await {
        Ok(b) if !b.is_empty() => (StatusCode::OK, [(header::CONTENT_TYPE, ct)], b).into_response(),
        _ => refused(),
    }
}

// ------------------------------------------------------------------ OAuth --

/// Where `loginResponse` without an authorization code sends the browser.
pub const OAUTH_LOGIN_PAGE: &str = "/ui/login/";

/// Anonymous (REQ-LATER-MISC-017); the list is the access wave's
/// (REQ-ACCESS-079), which replaced the empty one at the R.2 merge.
async fn oauth_login_request(
    State(state): State<SharedState>,
    base_url: crate::api::handlers::sso::OidcBaseUrl,
) -> Response {
    match crate::compat::access::password_settings::providers(&state, base_url.as_str()).await {
        Ok(list) => Json(list).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn oauth_authorize(Query(q): Query<HashMap<String, String>>) -> Response {
    // No provider is configured, so no `provider` can name one.
    let message = if q.is_empty() {
        "Missing required parameters"
    } else {
        "Unknown OAuth provider"
    };
    ArtifactoryError::bad_request(message).into_response()
}

async fn oauth_login_response() -> Response {
    (
        StatusCode::TEMPORARY_REDIRECT,
        [(header::LOCATION, OAUTH_LOGIN_PAGE)],
    )
        .into_response()
}

// ------------------------------------------------------ packages settings --

pub const PYPI_SIMPLE_JSON: &str = "application/vnd.pypi.simple.v1+json";

/// Whether `rest` (below `/api/pypi/<key>/`) is a simple-index page.
fn simple_index(rest: &str) -> bool {
    matches!(
        crate::compat::pypi::classify_read(rest),
        Some(crate::compat::pypi::ApiRead::Index { .. })
    )
}

/// Pure half of [`pypi_simple_accept`]: drop the JSON simple media type when
/// the switch is off. Returns whether the header changed.
pub fn html_only_accept(json_enabled: bool, rest: &str, headers: &mut HeaderMap) -> bool {
    let asks_json = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains(PYPI_SIMPLE_JSON));
    if json_enabled || !asks_json || !simple_index(rest) {
        return false;
    }
    headers.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
    true
}

/// Hook H16 (before the native forward): a simple-index read asking for
/// PEP 691 JSON gets HTML while `packages.pypi_simple_json` is off.
pub async fn pypi_simple_accept(state: &SharedState, rest: &str, headers: &mut HeaderMap) {
    let asks_json = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains(PYPI_SIMPLE_JSON));
    if asks_json && simple_index(rest) {
        let enabled = settings::flag(&state.db, settings::PACKAGES_PYPI_SIMPLE_JSON).await;
        html_only_accept(enabled, rest, headers);
    }
}

/// Give an HTML page without a `<title>` the Artifactory `Simple Index` one.
pub fn with_simple_title(html: &str) -> Option<String> {
    if html.contains("<title>") {
        return None;
    }
    const TITLE: &str = "<title>Simple Index</title>";
    Some(match html.find("<head>") {
        Some(at) => {
            let at = at + "<head>".len();
            format!("{}\n{TITLE}{}", &html[..at], &html[at..])
        }
        None => format!("<html><head>{TITLE}</head></html>\n{html}").replacen("</html>\n", "", 1),
    })
}

/// Largest index page [`pypi_simple_title`] rewrites.
const PAGE_CAP: usize = 64 * 1024 * 1024;

/// Hook H16 (after the read is finished): an HTML simple-index page carries
/// the `Simple Index` title as on the original.
pub async fn pypi_simple_title(rest: &str, response: Response) -> Response {
    let html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/html"));
    if response.status() != StatusCode::OK || !html || !simple_index(rest) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    // STREAMING-EXEMPT: HTML index page, capped at PAGE_CAP
    #[allow(clippy::disallowed_methods)]
    let Ok(bytes) = to_bytes(body, PAGE_CAP).await
    else {
        return ArtifactoryError::new(
            StatusCode::BAD_GATEWAY,
            "Simple index page could not be read",
        )
        .into_response();
    };
    match with_simple_title(&String::from_utf8_lossy(&bytes)) {
        Some(page) => {
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::ETAG);
            Response::from_parts(parts, Body::from(page))
        }
        None => Response::from_parts(parts, Body::from(bytes)),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    /// parentManifests answers a caller who cannot read the repository
    /// exactly like an unknown repository; an admin gets the answer.
    #[tokio::test]
    async fn parent_manifests_needs_read_on_the_repository() {
        use crate::api::middleware::auth::AuthExtension;
        use crate::models::access_scope::AccessScope;
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let key = format!("pm-{}", Uuid::new_v4());
        let repo: Uuid = arsenal_store::query_scalar(
            "INSERT INTO repositories (key, name, format, repo_type, storage_path, visibility) \
             VALUES ($1, $1, 'docker', 'local', '/tmp/pm-test', 'private') RETURNING id",
        )
        .bind(&key)
        .fetch_one(&db)
        .await
        .unwrap();
        let state = crate::compat::tests::test_state_with_pool(db.clone());
        let body = Bytes::from_static(br#"{"dockerRepository":"img","tag":"1"}"#);
        let outsider = AuthExtension {
            user_id: Uuid::new_v4(),
            username: "outsider".into(),
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        };
        let admin = AuthExtension {
            is_admin: true,
            ..outsider.clone()
        };
        let call = |u: AuthExtension| {
            parent_manifests(
                State(state.clone()),
                CompatUser(u),
                Path(key.clone()),
                body.clone(),
            )
        };
        assert_eq!(call(outsider).await.status(), StatusCode::NOT_FOUND);
        assert_ne!(call(admin).await.status(), StatusCode::NOT_FOUND);
        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(repo)
            .execute(&db)
            .await
            .unwrap();
    }

    fn row(name: &str, tag: &str, digest: &str, ct: &str) -> TagRow {
        TagRow {
            name: name.into(),
            tag: tag.into(),
            digest: digest.into(),
            content_type: ct.into(),
            updated: chrono::Utc::now(),
        }
    }

    const MAN: &str = "application/vnd.oci.image.manifest.v1+json";
    const IDX: &str = "application/vnd.oci.image.index.v1+json";

    #[test]
    fn parent_request_needs_both_fields() {
        assert_eq!(
            parent_request(br#"{"dockerRepository":"a","tag":"t"}"#),
            Some(("a".into(), "t".into()))
        );
        assert_eq!(parent_request(br#"{"dockerRepository":"a"}"#), None);
        assert_eq!(parent_request(br#"{"tag":"t"}"#), None);
        assert_eq!(
            parent_request(br#"{"dockerRepository":" ","tag":"t"}"#),
            None
        );
        assert_eq!(parent_request(b"not json"), None);
        assert_eq!(parent_request(b""), None);
    }

    #[test]
    fn parent_lists_name_every_index_above_the_target() {
        let rows = vec![
            row("img", "child", "sha256:c", MAN),
            row("img", "multi", "sha256:i", IDX),
            row("img", "multi2", "sha256:i", IDX),
            row("img", "sha256:i", "sha256:i", IDX),
            row("other", "list", "sha256:j", IDX),
            row("img", "unrelated", "sha256:k", IDX),
        ];
        let mut children = HashMap::new();
        children.insert("sha256:i".to_string(), vec!["sha256:c".to_string()]);
        children.insert("sha256:j".to_string(), vec!["sha256:c".to_string()]);
        children.insert("sha256:k".to_string(), vec!["sha256:z".to_string()]);
        let got = parent_lists(&rows, &children, "sha256:c");
        assert_eq!(
            got,
            vec![
                json!({"dockerRepository":"img","digest":"sha256:i","tags":["multi","multi2"]}),
                json!({"dockerRepository":"other","digest":"sha256:j","tags":["list"]}),
            ]
        );
        assert!(parent_lists(&rows, &children, "sha256:i").is_empty());
    }

    #[test]
    fn caller_info_texts() {
        let url = caller_info_url("https://api.ngc.nvidia.com/");
        assert_eq!(url, "https://api.ngc.nvidia.com/v3/keys/get-caller-info");
        assert_eq!(
            caller_info_refusal(&url),
            "Failed to retrieve callerInfo from remote server https://api.ngc.nvidia.com/v3/keys/get-caller-info."
        );
    }

    #[test]
    fn oauth_login_page_is_local() {
        assert!(OAUTH_LOGIN_PAGE.starts_with('/'));
    }

    fn accept(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::ACCEPT, HeaderValue::from_str(v).unwrap());
        h
    }

    #[test]
    fn json_simple_is_negotiated_away_while_disabled() {
        let mut h = accept(PYPI_SIMPLE_JSON);
        assert!(html_only_accept(false, "simple/six/", &mut h));
        assert_eq!(h[header::ACCEPT], "text/html");
        let mut h = accept(PYPI_SIMPLE_JSON);
        assert!(!html_only_accept(true, "simple/six/", &mut h));
        assert_eq!(h[header::ACCEPT], PYPI_SIMPLE_JSON);
        let mut h = accept(PYPI_SIMPLE_JSON);
        assert!(!html_only_accept(false, "pypi/six/json", &mut h));
        let mut h = accept("text/html");
        assert!(!html_only_accept(false, "simple/", &mut h));
    }

    #[test]
    fn simple_title_is_added_only_when_missing() {
        let page = "<!DOCTYPE html>\n<html>\n<head>\n<meta x/>\n</head>\n<body></body></html>";
        let out = with_simple_title(page).unwrap();
        assert!(out.contains("<head>\n<title>Simple Index</title>\n<meta x/>"));
        assert!(
            with_simple_title("<html><head><title>Links for x</title></head></html>").is_none()
        );
        let bare = with_simple_title("<a href=\"x\">x</a>").unwrap();
        assert!(bare.contains("<title>Simple Index</title>"));
        assert!(bare.contains("<a href=\"x\">x</a>"));
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)] // test: tiny bounded bodies
    async fn title_hook_leaves_other_reads_alone() {
        let r = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html")],
            "<p/>",
        )
            .into_response();
        let out = pypi_simple_title("p/1.0/p-1.0.tar.gz", r).await;
        let b = to_bytes(out.into_body(), 1024).await.unwrap();
        assert_eq!(&b[..], b"<p/>");
        let r = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html")],
            "<p/>",
        )
            .into_response();
        let out = pypi_simple_title("simple/p/", r).await;
        let b = to_bytes(out.into_body(), 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&b).contains("<title>Simple Index</title>"));
    }
}
