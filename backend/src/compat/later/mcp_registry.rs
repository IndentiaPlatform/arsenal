//! AI Catalog MCP Registry (REQ-AI-005, 010..012 [LATER]), served on
//! `/ml/core/api/v1/mcp-registry/custom-server` while `ai_catalog.enabled`
//! is on ([`super::ml`] keeps the empty `401` of REQ-AI-004 while it is off).
//!
//! - `POST custom-server` registers a custom MCP server, either **remote**
//!   (`remoteServerSpec`: name, https endpoints, transport, header schemas) or
//!   **local** (`repoArtifactInfo`: an npm package `.tgz` in a local
//!   repository, `mcpServerInfo.version` mandatory). `201` with the
//!   registration; refusals are `4xx` `{code, message}` and store nothing.
//!   Docker-based servers are refused.
//! - `GET custom-server` lists the registrations, `GET|DELETE
//!   custom-server/<name>` reads or removes one (the original has no
//!   documented list or unregister route; the tests clean up with `DELETE`).
//!
//! Callers authenticate with a platform access token (bearer); no token, an
//! invalid one or Basic auth gets the empty `401` of the gate. Writes need an
//! admin token. Header schemas are stored and answered without any `value`.

use std::io::Read;

use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::edge::empty;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

/// Accepted remote transports.
pub const TRANSPORTS: [&str; 2] = [
    "MCP_REMOTE_SERVER_TRANSPORT_TYPE_STREAMABLE_HTTP",
    "MCP_REMOTE_SERVER_TRANSPORT_TYPE_SSE",
];
/// Fields a remote registration must not carry in `mcpServerInfo`.
const LOCAL_ONLY_INFO: [&str; 3] = ["version", "environmentVariables", "runtimeArguments"];
const BODY_LIMIT: usize = 1024 * 1024;
/// Largest package read for its `package.json` name.
const PACKAGE_READ_LIMIT: i64 = 32 * 1024 * 1024;

/// A refused registration: status, error code and message.
#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

fn refuse(status: StatusCode, code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        status,
        code,
        message: message.into(),
    }
}

fn bad(code: &'static str, message: impl Into<String>) -> Refusal {
    refuse(StatusCode::BAD_REQUEST, code, message)
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        json_response(
            self.status,
            &json!({"code": self.code, "message": self.message}),
        )
    }
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    let mut resp = (status, body.to_string()).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    resp
}

/// Whether `name` matches `^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$`.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    name.len() <= 128
        && first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Whether `url` is an absolute `https://` URL with a host.
pub fn valid_endpoint_url(url: &str) -> bool {
    url::Url::parse(url)
        .map(|u| u.scheme() == "https" && u.host_str().is_some_and(|h| !h.is_empty()))
        .unwrap_or(false)
}

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter()
        .try_fold(v, |cur, k| cur.get(k))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn missing(fields: &[&str]) -> Refusal {
    bad(
        "MISSING_MANDATORY_FIELDS",
        format!("Missing mandatory fields: {}", fields.join(", ")),
    )
}

/// The kind of a registration body.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Kind {
    Remote,
    Local,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Remote => "remote",
            Kind::Local => "local",
        }
    }
}

/// Which registration `body` is; docker-based servers are refused.
pub fn classify(body: &Value) -> Result<Kind, Refusal> {
    if !body.is_object() {
        return Err(bad(
            "INVALID_ARGUMENT",
            "The request body must be a JSON object",
        ));
    }
    let ty = body
        .get("mcpServerInfo")
        .and_then(|i| i.get("type"))
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);
    if ty.as_deref() == Some("docker") {
        return Err(bad(
            "UNSUPPORTED_SERVER_TYPE",
            "Docker-based MCP servers are not supported",
        ));
    }
    let remote = body.get("remoteServerSpec").is_some();
    let local = body.get("repoArtifactInfo").is_some();
    match (remote, local, ty.as_deref()) {
        (true, true, _) => Err(bad(
            "INVALID_ARGUMENT",
            "A registration has either remoteServerSpec or repoArtifactInfo, not both",
        )),
        (true, false, None | Some("remote")) => Ok(Kind::Remote),
        (false, true, None | Some("local")) => Ok(Kind::Local),
        (false, false, _) => Err(missing(&["remoteServerSpec or repoArtifactInfo"])),
        (_, _, Some(other)) => Err(bad(
            "UNSUPPORTED_SERVER_TYPE",
            format!("Unsupported MCP server type: {other}"),
        )),
    }
}

/// Removes every `value` of the `mcpInputDetails` objects in `v`.
pub fn strip_values(v: &mut Value) {
    match v {
        Value::Object(map) => {
            if let Some(Value::Object(d)) = map.get_mut("mcpInputDetails") {
                d.remove("value");
            }
            map.values_mut().for_each(strip_values);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_values),
        _ => {}
    }
}

/// A validated remote registration.
#[derive(Debug, PartialEq)]
pub struct Remote {
    pub name: String,
    pub project_key: String,
    pub spec: Value,
}

fn check_headers(i: usize, headers: Option<&Value>) -> Result<(), Refusal> {
    let headers = match headers {
        None | Some(Value::Null) => return Ok(()),
        Some(Value::Array(h)) => h,
        Some(_) => {
            return Err(bad(
                "INVALID_ARGUMENT",
                format!("endpoints[{i}].headers must be an array"),
            ))
        }
    };
    let mut seen: Vec<String> = Vec::new();
    for h in headers {
        let Some(name) = str_at(h, &["mcpInput", "mcpInputDetails", "name"]) else {
            return Err(missing(&["mcpInput.mcpInputDetails.name"]));
        };
        let lower = name.to_ascii_lowercase();
        if seen.contains(&lower) {
            return Err(bad(
                "DUPLICATE_HEADER_NAME",
                format!("Duplicate header name (case-insensitive): {name}"),
            ));
        }
        seen.push(lower);
    }
    Ok(())
}

/// Validates a remote registration.
pub fn validate_remote(body: &Value) -> Result<Remote, Refusal> {
    let Some(project_key) = str_at(body, &["projectKey"]) else {
        return Err(missing(&["projectKey"]));
    };
    if let Some(info) = body.get("mcpServerInfo").and_then(Value::as_object) {
        if let Some(f) = LOCAL_ONLY_INFO.iter().find(|f| info.contains_key(**f)) {
            return Err(bad(
                "INVALID_ARGUMENT",
                format!("mcpServerInfo.{f} is not allowed for a remote MCP server"),
            ));
        }
    }
    let spec = &body["remoteServerSpec"];
    let Some(name) = str_at(spec, &["name"]) else {
        return Err(missing(&["remoteServerSpec.name"]));
    };
    if !valid_name(name) {
        return Err(bad(
            "INVALID_SERVER_NAME",
            format!("Server name '{name}' must match ^[a-zA-Z0-9][a-zA-Z0-9._-]{{0,127}}$"),
        ));
    }
    let endpoints = spec
        .get("server")
        .and_then(|s| s.get("endpoints"))
        .and_then(Value::as_array);
    let endpoints = match endpoints {
        Some(e) if !e.is_empty() => e,
        _ => return Err(missing(&["remoteServerSpec.server.endpoints"])),
    };
    for (i, ep) in endpoints.iter().enumerate() {
        let url = str_at(ep, &["url"]).unwrap_or_default();
        if !valid_endpoint_url(url) {
            return Err(bad(
                "INVALID_ENDPOINT_URL",
                format!("endpoints[{i}].url must be an absolute https:// URL"),
            ));
        }
        let transport = ep
            .get("transportType")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !TRANSPORTS.contains(&transport) {
            return Err(bad(
                "INVALID_TRANSPORT_TYPE",
                format!("endpoints[{i}].transportType '{transport}' is not supported"),
            ));
        }
        check_headers(i, ep.get("headers"))?;
    }
    let mut out = body.clone();
    strip_values(&mut out);
    Ok(Remote {
        name: name.to_string(),
        project_key: project_key.to_string(),
        spec: out,
    })
}

/// A local registration that passed the request checks (the repository and
/// artifact checks need the database).
#[derive(Debug, PartialEq)]
pub struct Local {
    pub project_key: String,
    pub repo_key: String,
    /// `repoPath` inside the repository.
    pub path: String,
    /// `readmePath` inside the repository, when given.
    pub readme: Option<String>,
}

fn in_repo(repo_key: &str, full: &str) -> Option<String> {
    full.trim_start_matches('/')
        .strip_prefix(repo_key)
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|rest| !rest.is_empty() && !rest.split('/').any(|s| s == ".." || s.is_empty()))
        .map(str::to_string)
}

/// Validates the request half of a local registration.
pub fn validate_local(body: &Value) -> Result<Local, Refusal> {
    let mut absent = Vec::new();
    let project_key = str_at(body, &["projectKey"]);
    let repo_key = str_at(body, &["repoArtifactInfo", "repoKey"]);
    let repo_path = str_at(body, &["repoArtifactInfo", "repoPath"]);
    let version = str_at(body, &["mcpServerInfo", "version"]);
    for (field, v) in [
        ("projectKey", project_key),
        ("repoArtifactInfo.repoKey", repo_key),
        ("repoArtifactInfo.repoPath", repo_path),
        ("mcpServerInfo.version", version),
    ] {
        if v.is_none() {
            absent.push(field);
        }
    }
    let (Some(project_key), Some(repo_key), Some(repo_path), Some(_)) =
        (project_key, repo_key, repo_path, version)
    else {
        return Err(missing(&absent));
    };
    for f in ["environmentVariables", "runtimeArguments"] {
        match body["mcpServerInfo"].get(f) {
            None | Some(Value::Null) | Some(Value::Array(_)) => {}
            Some(_) => {
                return Err(bad(
                    "INVALID_ARGUMENT",
                    format!("mcpServerInfo.{f} must be an array"),
                ))
            }
        }
    }
    let Some(path) = in_repo(repo_key, repo_path) else {
        return Err(bad(
            "INVALID_REPO_PATH",
            format!("repoPath '{repo_path}' must name a file inside repository '{repo_key}'"),
        ));
    };
    if !path.ends_with(".tgz") {
        return Err(bad(
            "INVALID_REPO_PATH",
            format!("repoPath '{repo_path}' must name an npm package (.tgz)"),
        ));
    }
    let readme = match str_at(body, &["repoArtifactInfo", "readmePath"]) {
        None => None,
        Some(r) => Some(in_repo(repo_key, r).ok_or_else(|| {
            bad(
                "INVALID_REPO_PATH",
                format!("readmePath '{r}' must name a file inside repository '{repo_key}'"),
            )
        })?),
    };
    Ok(Local {
        project_key: project_key.to_string(),
        repo_key: repo_key.to_string(),
        path,
        readme,
    })
}

/// The refusal for a repository class other than local.
pub fn repo_class_refusal(repo_key: &str, class: &str) -> Option<Refusal> {
    match class {
        "local" => None,
        "virtual" => Some(bad(
            "VIRTUAL_REPO_NOT_SUPPORTED",
            format!("Repository '{repo_key}' is virtual; register from a local repository"),
        )),
        other => Some(bad(
            "UNSUPPORTED_REPO_TYPE",
            format!("Repository '{repo_key}' is {other}; register from a local repository"),
        )),
    }
}

/// `name` of the `package/package.json` inside an npm `.tgz`.
pub fn package_name(tgz: &[u8]) -> Option<String> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tgz));
    for entry in archive.entries().ok()? {
        let mut entry = entry.ok()?;
        let path = entry.path().ok()?.to_string_lossy().into_owned();
        let mut parts = path.trim_start_matches("./").split('/');
        if parts.next().is_some() && parts.next() == Some("package.json") && parts.next().is_none()
        {
            let mut buf = Vec::new();
            (&mut entry).take(1024 * 1024).read_to_end(&mut buf).ok()?;
            let doc: Value = serde_json::from_slice(&buf).ok()?;
            return str_at(&doc, &["name"]).map(str::to_string);
        }
    }
    None
}

/// The name a local registration is stored under when the package carries
/// none: the file name without `-<version>.tgz` / `.tgz`.
pub fn fallback_name(path: &str, version: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.strip_suffix(".tgz").unwrap_or(file);
    stem.strip_suffix(&format!("-{version}"))
        .unwrap_or(stem)
        .to_string()
}

// --- handlers ---------------------------------------------------------------------------------

/// What a path below the registry route addresses.
#[derive(Debug, PartialEq)]
pub enum Target<'a> {
    Collection,
    Server(&'a str),
    Unknown,
}

/// Parses `path` (the full request path) against the custom-server route.
pub fn target(path: &str) -> Target<'_> {
    let Some(rest) = path.strip_prefix(super::ml::CUSTOM_SERVER) else {
        return Target::Unknown;
    };
    match rest.strip_prefix('/') {
        None if rest.is_empty() => Target::Collection,
        Some("") => Target::Collection,
        Some(name) if !name.contains('/') => Target::Server(name),
        _ => Target::Unknown,
    }
}

fn method_not_allowed(allow: &'static str) -> Response {
    let mut resp = refuse(
        StatusCode::METHOD_NOT_ALLOWED,
        "METHOD_NOT_ALLOWED",
        "Method Not Allowed",
    )
    .into_response();
    resp.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allow));
    resp
}

fn internal(e: impl std::fmt::Display) -> Response {
    tracing::warn!("mcp registry: {e}");
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "INTERNAL",
        "Internal error",
    )
    .into_response()
}

/// Whether `user` may not make the registry write `method`: registering or
/// removing a server needs an instance-wide admin, so a repository-restricted
/// admin token cannot register servers backed by repositories outside its
/// scope (REQ-SECURITY-005).
fn refuses_write(method: &Method, user: &AuthExtension) -> bool {
    let writes = *method == Method::POST || *method == Method::DELETE;
    writes && !crate::compat::auth::is_unscoped_admin(user)
}

/// Answers a registry request while the AI Catalog is enabled.
pub async fn serve(state: &SharedState, req: Request) -> Response {
    let target = target(req.uri().path());
    if target == Target::Unknown {
        return empty(StatusCode::NOT_FOUND);
    }
    let user = match super::jfbus::bearer(req.headers()) {
        Some(t) => super::jfbus::verify(state, t).await,
        None => None,
    };
    let Some(user) = user else {
        return empty(StatusCode::UNAUTHORIZED);
    };
    let method = req.method().clone();
    if refuses_write(&method, &user) {
        return refuse(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "Registering MCP servers needs an admin token",
        )
        .into_response();
    }
    match (target, method) {
        (Target::Collection, Method::GET) => list(state).await,
        (Target::Collection, Method::POST) => {
            #[allow(clippy::disallowed_methods)]
            // STREAMING-EXEMPT: an MCP server registration document (JSON), capped at BODY_LIMIT
            // (1 MiB) (#1608)
            let bytes = to_bytes(req.into_body(), BODY_LIMIT).await;
            let Some(body) = bytes.ok().and_then(|b| serde_json::from_slice(&b).ok()) else {
                return bad("INVALID_ARGUMENT", "The request body is not valid JSON")
                    .into_response();
            };
            register(state, &user, &body).await
        }
        (Target::Collection, _) => method_not_allowed("GET, POST"),
        (Target::Server(name), Method::GET) => one(state, name).await,
        (Target::Server(name), Method::DELETE) => remove(state, name).await,
        (Target::Server(_), _) => method_not_allowed("GET, DELETE"),
        (Target::Unknown, _) => empty(StatusCode::NOT_FOUND),
    }
}

async fn list(state: &SharedState) -> Response {
    let rows: Result<Vec<(Value,)>, _> =
        arsenal_store::query_as("SELECT spec FROM compat_lt_mcp_servers ORDER BY name")
            .fetch_all(&state.db)
            .await;
    match rows {
        Ok(r) => json_response(
            StatusCode::OK,
            &json!({"servers": r.into_iter().map(|(s,)| s).collect::<Vec<_>>()}),
        ),
        Err(e) => internal(e),
    }
}

fn not_registered(name: &str) -> Response {
    refuse(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        format!("MCP server '{name}' is not registered"),
    )
    .into_response()
}

async fn one(state: &SharedState, name: &str) -> Response {
    let row: Result<Option<Value>, _> =
        arsenal_store::query_scalar("SELECT spec FROM compat_lt_mcp_servers WHERE name = $1")
            .bind(name)
            .fetch_optional(&state.db)
            .await;
    match row {
        Ok(Some(spec)) => json_response(StatusCode::OK, &spec),
        Ok(None) => not_registered(name),
        Err(e) => internal(e),
    }
}

async fn remove(state: &SharedState, name: &str) -> Response {
    match arsenal_store::query("DELETE FROM compat_lt_mcp_servers WHERE name = $1")
        .bind(name)
        .execute(&state.db)
        .await
    {
        Ok(r) if r.rows_affected() > 0 => json_response(StatusCode::OK, &json!({})),
        Ok(_) => not_registered(name),
        Err(e) => internal(e),
    }
}

async fn register(state: &SharedState, user: &AuthExtension, body: &Value) -> Response {
    let outcome = match classify(body) {
        Err(r) => Err(r),
        Ok(Kind::Remote) => {
            validate_remote(body).map(|r| (Kind::Remote, r.name, r.project_key, r.spec))
        }
        Ok(Kind::Local) => local(state, body).await,
    };
    let (kind, name, project_key, spec) = match outcome {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    let inserted = arsenal_store::query(
        "INSERT INTO compat_lt_mcp_servers (name, kind, project_key, spec, created_by) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (name) DO NOTHING",
    )
    .bind(&name)
    .bind(kind.as_str())
    .bind(&project_key)
    .bind(&spec)
    .bind(&user.username)
    .execute(&state.db)
    .await;
    match inserted {
        Ok(r) if r.rows_affected() > 0 => json_response(StatusCode::CREATED, &spec),
        Ok(_) => refuse(
            StatusCode::CONFLICT,
            "ALREADY_EXISTS",
            format!("An MCP server named '{name}' is already registered"),
        )
        .into_response(),
        Err(e) => internal(e),
    }
}

type Registration = (Kind, String, String, Value);

async fn artifact(
    state: &SharedState,
    repo_id: uuid::Uuid,
    path: &str,
) -> arsenal_store::Result<Option<(String, i64)>> {
    arsenal_store::query_as(
        "SELECT storage_key, size_bytes FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND NOT is_deleted",
    )
    .bind(repo_id)
    .bind(path)
    .fetch_optional(&state.db)
    .await
}

fn not_found(full: &str) -> Refusal {
    refuse(
        StatusCode::NOT_FOUND,
        "ARTIFACT_NOT_FOUND",
        format!("Artifact '{full}' was not found"),
    )
}

/// The database half of a local registration.
async fn local(state: &SharedState, body: &Value) -> Result<Registration, Refusal> {
    let req = validate_local(body)?;
    let internal_err = |e: arsenal_store::Error| {
        tracing::warn!("mcp registry: {e}");
        refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            "Internal error",
        )
    };
    let repo: Option<(uuid::Uuid, String)> = arsenal_store::query_as(
        "SELECT r.id, COALESCE(c.rclass, r.repo_type::text) FROM repositories r \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = $1 AND r.key NOT LIKE '~deleting~%'",
    )
    .bind(&req.repo_key)
    .fetch_optional(&state.db)
    .await
    .map_err(internal_err)?;
    let Some((repo_id, class)) = repo else {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            "REPO_NOT_FOUND",
            format!("Repository '{}' was not found", req.repo_key),
        ));
    };
    if let Some(r) = repo_class_refusal(&req.repo_key, &class) {
        return Err(r);
    }
    let full = |p: &str| format!("{}/{p}", req.repo_key);
    let Some((storage_key, size)) = artifact(state, repo_id, &req.path)
        .await
        .map_err(internal_err)?
    else {
        return Err(not_found(&full(&req.path)));
    };
    if let Some(readme) = &req.readme {
        if artifact(state, repo_id, readme)
            .await
            .map_err(internal_err)?
            .is_none()
        {
            return Err(not_found(&full(readme)));
        }
    }
    let version = str_at(body, &["mcpServerInfo", "version"]).unwrap_or_default();
    let name = match size <= PACKAGE_READ_LIMIT {
        true => read_package_name(state, &req.repo_key, &storage_key).await,
        false => None,
    }
    .unwrap_or_else(|| fallback_name(&req.path, version));
    let mut spec = body.clone();
    strip_values(&mut spec);
    if let Some(obj) = spec.as_object_mut() {
        obj.insert("name".into(), Value::String(name.clone()));
    }
    Ok((Kind::Local, name, req.project_key, spec))
}

async fn read_package_name(
    state: &SharedState,
    repo_key: &str,
    storage_key: &str,
) -> Option<String> {
    let repo = state
        .create_repository_service()
        .get_by_key(repo_key)
        .await
        .ok()?;
    let storage = state.storage_for_repo(&repo.storage_location()).ok()?;
    let bytes = storage.get(storage_key).await.ok()?;
    tokio::task::spawn_blocking(move || package_name(&bytes))
        .await
        .ok()
        .flatten()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const HTTP: &str = TRANSPORTS[0];

    #[test]
    fn writes_need_an_unscoped_admin() {
        use crate::models::access_scope::AccessScope;
        let admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        };
        let scoped = AuthExtension {
            allowed_repo_ids: AccessScope::Restricted(vec![uuid::Uuid::new_v4()]),
            scopes: Some(vec!["admin".into()]),
            ..admin.clone()
        };
        let plain = AuthExtension::default();
        for m in [Method::POST, Method::DELETE] {
            assert!(!refuses_write(&m, &admin));
            assert!(refuses_write(&m, &scoped), "scoped admin token may not {m}");
            assert!(refuses_write(&m, &plain));
        }
        assert!(!refuses_write(&Method::GET, &scoped));
    }

    fn remote(name: &str, url: &str, transport: &str, headers: Value) -> Value {
        json!({
            "projectKey": "default",
            "mcpServerInfo": {"type": "remote", "description": "d"},
            "remoteServerSpec": {"name": name, "displayName": name, "server": {
                "endpoints": [{"url": url, "transportType": transport, "headers": headers}]}}
        })
    }

    fn hdr(name: &str) -> Value {
        json!({"mcpInput": {"mcpInputDetails": {"name": name, "format": "string",
            "isRequired": true, "isSecret": true, "value": "s3cret"}}})
    }

    fn code(r: Result<impl std::fmt::Debug, Refusal>) -> &'static str {
        r.expect_err("expected a refusal").code
    }

    #[test]
    fn names_follow_the_documented_pattern() {
        assert!(valid_name("a"));
        assert!(valid_name("Srv-1.2_x"));
        assert!(valid_name(&"a".repeat(128)));
        assert!(!valid_name(&"a".repeat(129)));
        assert!(!valid_name(""));
        assert!(!valid_name("-srv"));
        assert!(!valid_name(".srv"));
        assert!(!valid_name("srv/x"));
        assert!(!valid_name("srv x"));
        assert!(!valid_name("sérv"));
    }

    #[test]
    fn endpoints_must_be_https() {
        assert!(valid_endpoint_url("https://example.invalid/mcp"));
        assert!(!valid_endpoint_url("http://example.invalid/mcp"));
        assert!(!valid_endpoint_url("https://"));
        assert!(!valid_endpoint_url("ftp://example.invalid/mcp"));
        assert!(!valid_endpoint_url("example.invalid/mcp"));
        assert!(!valid_endpoint_url(""));
    }

    #[test]
    fn classify_refuses_docker_and_mixed_bodies() {
        let ok = remote("s", "https://h/m", HTTP, json!([]));
        assert_eq!(classify(&ok).unwrap(), Kind::Remote);
        let mut docker = ok.clone();
        docker["mcpServerInfo"]["type"] = json!("docker");
        assert_eq!(code(classify(&docker)), "UNSUPPORTED_SERVER_TYPE");
        docker["mcpServerInfo"]["type"] = json!("Docker");
        assert_eq!(code(classify(&docker)), "UNSUPPORTED_SERVER_TYPE");
        let local = json!({"repoArtifactInfo": {}, "mcpServerInfo": {}});
        assert_eq!(classify(&local).unwrap(), Kind::Local);
        let mut both = ok.clone();
        both["repoArtifactInfo"] = json!({});
        assert_eq!(code(classify(&both)), "INVALID_ARGUMENT");
        assert_eq!(code(classify(&json!({}))), "MISSING_MANDATORY_FIELDS");
        assert_eq!(code(classify(&json!([]))), "INVALID_ARGUMENT");
        let mut weird = ok;
        weird["mcpServerInfo"]["type"] = json!("stdio");
        assert_eq!(code(classify(&weird)), "UNSUPPORTED_SERVER_TYPE");
    }

    #[test]
    fn remote_registration_is_accepted_without_header_values() {
        for t in TRANSPORTS {
            let body = remote(
                "srv",
                "https://example.invalid/mcp",
                t,
                json!([hdr("X-Api-Key")]),
            );
            let r = validate_remote(&body).unwrap();
            assert_eq!(r.name, "srv");
            assert_eq!(r.project_key, "default");
            let d = &r.spec["remoteServerSpec"]["server"]["endpoints"][0]["headers"][0]["mcpInput"]
                ["mcpInputDetails"];
            assert_eq!(d["name"], "X-Api-Key");
            assert!(d.get("value").is_none(), "{d}");
        }
    }

    #[test]
    fn remote_refusals_match_req_ai_010() {
        let base = |f: &dyn Fn(&mut Value)| {
            let mut b = remote("srv", "https://example.invalid/mcp", HTTP, json!([]));
            f(&mut b);
            code(validate_remote(&b))
        };
        assert_eq!(
            base(
                &|b| b["remoteServerSpec"]["server"]["endpoints"][0]["url"] =
                    json!("http://example.invalid/mcp")
            ),
            "INVALID_ENDPOINT_URL"
        );
        assert_eq!(
            base(&|b| b["remoteServerSpec"]["name"] = json!("-srv")),
            "INVALID_SERVER_NAME"
        );
        assert_eq!(
            base(&|b| b["remoteServerSpec"]["server"]["endpoints"] = json!([])),
            "MISSING_MANDATORY_FIELDS"
        );
        assert_eq!(
            base(
                &|b| b["remoteServerSpec"]["server"]["endpoints"][0]["transportType"] =
                    json!("sse")
            ),
            "INVALID_TRANSPORT_TYPE"
        );
        assert_eq!(
            base(
                &|b| b["remoteServerSpec"]["server"]["endpoints"][0]["headers"] =
                    json!([hdr("X-Api-Key"), hdr("x-api-key")])
            ),
            "DUPLICATE_HEADER_NAME"
        );
        for f in LOCAL_ONLY_INFO {
            assert_eq!(
                base(&|b| b["mcpServerInfo"][f] = json!([])),
                "INVALID_ARGUMENT",
                "{f}"
            );
        }
        assert_eq!(
            base(&|b| b["projectKey"] = json!("")),
            "MISSING_MANDATORY_FIELDS"
        );
        assert_eq!(
            base(
                &|b| b["remoteServerSpec"]["server"]["endpoints"][0]["headers"] =
                    json!([{"mcpInput": {"mcpInputDetails": {}}}])
            ),
            "MISSING_MANDATORY_FIELDS"
        );
    }

    fn local_body(key: &str, path: &str) -> Value {
        json!({"projectKey": "default",
            "repoArtifactInfo": {"repoKey": key, "repoPath": path,
                "readmePath": format!("{key}/srv/1.0.0/README.md")},
            "mcpServerInfo": {"description": "d", "version": "1.0.0",
                "environmentVariables": [], "runtimeArguments": []}})
    }

    #[test]
    fn local_request_checks() {
        let l = validate_local(&local_body("r", "r/srv/1.0.0/srv.tgz")).unwrap();
        assert_eq!(l.repo_key, "r");
        assert_eq!(l.path, "srv/1.0.0/srv.tgz");
        assert_eq!(l.readme.as_deref(), Some("srv/1.0.0/README.md"));

        let mut b = local_body("r", "r/srv/1.0.0/srv.tgz");
        b["mcpServerInfo"]
            .as_object_mut()
            .unwrap()
            .remove("version");
        let r = validate_local(&b).unwrap_err();
        assert_eq!(r.code, "MISSING_MANDATORY_FIELDS");
        assert!(r.message.contains("mcpServerInfo.version"), "{}", r.message);

        for p in ["other/srv.tgz", "r/", "r", "r/../x.tgz", "rx/srv.tgz"] {
            assert_eq!(
                code(validate_local(&local_body("r", p))),
                "INVALID_REPO_PATH",
                "{p}"
            );
        }
        assert_eq!(
            code(validate_local(&local_body("r", "r/srv/README.md"))),
            "INVALID_REPO_PATH"
        );
        let mut b = local_body("r", "r/srv/1.0.0/srv.tgz");
        b["mcpServerInfo"]["runtimeArguments"] = json!("x");
        assert_eq!(code(validate_local(&b)), "INVALID_ARGUMENT");
        let mut b = local_body("r", "r/srv/1.0.0/srv.tgz");
        b["repoArtifactInfo"]["readmePath"] = json!("elsewhere/README.md");
        assert_eq!(code(validate_local(&b)), "INVALID_REPO_PATH");
    }

    #[test]
    fn only_local_repositories_are_registrable() {
        assert!(repo_class_refusal("r", "local").is_none());
        assert_eq!(
            repo_class_refusal("v", "virtual").unwrap().code,
            "VIRTUAL_REPO_NOT_SUPPORTED"
        );
        assert_eq!(
            repo_class_refusal("m", "remote").unwrap().code,
            "UNSUPPORTED_REPO_TYPE"
        );
    }

    fn tgz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(enc);
        for (path, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, path, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn package_name_comes_from_the_package_json() {
        let t = tgz(&[
            ("package/index.js", b"x"),
            (
                "package/package.json",
                br#"{"name":"@s/srv","version":"1.0.0"}"#,
            ),
        ]);
        assert_eq!(package_name(&t).as_deref(), Some("@s/srv"));
        let nested = tgz(&[("package/lib/package.json", br#"{"name":"inner"}"#)]);
        assert_eq!(package_name(&nested), None);
        assert_eq!(package_name(b"not a tarball"), None);
        assert_eq!(fallback_name("srv/1.0.0/srv-1.0.0.tgz", "1.0.0"), "srv");
        assert_eq!(fallback_name("srv/1.0.0/srv.tgz", "1.0.0"), "srv");
    }

    #[test]
    fn targets_below_the_route() {
        let c = super::super::ml::CUSTOM_SERVER;
        assert_eq!(target(c), Target::Collection);
        assert_eq!(target(&format!("{c}/")), Target::Collection);
        assert_eq!(target(&format!("{c}/srv")), Target::Server("srv"));
        assert_eq!(target(&format!("{c}/srv/x")), Target::Unknown);
        assert_eq!(target(&format!("{c}x")), Target::Unknown);
    }

    #[test]
    fn strip_values_walks_nested_documents() {
        let mut v = json!({"a": [{"mcpInputDetails": {"name": "n", "value": "v"}}],
            "b": {"mcpInput": {"mcpInputDetails": {"value": 1}}}, "value": "kept"});
        strip_values(&mut v);
        assert_eq!(
            v,
            json!({"a": [{"mcpInputDetails": {"name": "n"}}],
                "b": {"mcpInput": {"mcpInputDetails": {}}}, "value": "kept"})
        );
    }

    #[tokio::test]
    async fn refusals_answer_code_and_message() {
        let resp = bad("ARTIFACT_NOT_FOUND", "gone").into_response();
        let (status, ctype, body) = crate::compat::later::edge::tests::parts(resp).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(ctype.as_deref(), Some("application/json"));
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            json!({"code": "ARTIFACT_NOT_FOUND", "message": "gone"})
        );
    }

    #[tokio::test]
    async fn register_list_and_remove_round_trip() {
        let Some(iso) = crate::testing::try_isolated_pool().await else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let state = crate::api::handlers::test_db_helpers::build_state(
            iso.pool.clone(),
            dir.path().to_str().unwrap(),
        );
        let admin =
            crate::api::handlers::test_db_helpers::admin_auth(uuid::Uuid::new_v4(), "admin");
        let body = remote(
            "srv-rt",
            "https://example.invalid/mcp",
            HTTP,
            json!([hdr("K")]),
        );
        let resp = register(&state, &admin, &body).await;
        assert_eq!(resp.status(), StatusCode::CREATED);
        let resp = register(&state, &admin, &body).await;
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let (_, _, listed) = crate::compat::later::edge::tests::parts(list(&state).await).await;
        assert!(
            listed.contains("srv-rt") && !listed.contains("s3cret"),
            "{listed}"
        );
        assert_eq!(one(&state, "srv-rt").await.status(), StatusCode::OK);
        assert_eq!(remove(&state, "srv-rt").await.status(), StatusCode::OK);
        assert_eq!(
            remove(&state, "srv-rt").await.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(one(&state, "srv-rt").await.status(), StatusCode::NOT_FOUND);
        // A refused body stores nothing.
        let mut docker = body;
        docker["mcpServerInfo"]["type"] = json!("docker");
        assert_eq!(
            register(&state, &admin, &docker).await.status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(one(&state, "srv-rt").await.status(), StatusCode::NOT_FOUND);
    }
}
