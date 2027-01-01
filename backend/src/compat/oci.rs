//! The Artifactory Docker auth handshake over the fork's OCI registry
//! (DEEP-FMT-042..045).
//!
//! The registry itself is the native one (`handlers::oci_v2`); this module
//! only reshapes what a container client sees of the handshake:
//!
//! - [`challenge_layer`]: a `/v2` (or `/artifactory/api/docker/...`) `401`
//!   names the Artifactory token realm
//!   `<base>/artifactory/api/docker/<key>/v2/token`, where `<key>` is the
//!   repository the challenged scope names (`null` without a scope), and the
//!   scope names the image inside that repository (`repository:<image>:pull`).
//!   Every registry response carries `Docker-Distribution-Api-Version`.
//! - [`token_request`]: `GET /artifactory/api/docker/<key>/v2/token` is the
//!   native `/v2/token` exchange. Artifactory clients send the registry host
//!   as `service`, which the native endpoint would refuse as a mismatch, so
//!   it is dropped (the native token is derived from the identity's
//!   permissions, never from `service` or `scope`).
//!
//! - [`catalog_target`] / [`finish_catalog`]: the per-repository catalog
//!   `GET /artifactory/api/docker/<key>/v2/_catalog` (REQ-OCI-010/029) is the
//!   native `/v2/_catalog` (same authentication and per-repository read
//!   filter) narrowed to the `<key>/` entries, with `<key>/` stripped and its
//!   own `n`/`last` paging.
//! - A registry request for a repository that is not a container repository
//!   answers `404 NAME_UNKNOWN` (REQ-OCI-002), as a missing one does; the
//!   native gate answers `400 UNSUPPORTED`.
//!
//! - Manifest and tag reads (REQ-OCI-023/025/028): a manifest `GET`/`HEAD`
//!   whose `Accept` does not list the stored media type answers `404
//!   MANIFEST_UNKNOWN` (no conversion), `tags/list` names the image without
//!   its key, and [`missing_blob_for_push`] lets the manifest push into a
//!   repository created through the Artifactory API refuse a manifest whose
//!   config or layers the repository does not hold.
//!
//! The native challenge is rewritten rather than produced here, so the
//! realm's base URL stays exactly the one the fork derived for the request.

use axum::{
    body::{to_bytes, Body},
    extract::Request,
    http::{header, HeaderName, HeaderValue, Method, StatusCode, Uri},
    middleware::Next,
    response::Response,
};
use serde::{Deserialize, Serialize};

/// Header every registry response carries (distribution spec, "API Version
/// Check"); Docker clients read it off the `/v2/` `401` too.
pub const API_VERSION_HEADER: &str = "Docker-Distribution-Api-Version";
const API_VERSION: &str = "registry/2.0";

/// The native token realm suffix the challenge is rebuilt around.
const NATIVE_REALM_SUFFIX: &str = "/v2/token";

/// Whether `path` is registry traffic: the native `/v2` surface or its
/// Artifactory alias.
fn is_registry_path(path: &str) -> bool {
    path == "/v2" || path.starts_with("/v2/") || path.starts_with("/artifactory/api/docker/")
}

/// Opt-in switch (`true`/`1`) that also serves the Artifactory registry
/// handshake on the bare `/v2` root, for clients that address the host as
/// the registry (`docker login <host>`), as Artifactory's repository-path
/// method does. Off by default: the native `/v2` surface (its challenge
/// realm, its `400`/`502` bodies, its refusal of a push into a virtual) is
/// then exactly upstream's, and only `/artifactory/api/docker/<key>/v2`
/// speaks Artifactory (MVP review finding 5).
pub const REGISTRY_ROOT_ENV: &str = "ARTIFACTORY_COMPAT_REGISTRY_ROOT";

/// Whether the bare `/v2` root speaks Artifactory ([`REGISTRY_ROOT_ENV`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegistryRoot(pub bool);

impl RegistryRoot {
    /// The switch as the process environment sets it.
    pub fn from_env() -> Self {
        Self::parse(std::env::var(REGISTRY_ROOT_ENV).ok().as_deref())
    }

    fn parse(value: Option<&str>) -> Self {
        Self(matches!(
            value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
            Some("true" | "1")
        ))
    }

    /// Whether the compat registry behaviour applies to `path`: always under
    /// the Artifactory alias, on the native `/v2` surface only when enabled.
    pub fn covers(self, path: &str) -> bool {
        path.starts_with("/artifactory/api/docker/") || (self.0 && is_registry_path(path))
    }
}

/// [`challenge_layer`] limited to the paths [`RegistryRoot::covers`]; every
/// other request (the native `/v2` by default) passes untouched.
pub async fn scoped_challenge_layer(
    axum::extract::State(root): axum::extract::State<RegistryRoot>,
    request: Request,
    next: Next,
) -> Response {
    if root.covers(request.uri().path()) {
        challenge_layer(request, next).await
    } else {
        next.run(request).await
    }
}

/// Response layer for the registry paths: the Artifactory realm on a Bearer
/// challenge and the API-version header. Other paths pass untouched.
pub async fn challenge_layer(request: Request, next: Next) -> Response {
    let path = request.uri().path().to_string();
    if !is_registry_path(&path) {
        return next.run(request).await;
    }
    let reads = matches!(*request.method(), Method::GET | Method::HEAD);
    let accept: Vec<String> = request
        .headers()
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_string))
        .collect();
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    if !headers.contains_key(API_VERSION_HEADER) {
        headers.insert(API_VERSION_HEADER, HeaderValue::from_static(API_VERSION));
    }
    if response.status() == StatusCode::UNAUTHORIZED {
        rewrite_challenges(response.headers_mut());
    }
    if response.status() == StatusCode::BAD_REQUEST {
        return not_a_container_repo(response).await;
    }
    if response.status() == StatusCode::BAD_GATEWAY {
        return upstream_credentials_refused(response, &path).await;
    }
    if reads && response.status() == StatusCode::OK {
        if is_manifest_path(&path) && !accepts_stored_type(&accept, &response) {
            return oci_json_error(
                parts_of(response),
                StatusCode::NOT_FOUND,
                "MANIFEST_UNKNOWN",
                "manifest unknown: the stored media type is not in the Accept header",
            );
        }
        if path.ends_with("/tags/list") {
            return tags_list_name(response).await;
        }
    }
    response
}

/// How the registry's `DENIED` message for a remote whose upstream (or its
/// token service) rejected the configured credentials starts.
const UPSTREAM_AUTH_MESSAGE: &str = "upstream registry authentication failed";

/// The message of a registry error body that reports rejected upstream
/// credentials, `None` for any other body.
fn upstream_auth_refusal(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let e = v.pointer("/errors/0")?;
    let message = e.get("message")?.as_str()?;
    (e.get("code")?.as_str()? == "DENIED" && message.starts_with(UPSTREAM_AUTH_MESSAGE))
        .then(|| message.to_string())
}

/// The OCI "unknown" code for what `path` addresses.
fn unknown_code(path: &str) -> &'static str {
    if is_manifest_path(path) {
        "MANIFEST_UNKNOWN"
    } else if path.contains("/blobs/") {
        "BLOB_UNKNOWN"
    } else {
        "NAME_UNKNOWN"
    }
}

/// REQ-PROXY-004: a remote whose upstream rejects its credentials fails the
/// pull with a client error, `404` as Artifactory answers, naming the
/// invalid credentials. The native registry reports the operator's
/// misconfiguration as `502 DENIED`; any other `502` passes unchanged.
async fn upstream_credentials_refused(response: Response, path: &str) -> Response {
    let (parts, body) = response.into_parts();
    let Some(bytes) = capped_body(body, ERROR_BODY_CAP).await else {
        return Response::from_parts(parts, Body::empty());
    };
    match upstream_auth_refusal(&bytes) {
        Some(message) => oci_json_error(
            parts,
            StatusCode::NOT_FOUND,
            unknown_code(path),
            &format!("invalid upstream credentials: {message}"),
        ),
        None => Response::from_parts(parts, Body::from(bytes)),
    }
}

/// Whether `path` addresses a manifest (`.../manifests/<ref>`).
fn is_manifest_path(path: &str) -> bool {
    path.rsplit_once("/manifests/")
        .is_some_and(|(_, reference)| !reference.is_empty() && !reference.contains('/'))
}

/// The media types an `Accept` header list names, parameters dropped.
fn accepted_types(accept: &[String]) -> Vec<String> {
    accept
        .iter()
        .flat_map(|v| v.split(','))
        .map(|t| {
            t.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|t| !t.is_empty())
        .collect()
}

/// REQ-OCI-025: a manifest is served only in its stored media type. With no
/// `Accept` (open question 2) or a wildcard, anything goes; otherwise the
/// stored type (the response's `Content-Type`) must be listed, since the
/// registry never converts between OCI and Docker schema 2.
fn accepts_stored_type(accept: &[String], response: &Response) -> bool {
    let types = accepted_types(accept);
    if types.is_empty() || types.iter().any(|t| t == "*/*" || t == "application/*") {
        return true;
    }
    let Some(stored) = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        })
    else {
        return true;
    };
    types.contains(&stored)
}

fn parts_of(response: Response) -> axum::http::response::Parts {
    response.into_parts().0
}

/// An OCI error body replacing a response, keeping its other headers.
fn oci_json_error(
    mut parts: axum::http::response::Parts,
    status: StatusCode,
    code: &str,
    message: &str,
) -> Response {
    let json = serde_json::json!({"errors": [{"code": code, "message": message}]}).to_string();
    parts.status = status;
    for h in [
        header::CONTENT_LENGTH,
        header::ETAG,
        HeaderName::from_static("docker-content-digest"),
    ] {
        parts.headers.remove(h);
    }
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    Response::from_parts(parts, Body::from(json))
}

/// Read a small registry body (error, catalog, tag page or a manifest the
/// promotion copies) into memory.
pub(crate) async fn capped_body(body: Body, cap: usize) -> Option<axum::body::Bytes> {
    // STREAMING-EXEMPT: registry error/catalog/tag-list/manifest bodies, capped by the caller
    #[allow(clippy::disallowed_methods)]
    to_bytes(body, cap).await.ok()
}

#[derive(Deserialize, Serialize)]
struct TagList {
    name: String,
    tags: Option<Vec<String>>,
}

/// REQ-OCI-028: `tags/list` names the image without the repository key (the
/// native listing names it `<key>/<image>`). Tags and `Link` pass unchanged.
async fn tags_list_name(response: Response) -> Response {
    let (mut parts, body) = response.into_parts();
    let Some(bytes) = capped_body(body, CATALOG_BODY_CAP).await else {
        return Response::from_parts(parts, Body::empty());
    };
    let Ok(mut list) = serde_json::from_slice::<TagList>(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    match list.name.split_once('/') {
        Some((_, image)) if !image.is_empty() => list.name = image.to_string(),
        _ => return Response::from_parts(parts, Body::from(bytes)),
    }
    let json = serde_json::to_string(&list).unwrap_or_default();
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(json))
}

/// REQ-OCI-023: the first config/layer digest of a pushed image manifest the
/// repository does not hold (`held`: digest -> size). Foreign
/// (non-distributable) layers, which live at their `urls`, are not required.
/// An index or an unparsable body has nothing to check here.
pub fn first_missing_blob<V>(
    body: &[u8],
    held: &std::collections::HashMap<String, V>,
) -> Option<String> {
    let manifest: serde_json::Value = serde_json::from_slice(body).ok()?;
    let layers = manifest
        .get("layers")
        .and_then(|l| l.as_array())
        .into_iter()
        .flatten();
    manifest
        .get("config")
        .into_iter()
        .chain(layers)
        .filter(|d| !is_foreign(d))
        .filter_map(|d| d.get("digest").and_then(|g| g.as_str()))
        .find(|digest| !held.contains_key(*digest))
        .map(str::to_string)
}

/// REQ-OCI-023 for a push into `repo_id`: the blob [`first_missing_blob`]
/// finds, but only for a repository created through the Artifactory API (it
/// has a `compat_repo_config` row). Repositories made through the native API
/// keep the native behaviour, which accepts a manifest ahead of its blobs.
pub async fn missing_blob_for_push<V>(
    db: &arsenal_store::StorePool,
    repo_id: uuid::Uuid,
    body: &[u8],
    held: &std::collections::HashMap<String, V>,
) -> Option<String> {
    let missing = first_missing_blob(body, held)?;
    super::repos::store::is_compat_repo(db, repo_id)
        .await
        .then_some(missing)
}

fn is_foreign(descriptor: &serde_json::Value) -> bool {
    let media_type = descriptor
        .get("mediaType")
        .and_then(|m| m.as_str())
        .unwrap_or_default();
    media_type.contains("foreign")
        || media_type.contains("nondistributable")
        || descriptor
            .get("urls")
            .and_then(|u| u.as_array())
            .is_some_and(|u| !u.is_empty())
}

/// The native format gate's message for a key whose repository is not served
/// by the registry (`oci_v2::validate_oci_repository_format`).
const NOT_OCI_MESSAGE: &str = "does not support the OCI Distribution API";

/// Error bodies are small; anything larger is not the format-gate refusal.
const ERROR_BODY_CAP: usize = 64 * 1024;

#[derive(Deserialize)]
struct OciErrors {
    errors: Vec<OciErrorEntry>,
}

#[derive(Deserialize)]
struct OciErrorEntry {
    code: String,
    #[serde(default)]
    message: String,
}

/// Whether an OCI error body is the native format-gate refusal.
fn is_not_oci_refusal(body: &[u8]) -> bool {
    serde_json::from_slice::<OciErrors>(body)
        .ok()
        .and_then(|e| e.errors.into_iter().next())
        .is_some_and(|e| e.code == "UNSUPPORTED" && e.message.contains(NOT_OCI_MESSAGE))
}

/// REQ-OCI-002: the format-gate `400 UNSUPPORTED` becomes the `404
/// NAME_UNKNOWN` a missing repository gets. Any other `400` passes unchanged.
async fn not_a_container_repo(response: Response) -> Response {
    let (parts, body) = response.into_parts();
    let Some(bytes) = capped_body(body, ERROR_BODY_CAP).await else {
        return Response::from_parts(parts, Body::empty());
    };
    if !is_not_oci_refusal(&bytes) {
        return Response::from_parts(parts, Body::from(bytes));
    }
    oci_json_error(
        parts,
        StatusCode::NOT_FOUND,
        "NAME_UNKNOWN",
        "repository name not known to registry",
    )
}

/// Default and maximum page sizes, as on the native catalog.
const CATALOG_DEFAULT_N: usize = 100;
const CATALOG_MAX_N: usize = 10_000;
/// Cap on the native catalog page read back (names only).
const CATALOG_BODY_CAP: usize = 16 * 1024 * 1024;

/// Whether the Docker API remainder after `<key>/` is the catalog.
pub fn is_catalog_path(rest: &str) -> bool {
    rest.trim_end_matches('/') == "v2/_catalog"
}

/// The paging a per-repository catalog request asked for.
#[derive(Debug, PartialEq, Eq)]
pub struct CatalogPage {
    n: usize,
    last: Option<String>,
}

/// The native `/v2/_catalog` request serving `<key>`'s catalog and the page
/// to cut from its answer. The native listing names images `<key>/<image>`
/// and sorts them, so `<key>`'s entries start after the cursor `<key>/` (or
/// `<key>/<last>`); one more than asked is fetched to know whether more
/// follow. An unparsable `n` goes to the native endpoint as is (its `400`).
pub fn catalog_target(key: &str, query: Option<&str>) -> (String, Option<CatalogPage>) {
    let mut n = None;
    let mut last = None;
    for (k, v) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match k.as_ref() {
            "n" => n = Some(v.into_owned()),
            "last" => last = Some(v.into_owned()),
            _ => {}
        }
    }
    let n = match n.map(|v| v.parse::<usize>().map_err(|_| v)) {
        None => CATALOG_DEFAULT_N,
        Some(Ok(n)) => n.min(CATALOG_MAX_N),
        Some(Err(raw)) => {
            return (
                format!("/v2/_catalog?n={}", urlencoding::encode(&raw)),
                None,
            )
        }
    };
    let cursor = format!("{key}/{}", last.as_deref().unwrap_or_default());
    let target = format!(
        "/v2/_catalog?n={}&last={}",
        (n + 1).min(CATALOG_MAX_N),
        urlencoding::encode(&cursor)
    );
    (target, Some(CatalogPage { n, last }))
}

#[derive(Deserialize, Serialize)]
struct Catalog {
    repositories: Vec<String>,
}

/// `<key>`'s page out of the native catalog names: the `<key>/` entries with
/// the prefix stripped, at most `n`, and whether more follow.
fn cut_catalog(key: &str, names: Vec<String>, n: usize) -> (Vec<String>, bool) {
    let prefix = format!("{key}/");
    let mut page: Vec<String> = names
        .into_iter()
        .filter_map(|name| name.strip_prefix(&prefix).map(str::to_string))
        .filter(|image| !image.is_empty())
        .collect();
    let more = page.len() > n;
    page.truncate(n);
    (page, more)
}

/// Turn the native catalog answer into `<key>`'s catalog. A refusal (`401`,
/// `403`, `400`) passes through unchanged.
pub async fn finish_catalog(response: Response, key: &str, page: Option<CatalogPage>) -> Response {
    let Some(page) = page else {
        return response;
    };
    if response.status() != StatusCode::OK {
        return response;
    }
    let (parts, body) = response.into_parts();
    let catalog = capped_body(body, CATALOG_BODY_CAP)
        .await
        .and_then(|bytes| serde_json::from_slice::<Catalog>(&bytes).ok());
    let Some(catalog) = catalog else {
        return Response::from_parts(parts, Body::empty());
    };
    let (repositories, more) = cut_catalog(key, catalog.repositories, page.n);
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json");
    if more {
        if let Some(last) = repositories.last() {
            builder = builder.header(
                header::LINK,
                format!(
                    "</artifactory/api/docker/{}/v2/_catalog?n={}&last={}>; rel=\"next\"",
                    urlencoding::encode(key),
                    page.n,
                    urlencoding::encode(last)
                ),
            );
        }
    }
    let json = serde_json::to_string(&Catalog { repositories }).unwrap_or_default();
    builder
        .body(Body::from(json))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

/// Rewrite every native Bearer challenge in `headers`; others are kept.
fn rewrite_challenges(headers: &mut header::HeaderMap) {
    let values: Vec<HeaderValue> = headers
        .get_all(header::WWW_AUTHENTICATE)
        .iter()
        .cloned()
        .collect();
    if values.is_empty() {
        return;
    }
    headers.remove(header::WWW_AUTHENTICATE);
    for value in values {
        let rewritten = value
            .to_str()
            .ok()
            .and_then(artifactory_challenge)
            .and_then(|c| HeaderValue::from_str(&c).ok())
            .unwrap_or(value);
        headers.append(header::WWW_AUTHENTICATE, rewritten);
    }
}

/// A Bearer challenge `params` (`k="v"` pairs, comma separated, values
/// without quotes or commas inside: the native builder escapes them).
fn params(challenge: &str) -> Option<Vec<(&str, &str)>> {
    let rest = challenge.strip_prefix("Bearer ")?.trim_start();
    rest.split("\",")
        .map(|pair| {
            let (k, v) = pair.split_once('=')?;
            Some((k.trim(), v.trim().trim_matches('"')))
        })
        .collect()
}

/// The Artifactory form of a native Bearer challenge; `None` when `value` is
/// not one (another scheme, or a realm already rewritten).
pub fn artifactory_challenge(value: &str) -> Option<String> {
    let params = params(value)?;
    let get = |name: &str| params.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
    let base = get("realm")?.strip_suffix(NATIVE_REALM_SUFFIX)?;
    if base.ends_with("/artifactory/api/docker") || base.contains("/artifactory/api/docker/") {
        return None;
    }
    let service = get("service")?;
    let (key, scope) = match get("scope").map(split_scope) {
        Some((key, scope)) => (key, Some(scope)),
        None => ("null".to_string(), None),
    };
    let mut out = format!(
        "Bearer realm=\"{base}/artifactory/api/docker/{key}{NATIVE_REALM_SUFFIX}\",service=\"{service}\""
    );
    if let Some(scope) = scope {
        out.push_str(&format!(",scope=\"{scope}\""));
    }
    Some(out)
}

/// Split `repository:<key>/<image>:<actions>` into the repository key and
/// the Artifactory scope `repository:<image>:<actions>`. A scope naming no
/// repository key is kept whole under the `null` key.
fn split_scope(scope: &str) -> (String, String) {
    let parsed = scope.strip_prefix("repository:").and_then(|rest| {
        let (name, actions) = rest.rsplit_once(':')?;
        let (key, image) = name.split_once('/')?;
        (!key.is_empty() && !image.is_empty()).then_some((key, image, actions))
    });
    match parsed {
        Some((key, image, actions)) => (key.to_string(), format!("repository:{image}:{actions}")),
        None => ("null".to_string(), scope.to_string()),
    }
}

/// Whether the Docker API remainder after `<key>/` is the token endpoint.
pub fn is_token_path(rest: &str) -> bool {
    rest.trim_end_matches('/') == "v2/token"
}

/// The token request's URI with every `service` parameter dropped.
pub fn token_request(uri: &Uri) -> Option<Uri> {
    let query = uri.query()?;
    let kept: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty() && p.split('=').next() != Some("service"))
        .collect();
    let target = if kept.is_empty() {
        uri.path().to_string()
    } else {
        format!("{}?{}", uri.path(), kept.join("&"))
    };
    target.parse().ok()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, routing::get, Router};
    use tower::ServiceExt;

    #[test]
    fn upstream_credential_refusals_are_recognised() {
        let denied = br#"{"errors":[{"code":"DENIED","message":"upstream registry authentication failed: rejected"}]}"#;
        assert_eq!(
            upstream_auth_refusal(denied).as_deref(),
            Some("upstream registry authentication failed: rejected")
        );
        let other = br#"{"errors":[{"code":"DENIED","message":"something else"}]}"#;
        assert_eq!(upstream_auth_refusal(other), None);
        let code = br#"{"errors":[{"code":"UNKNOWN","message":"upstream registry authentication failed"}]}"#;
        assert_eq!(upstream_auth_refusal(code), None);
        assert_eq!(upstream_auth_refusal(b"not json"), None);
        assert_eq!(unknown_code("/v2/r/i/manifests/1"), "MANIFEST_UNKNOWN");
        assert_eq!(unknown_code("/v2/r/i/blobs/sha256:00"), "BLOB_UNKNOWN");
        assert_eq!(unknown_code("/v2/r/i/tags/list"), "NAME_UNKNOWN");
    }

    async fn through_layer(status: StatusCode, body: &'static str) -> Response {
        let app = Router::new()
            .route(
                "/v2/r/i/manifests/1",
                get(move || async move { (status, body) }),
            )
            .layer(axum::middleware::from_fn(challenge_layer));
        app.oneshot(
            axum::http::Request::builder()
                .uri("/v2/r/i/manifests/1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn rejected_upstream_credentials_answer_404() {
        let r = through_layer(
            StatusCode::BAD_GATEWAY,
            r#"{"errors":[{"code":"DENIED","message":"upstream registry authentication failed: x"}]}"#,
        )
        .await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let b = capped_body(r.into_body(), 4096).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["errors"][0]["code"], "MANIFEST_UNKNOWN");
        assert!(v["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("invalid upstream credentials"));
        let r = through_layer(StatusCode::BAD_GATEWAY, "upstream down").await;
        assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
        let b = capped_body(r.into_body(), 4096).await.unwrap();
        assert_eq!(&b[..], b"upstream down");
    }

    #[test]
    fn scope_less_challenge_names_the_null_key() {
        let got = artifactory_challenge(
            "Bearer realm=\"http://h:8080/v2/token\",service=\"artifact-keeper\"",
        )
        .unwrap();
        assert_eq!(
            got,
            "Bearer realm=\"http://h:8080/artifactory/api/docker/null/v2/token\",service=\"artifact-keeper\""
        );
    }

    #[test]
    fn scoped_challenge_names_the_repo_and_the_image() {
        let got = artifactory_challenge(
            "Bearer realm=\"https://r.example/v2/token\",service=\"s\",scope=\"repository:docker-local/team/app:pull\"",
        )
        .unwrap();
        assert_eq!(
            got,
            "Bearer realm=\"https://r.example/artifactory/api/docker/docker-local/v2/token\",service=\"s\",scope=\"repository:team/app:pull\""
        );
    }

    #[test]
    fn scope_without_a_key_stays_whole() {
        assert_eq!(
            split_scope("repository:app:pull,push"),
            ("null".to_string(), "repository:app:pull,push".to_string())
        );
        assert_eq!(
            split_scope("registry:catalog:*"),
            ("null".to_string(), "registry:catalog:*".to_string())
        );
    }

    #[test]
    fn other_challenges_are_not_rewritten() {
        assert!(artifactory_challenge("Basic realm=\"Artifactory Realm\"").is_none());
        assert!(artifactory_challenge("Bearer realm=\"http://h/other\",service=\"s\"").is_none());
        assert!(artifactory_challenge(
            "Bearer realm=\"http://h/artifactory/api/docker/null/v2/token\",service=\"s\""
        )
        .is_none());
    }

    #[test]
    fn token_paths_and_service_stripping() {
        assert!(is_token_path("v2/token"));
        assert!(is_token_path("v2/token/"));
        assert!(!is_token_path("v2/app/manifests/token"));
        let uri: Uri = "/v2/token?service=h%3A1&scope=repository%3Ax%2Fy%3Apull&service=x"
            .parse()
            .unwrap();
        assert_eq!(
            token_request(&uri).unwrap(),
            "/v2/token?scope=repository%3Ax%2Fy%3Apull"
        );
        let uri: Uri = "/v2/token?service=h".parse().unwrap();
        assert_eq!(token_request(&uri).unwrap(), "/v2/token");
        assert!(token_request(&"/v2/token".parse().unwrap()).is_none());
    }

    async fn call(app: Router, path: &str) -> Response {
        app.layer(axum::middleware::from_fn(challenge_layer))
            .oneshot(
                axum::http::Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    fn challenged() -> Router {
        let handler = || async {
            Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .header(
                    header::WWW_AUTHENTICATE,
                    "Bearer realm=\"http://h/v2/token\",service=\"s\",scope=\"repository:k/i:pull\"",
                )
                .body(Body::empty())
                .unwrap()
        };
        Router::new()
            .route("/v2/k/i/manifests/1", get(handler))
            .route("/api/v1/x", get(handler))
    }

    #[tokio::test]
    async fn layer_rewrites_registry_challenges_only() {
        let resp = call(challenged(), "/v2/k/i/manifests/1").await;
        assert_eq!(resp.headers()[API_VERSION_HEADER], "registry/2.0");
        assert_eq!(
            resp.headers()[header::WWW_AUTHENTICATE],
            "Bearer realm=\"http://h/artifactory/api/docker/k/v2/token\",service=\"s\",scope=\"repository:i:pull\""
        );
        let resp = call(challenged(), "/api/v1/x").await;
        assert!(resp.headers().get(API_VERSION_HEADER).is_none());
        assert_eq!(
            resp.headers()[header::WWW_AUTHENTICATE],
            "Bearer realm=\"http://h/v2/token\",service=\"s\",scope=\"repository:k/i:pull\""
        );
    }

    async fn call_scoped(root: RegistryRoot, path: &str) -> Response {
        let handler = || async {
            Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .header(
                    header::WWW_AUTHENTICATE,
                    "Bearer realm=\"http://h/v2/token\",service=\"s\",scope=\"repository:k/i:pull\"",
                )
                .body(Body::empty())
                .unwrap()
        };
        let bad_request = || async {
            (
                StatusCode::BAD_REQUEST,
                r#"{"errors":[{"code":"UNSUPPORTED","message":"repository does not support the OCI Distribution API"}]}"#,
            )
        };
        Router::new()
            .route("/v2/k/i/manifests/1", get(handler))
            .route("/artifactory/api/docker/k/v2/i/manifests/1", get(handler))
            .route("/v2/k/i/tags/list", get(bad_request))
            .layer(axum::middleware::from_fn_with_state(
                root,
                scoped_challenge_layer,
            ))
            .oneshot(
                axum::http::Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn native_v2_is_untouched_unless_the_root_speaks_artifactory() {
        let native =
            "Bearer realm=\"http://h/v2/token\",service=\"s\",scope=\"repository:k/i:pull\"";
        let compat = "Bearer realm=\"http://h/artifactory/api/docker/k/v2/token\",service=\"s\",scope=\"repository:i:pull\"";
        // Default: a native request keeps the native challenge and 400 body.
        let resp = call_scoped(RegistryRoot(false), "/v2/k/i/manifests/1").await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(resp.headers()[header::WWW_AUTHENTICATE], native);
        assert!(resp.headers().get(API_VERSION_HEADER).is_none());
        let resp = call_scoped(RegistryRoot(false), "/v2/k/i/tags/list").await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(body_string(resp).await.contains("UNSUPPORTED"));
        // A compat request gets the Artifactory realm either way.
        for root in [RegistryRoot(false), RegistryRoot(true)] {
            let resp = call_scoped(root, "/artifactory/api/docker/k/v2/i/manifests/1").await;
            assert_eq!(resp.headers()[header::WWW_AUTHENTICATE], compat);
            assert_eq!(resp.headers()[API_VERSION_HEADER], "registry/2.0");
        }
        // Opted in: the bare root speaks Artifactory too.
        let resp = call_scoped(RegistryRoot(true), "/v2/k/i/manifests/1").await;
        assert_eq!(resp.headers()[header::WWW_AUTHENTICATE], compat);
        let resp = call_scoped(RegistryRoot(true), "/v2/k/i/tags/list").await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn registry_root_switch_parses_and_scopes() {
        assert_eq!(RegistryRoot::parse(None), RegistryRoot(false));
        assert_eq!(RegistryRoot::parse(Some("")), RegistryRoot(false));
        assert_eq!(RegistryRoot::parse(Some("0")), RegistryRoot(false));
        assert_eq!(RegistryRoot::parse(Some("no")), RegistryRoot(false));
        assert_eq!(RegistryRoot::parse(Some("1")), RegistryRoot(true));
        assert_eq!(RegistryRoot::parse(Some(" TRUE ")), RegistryRoot(true));
        let (off, on) = (RegistryRoot(false), RegistryRoot(true));
        for path in ["/v2", "/v2/", "/v2/k/i/manifests/1"] {
            assert!(!off.covers(path), "{path}");
            assert!(on.covers(path), "{path}");
        }
        assert!(off.covers("/artifactory/api/docker/k/v2/"));
        assert!(!on.covers("/api/v1/repositories"));
        assert!(!on.covers("/v2x"));
    }

    #[test]
    fn catalog_target_pages_inside_the_key() {
        assert!(is_catalog_path("v2/_catalog"));
        assert!(is_catalog_path("v2/_catalog/"));
        assert!(!is_catalog_path("v2/app/_catalog"));
        let (t, p) = catalog_target("d", None);
        assert_eq!(t, "/v2/_catalog?n=101&last=d%2F");
        assert_eq!(p, Some(CatalogPage { n: 100, last: None }));
        let (t, p) = catalog_target("d", Some("n=1&last=team%2Fa"));
        assert_eq!(t, "/v2/_catalog?n=2&last=d%2Fteam%2Fa");
        assert_eq!(p.unwrap().last.as_deref(), Some("team/a"));
        let (t, _) = catalog_target("d", Some("n=99999"));
        assert!(t.starts_with("/v2/_catalog?n=10000&"));
        let (t, p) = catalog_target("d", Some("n=x"));
        assert_eq!(t, "/v2/_catalog?n=x");
        assert!(p.is_none());
    }

    #[test]
    fn cut_catalog_keeps_only_the_key() {
        let names = ["d/a", "d/team/b", "d", "d2/x", "d/c"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            cut_catalog("d", names.clone(), 10),
            (vec!["a".into(), "team/b".into(), "c".into()], false)
        );
        assert_eq!(
            cut_catalog("d", names, 2),
            (vec!["a".into(), "team/b".into()], true)
        );
    }

    fn json_response(status: StatusCode, body: &str) -> Response {
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    async fn body_string(resp: Response) -> String {
        // STREAMING-EXEMPT: test reads a small, bounded body
        #[allow(clippy::disallowed_methods)]
        let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn finish_catalog_strips_and_links() {
        let native = json_response(StatusCode::OK, r#"{"repositories":["d/alpha","d/beta"]}"#);
        let (_, page) = catalog_target("d", Some("n=1"));
        let resp = finish_catalog(native, "d", page).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()[header::LINK],
            "</artifactory/api/docker/d/v2/_catalog?n=1&last=alpha>; rel=\"next\""
        );
        assert_eq!(body_string(resp).await, r#"{"repositories":["alpha"]}"#);
        let denied = json_response(StatusCode::UNAUTHORIZED, "{}");
        let (_, page) = catalog_target("d", None);
        assert_eq!(
            finish_catalog(denied, "d", page).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn format_gate_refusal_becomes_name_unknown() {
        let gate = r#"{"errors":[{"code":"UNSUPPORTED","message":"repository 'g' does not support the OCI Distribution API (format: generic)"}]}"#;
        let app = Router::new()
            .route(
                "/v2/g/i/blobs/uploads/",
                get(move || async move { json_response(StatusCode::BAD_REQUEST, gate) }),
            )
            .route(
                "/v2/k/i/blobs/uploads/",
                get(|| async {
                    json_response(
                        StatusCode::BAD_REQUEST,
                        r#"{"errors":[{"code":"DIGEST_INVALID","message":"x"}]}"#,
                    )
                }),
            );
        let resp = call(app.clone(), "/v2/g/i/blobs/uploads/").await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(body_string(resp).await.contains("NAME_UNKNOWN"));
        let resp = call(app, "/v2/k/i/blobs/uploads/").await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(body_string(resp).await.contains("DIGEST_INVALID"));
    }

    #[test]
    fn missing_blobs_are_found_foreign_layers_skipped() {
        let body = br#"{"schemaVersion":2,"config":{"digest":"sha256:c"},"layers":[
            {"digest":"sha256:l1"},
            {"mediaType":"application/vnd.docker.image.rootfs.foreign.diff.tar.gzip","digest":"sha256:f"},
            {"digest":"sha256:u","urls":["http://x"]},
            {"digest":"sha256:l2"}]}"#;
        let mut held = std::collections::HashMap::new();
        assert_eq!(first_missing_blob(body, &held).as_deref(), Some("sha256:c"));
        held.insert("sha256:c".to_string(), 1i64);
        held.insert("sha256:l1".to_string(), 1i64);
        assert_eq!(
            first_missing_blob(body, &held).as_deref(),
            Some("sha256:l2")
        );
        held.insert("sha256:l2".to_string(), 1i64);
        assert_eq!(first_missing_blob(body, &held), None);
        let index = br#"{"schemaVersion":2,"manifests":[{"digest":"sha256:m"}]}"#;
        assert_eq!(first_missing_blob(index, &held), None);
        assert_eq!(first_missing_blob(b"not json", &held), None);
    }

    #[tokio::test]
    async fn native_repos_keep_accepting_manifests_ahead_of_blobs() {
        let db = crate::api::handlers::test_db_helpers::lazy_pool();
        let body = br#"{"schemaVersion":2,"config":{"digest":"sha256:c"},"layers":[]}"#;
        let mut held = std::collections::HashMap::new();
        // No compat row for a fresh id (or no database at all): native behaviour.
        assert_eq!(
            missing_blob_for_push(&db, uuid::Uuid::new_v4(), body, &held).await,
            None
        );
        held.insert("sha256:c".to_string(), 1i64);
        assert_eq!(
            missing_blob_for_push(&db, uuid::Uuid::new_v4(), body, &held).await,
            None
        );
    }

    #[test]
    fn manifest_paths() {
        assert!(is_manifest_path("/v2/k/team/app/manifests/1"));
        assert!(is_manifest_path(
            "/artifactory/api/docker/k/v2/app/manifests/sha256:ab"
        ));
        assert!(!is_manifest_path("/v2/k/app/manifests/"));
        assert!(!is_manifest_path("/v2/k/app/tags/list"));
    }

    const OCI_MT: &str = "application/vnd.oci.image.manifest.v1+json";
    const DKR_MT: &str = "application/vnd.docker.distribution.manifest.v2+json";

    fn manifest_router() -> Router {
        Router::new()
            .route(
                "/v2/k/app/manifests/1",
                get(|| async {
                    Response::builder()
                        .header(header::CONTENT_TYPE, OCI_MT)
                        .header("Docker-Content-Digest", "sha256:x")
                        .body(Body::from("{}"))
                        .unwrap()
                }),
            )
            .route(
                "/v2/k/team/app/tags/list",
                get(|| async {
                    Response::builder()
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(
                            header::LINK,
                            "</v2/k/team/app/tags/list?n=1&last=a>; rel=\"next\"",
                        )
                        .body(Body::from(r#"{"name":"k/team/app","tags":["a"]}"#))
                        .unwrap()
                }),
            )
    }

    async fn get_with_accept(path: &str, accept: Option<&str>) -> Response {
        let mut req = axum::http::Request::builder().uri(path);
        if let Some(a) = accept {
            req = req.header(header::ACCEPT, a);
        }
        manifest_router()
            .layer(axum::middleware::from_fn(challenge_layer))
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn manifest_served_only_in_an_accepted_type() {
        let path = "/v2/k/app/manifests/1";
        let resp = get_with_accept(path, Some(DKR_MT)).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(resp.headers().get("docker-content-digest").is_none());
        assert!(body_string(resp).await.contains("MANIFEST_UNKNOWN"));
        let both = format!("{DKR_MT}, {OCI_MT}; q=0.9");
        for accept in [None, Some(both.as_str()), Some("*/*"), Some(OCI_MT)] {
            let resp = get_with_accept(path, accept).await;
            assert_eq!(resp.status(), StatusCode::OK, "{accept:?}");
        }
    }

    #[tokio::test]
    async fn tags_list_names_the_image_without_the_key() {
        let resp = get_with_accept("/v2/k/team/app/tags/list", None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers()[header::LINK]
            .to_str()
            .unwrap()
            .contains("last=a"));
        assert_eq!(
            body_string(resp).await,
            r#"{"name":"team/app","tags":["a"]}"#
        );
    }

    #[test]
    fn registry_paths() {
        for p in [
            "/v2",
            "/v2/",
            "/v2/k/i/tags/list",
            "/artifactory/api/docker/k/v2/",
        ] {
            assert!(is_registry_path(p), "{p}");
        }
        for p in ["/v2x", "/api/v1/repos", "/artifactory/api/npm/k/"] {
            assert!(!is_registry_path(p), "{p}");
        }
    }
}
