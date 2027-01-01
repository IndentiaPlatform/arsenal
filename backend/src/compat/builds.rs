//! The build-info API (PLAN phase 4, REQ-CLI-033..038):
//!
//! - `PUT    /artifactory/api/build` publishes a build-info (`204`);
//! - `GET    /artifactory/api/build` lists build names;
//! - `GET    /artifactory/api/build/<name>` lists its numbers, newest first;
//! - `GET    /artifactory/api/build/<name>/<number>` returns `{buildInfo}`;
//! - `DELETE /artifactory/api/build/<name>?buildNumbers=&artifacts=&deleteAll=`;
//! - `POST   /artifactory/api/build/promote/<name>/<number>`.
//!
//! The build-info JSON is kept as sent in `compat_build_info`; a build whose
//! number is a 32-bit integer is also linked into the fork's `builds` /
//! `build_artifacts` through [`BuildService`], so the fork's own UI and the
//! AQL build criteria see it. Artifacts are never touched behind the native
//! layers' back: promotion runs the copy/move API ([`copy::serve`]) and
//! `artifacts=1` an internal content `DELETE`, both as the caller.
//!
//! The routes are dispatched from [`super::content`] because promotion and
//! artifact deletion need the native router; the caller is resolved here.

use axum::{
    body::Body,
    extract::Request,
    http::{header, request::Parts, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use chrono::{DateTime, FixedOffset, Utc};
use futures::StreamExt;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::access_tokens::presented_secret;
use super::auth::CompatAuthState;
use super::content::copy;
use super::content::deploy::{self, CloneParts, Properties};
use super::content::policy::ant_match;
use super::error::ArtifactoryError;
use super::events::build as build_events;
use super::security::permissions::{Section, Target as PermissionTarget};
use crate::api::middleware::auth::{
    extract_token, try_resolve_auth_outcome, AuthExtension, AuthOutcome,
};
use crate::api::SharedState;
use crate::models::access_scope::AccessScope;
use crate::models::repository::RepositoryVisibility;
use crate::services::build_service::{BuildArtifactInput, BuildService, CreateBuildInput};

/// Largest build-info body accepted.
const BODY_CAP: usize = 32 * 1024 * 1024;
/// Upper bound of the builds one listing returns.
const LIST_CAP: i64 = 100_000;

type ApiResult<T> = std::result::Result<T, Response>;

// ------------------------------------------------------------------ pure ----

/// What an `api/build...` path names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// `api/build`.
    Root,
    /// `api/build/<name>`.
    Name(String),
    /// `api/build/<name>/<number>`.
    Number(String, String),
    /// `api/build/promote/<name>/<number>` (only for `POST`).
    Promote(String, String),
}

fn decode(segment: &str) -> String {
    urlencoding::decode(segment)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| segment.to_string())
}

/// Parse the part of the path after `api/build`. Names and numbers arrive
/// percent-encoded, one segment each (REQ-CLI-036).
pub fn parse_target(method: &Method, rest: &str) -> Option<Target> {
    let rest = rest.trim_matches('/');
    if rest.is_empty() {
        return Some(Target::Root);
    }
    let segments: Vec<String> = rest.split('/').map(decode).collect();
    if segments.iter().any(String::is_empty) {
        return None;
    }
    match segments.as_slice() {
        [p, n, r] if p == "promote" && method == Method::POST => {
            Some(Target::Promote(n.clone(), r.clone()))
        }
        [n] => Some(Target::Name(n.clone())),
        [n, r] => Some(Target::Number(n.clone(), r.clone())),
        _ => None,
    }
}

/// A build number as Artifactory treats it: a string, also when the client
/// sent a JSON number.
fn number_of(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Parse `started`: `2026-11-20T16:38:37.445+0100` (what the CLI sends) or
/// RFC 3339.
pub fn parse_started(s: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z")
        .or_else(|_| DateTime::parse_from_rfc3339(s))
        .ok()
}

/// A timestamp in the build-info format.
pub fn iso(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3f%z").to_string()
}

/// A validated build-info document.
#[derive(Debug, Clone)]
pub struct Published {
    pub name: String,
    pub number: String,
    pub started: DateTime<Utc>,
    pub body: Value,
}

/// Message of a build-info without name, number or `started`.
pub const MISSING_KEY: &str = "Build info must contain build name, number and started timestamp";

/// Validate a `PUT api/build` body (REQ-CLI-033): an object with `name`,
/// `number` and `started` (REQ-AF-BUILDS-001); `modules` (when present) an
/// array of objects. `number` is stored as a string.
pub fn validate(body: &[u8], _now: DateTime<Utc>) -> Result<Published, String> {
    let mut v: Value =
        serde_json::from_slice(body).map_err(|e| format!("Invalid build-info JSON: {e}"))?;
    let obj = v
        .as_object_mut()
        .ok_or_else(|| "Build-info must be a JSON object".to_string())?;
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Build name is required".to_string())?
        .to_string();
    let number =
        number_of(obj.get("number")).ok_or_else(|| "Build number is required".to_string())?;
    if name.len() > 1024 || number.len() > 1024 {
        return Err("Build name or number is too long".to_string());
    }
    if let Some(m) = obj.get("modules") {
        let ok = m.is_null()
            || m.as_array()
                .is_some_and(|a| a.iter().all(|x| x.is_object() && artifacts_ok(x)));
        if !ok {
            return Err("Build-info 'modules' must be an array of modules".to_string());
        }
    }
    let started = match obj.get("started").and_then(Value::as_str) {
        Some(s) => parse_started(s)
            .map(|t| t.with_timezone(&Utc))
            .ok_or_else(|| format!("Invalid build start time '{s}'"))?,
        None => return Err(MISSING_KEY.to_string()),
    };
    obj.insert("number".into(), Value::String(number.clone()));
    obj.insert("name".into(), Value::String(name.clone()));
    Ok(Published {
        name,
        number,
        started,
        body: v,
    })
}

fn artifacts_ok(module: &Value) -> bool {
    ["artifacts", "dependencies"]
        .iter()
        .all(|k| match module.get(*k) {
            None | Some(Value::Null) => true,
            Some(Value::Array(a)) => a.iter().all(Value::is_object),
            _ => false,
        })
}

/// One artifact a build-info lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRef {
    pub module: Option<String>,
    pub name: String,
    pub path: Option<String>,
    pub repo: Option<String>,
    pub sha1: Option<String>,
    pub sha256: Option<String>,
}

/// The artifacts of every module of a build-info.
pub fn artifacts(body: &Value) -> Vec<ArtifactRef> {
    let s = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let mut out = Vec::new();
    for m in body
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for a in m
            .get("artifacts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let path = s(a, "path").map(|p| p.trim_matches('/').to_string());
            let name = s(a, "name").or_else(|| {
                path.as_deref()
                    .map(|p| p.rsplit('/').next().unwrap_or(p).into())
            });
            let Some(name) = name else { continue };
            out.push(ArtifactRef {
                module: s(m, "id"),
                name,
                path,
                repo: s(a, "originalDeploymentRepo"),
                sha1: s(a, "sha1").map(|x| x.to_ascii_lowercase()),
                sha256: s(a, "sha256").map(|x| x.to_ascii_lowercase()),
            });
        }
    }
    out
}

/// The distinct `originalDeploymentRepo` values of a build's artifacts.
pub fn artifact_repos(body: &Value) -> Vec<String> {
    let mut keys: Vec<String> = artifacts(body).into_iter().filter_map(|a| a.repo).collect();
    keys.sort();
    keys.dedup();
    keys
}

/// `body` with only the module artifacts whose `originalDeploymentRepo`
/// `keep` admits (review 2026-11-24b, item 20: a repository-restricted token
/// reads no repository, path or checksum outside its list). `keep` gets
/// `None` for an artifact that names no repository.
pub fn confine_artifacts(mut body: Value, keep: impl Fn(Option<&str>) -> bool) -> Value {
    let modules = body.get_mut("modules").and_then(Value::as_array_mut);
    for m in modules.into_iter().flatten() {
        if let Some(list) = m.get_mut("artifacts").and_then(Value::as_array_mut) {
            list.retain(|a| {
                keep(
                    a.get("originalDeploymentRepo")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|r| !r.is_empty()),
                )
            });
        }
    }
    body
}

/// The fork's `builds` row for a published build, when its number fits.
pub fn native_input(p: &Published, created_by: Uuid) -> Option<CreateBuildInput> {
    let number: i32 = p.number.parse().ok().filter(|n| *n >= 0)?;
    if p.name.len() > 255 {
        return None;
    }
    let s = |k: &str| p.body.get(k).and_then(Value::as_str).map(str::to_string);
    let agent = p
        .body
        .get("agent")
        .and_then(|a| a.get("name"))
        .and_then(Value::as_str)
        .map(|n| n.chars().take(255).collect());
    let vcs = p
        .body
        .get("vcs")
        .and_then(Value::as_array)
        .and_then(|a| a.first());
    let vcs_s = |k: &str| vcs.and_then(|v| v.get(k)).and_then(Value::as_str);
    Some(CreateBuildInput {
        name: p.name.clone(),
        build_number: number,
        agent,
        started_at: Some(p.started),
        vcs_url: vcs_s("url").map(str::to_string),
        vcs_revision: vcs_s("revision").map(|r| r.chars().take(255).collect()),
        vcs_branch: vcs_s("branch").map(|b| b.chars().take(255).collect()),
        vcs_message: vcs_s("message").map(str::to_string),
        metadata: Some(json!({"source": "artifactory-build-info", "url": s("url")})),
        created_by: Some(created_by),
    })
}

/// The `build_artifacts` rows of a build: artifacts with a SHA-256 only (the
/// column is required).
pub fn native_artifacts(list: &[ArtifactRef]) -> Vec<BuildArtifactInput> {
    list.iter()
        .filter_map(|a| {
            let sha = a.sha256.clone().filter(|s| s.len() == 64)?;
            Some(BuildArtifactInput {
                module_name: a.module.clone().map(|m| m.chars().take(255).collect()),
                name: a.name.chars().take(255).collect(),
                path: a.path.clone().unwrap_or_else(|| a.name.clone()),
                checksum_sha256: sha,
                size_bytes: 0,
            })
        })
        .collect()
}

fn seg(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

/// `GET api/build` (REQ-CLI-034): one entry per name, `rows` = (name,
/// last started).
pub fn names_body(base: &str, rows: &[(String, String)]) -> Value {
    let builds: Vec<Value> = rows
        .iter()
        .map(|(n, t)| json!({"uri": format!("/{}", seg(n)), "lastStarted": t}))
        .collect();
    json!({"builds": builds, "uri": format!("{base}/api/build")})
}

/// `GET api/build/<name>` (REQ-CLI-035): `rows` newest first.
pub fn numbers_body(base: &str, name: &str, rows: &[(String, String)]) -> Value {
    let numbers: Vec<Value> = rows
        .iter()
        .map(|(r, t)| json!({"uri": format!("/{}", seg(r)), "started": t}))
        .collect();
    json!({
        "buildsNumbers": numbers,
        "uri": format!(
            "{base}/api/build/{}?{}",
            seg(name),
            super::build_runs::build_repo_query()
        ),
    })
}

/// `GET api/build/<name>/<number>` (REQ-CLI-036).
pub fn info_body(base: &str, name: &str, number: &str, body: Value) -> Value {
    json!({
        "buildInfo": body,
        "uri": format!(
            "{base}/api/build/{}/{}?{}",
            seg(name),
            seg(number),
            super::build_runs::build_repo_query()
        ),
    })
}

/// The started time a listing reports: the client's own string, else ours.
pub(crate) fn started_text(body: &Value, started: DateTime<Utc>) -> String {
    body.get("started")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| iso(started))
}

/// The `DELETE api/build/<name>` parameters (REQ-CLI-037).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeleteRequest {
    pub numbers: Vec<String>,
    pub artifacts: bool,
    pub all: bool,
}

fn flag(v: Option<&String>) -> bool {
    v.is_some_and(|v| matches!(decode(v).trim(), "1" | "true" | "TRUE" | "True"))
}

pub fn delete_request(query: &[(String, Option<String>)]) -> DeleteRequest {
    let get = |k: &str| {
        query
            .iter()
            .find(|(q, _)| q == k)
            .and_then(|(_, v)| v.as_ref())
    };
    DeleteRequest {
        numbers: get("buildNumbers")
            .map(|v| {
                v.split(',')
                    .map(|s| decode(&s.replace('+', " ")).trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        artifacts: flag(get("artifacts")),
        all: flag(get("deleteAll")),
    }
}

/// A `POST api/build/promote` body (REQ-CLI-038).
#[derive(Debug, Clone, PartialEq)]
pub struct Promotion {
    pub status: Option<String>,
    pub comment: Option<String>,
    pub ci_user: Option<String>,
    pub target: Option<String>,
    /// `Some(true)` copy, `Some(false)` move, `None` no artifact operation
    /// requested (`copy` absent and no target).
    pub copy: Option<bool>,
    pub dry_run: bool,
    pub fail_fast: bool,
    pub properties: Properties,
}

pub fn promotion(body: &[u8]) -> Result<Promotion, String> {
    let v: Value = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Object(Map::new())
    } else {
        serde_json::from_slice(body).map_err(|e| format!("Invalid promotion request: {e}"))?
    };
    let obj = v
        .as_object()
        .ok_or_else(|| "Promotion request must be a JSON object".to_string())?;
    let s = |k: &str| {
        obj.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let b = |k: &str| obj.get(k).and_then(Value::as_bool);
    let target = s("targetRepo");
    let copy = match (b("copy"), obj.contains_key("copy"), &target) {
        (Some(c), _, _) => Some(c),
        (None, true, _) => Some(false),
        (None, false, Some(_)) => Some(false),
        (None, false, None) => None,
    };
    if copy.is_some() && target.is_none() {
        return Err("Promotion requires a 'targetRepo' to copy or move to".to_string());
    }
    let mut properties: Properties = Vec::new();
    if let Some(p) = obj.get("properties").filter(|p| !p.is_null()) {
        let map = p
            .as_object()
            .ok_or_else(|| "Promotion 'properties' must be an object".to_string())?;
        for (k, vals) in map {
            let values: Vec<String> = match vals {
                Value::Array(a) => a
                    .iter()
                    .map(|x| x.as_str().map(str::to_string).unwrap_or(x.to_string()))
                    .collect(),
                Value::String(s) => vec![s.clone()],
                other => vec![other.to_string()],
            };
            properties.push((k.clone(), values));
        }
    }
    Ok(Promotion {
        status: s("status"),
        comment: s("comment"),
        ci_user: s("ciUser"),
        target,
        copy,
        dry_run: b("dryRun").unwrap_or(false),
        fail_fast: b("failFast").unwrap_or(true),
        properties,
    })
}

/// The `statuses[]` entry a promotion appends.
pub fn status_entry(p: &Promotion, user: &str, now: DateTime<Utc>) -> Value {
    let mut e = Map::new();
    e.insert(
        "status".into(),
        json!(p.status.clone().unwrap_or_else(|| "promoted".into())),
    );
    if let Some(c) = &p.comment {
        e.insert("comment".into(), json!(c));
    }
    if let Some(r) = &p.target {
        e.insert("repository".into(), json!(r));
    }
    e.insert("timestamp".into(), json!(iso(now)));
    e.insert("timestampDate".into(), json!(now.timestamp_millis()));
    e.insert("user".into(), json!(user));
    if let Some(c) = &p.ci_user {
        e.insert("ciUser".into(), json!(c));
    }
    Value::Object(e)
}

/// The note of a promotion without `targetRepo` (REQ-AF-BUILDS-011): the
/// status is recorded, no artifact is copied or moved.
pub fn relocation_skipped() -> Value {
    json!({
        "level": "INFO",
        "message": "No target repository was specified: artifact relocation was skipped, \
                    only the build status was recorded"
    })
}

/// Append `entry` to `body.statuses`.
pub fn with_status(mut body: Value, entry: Value) -> Value {
    if let Some(obj) = body.as_object_mut() {
        match obj.get_mut("statuses") {
            Some(Value::Array(a)) => a.push(entry),
            _ => {
                obj.insert("statuses".into(), Value::Array(vec![entry]));
            }
        }
    }
    body
}

/// Whether `user` may change a build created by `owner`: instance-wide
/// administrators always (a repository-restricted admin token is not one),
/// everyone else only their own builds (as the native build API,
/// GHSA-mvmh-g8wm-r3cp). A build without a recorded creator is admin-only.
pub fn may_change(user: &AuthExtension, owner: Option<Uuid>) -> bool {
    super::auth::is_unscoped_admin(user) || owner == Some(user.user_id)
}

/// Whether a promotion with these `notes` records its status: only when no
/// copy or move failed (review 2026-11-24b, item 12).
pub fn status_recorded(notes: &[Value]) -> bool {
    !notes.iter().any(|n| n["level"] == "ERROR")
}

/// Who may read which builds (review 2026-11-23, finding 4): an
/// instance-wide administrator every build, anyone else the builds they
/// published and those a permission target's `build` section gives them
/// `read` (or `manage`) on. The section's patterns are matched against
/// `<name>/<number>` (Artifactory's `buildName/**` form) and against the
/// bare build name.
#[derive(Debug, Clone, Default)]
pub struct BuildViewer {
    pub user_id: Uuid,
    pub admin: bool,
    /// The `build` sections that grant the caller read.
    pub sections: Vec<Section>,
}

impl BuildViewer {
    /// The viewer of `user`, given every permission target and the
    /// principal names (`users`, `groups`) the caller acts as.
    pub fn new(
        user: &AuthExtension,
        targets: &[PermissionTarget],
        users: &[String],
        groups: &[String],
    ) -> Self {
        let sections = targets
            .iter()
            .filter_map(|t| t.sections.get("build"))
            .filter(|s| {
                s.actions_of(users, groups)
                    .iter()
                    .any(|a| a == "read" || a == "manage")
            })
            .cloned()
            .collect();
        BuildViewer {
            user_id: user.user_id,
            admin: super::auth::is_unscoped_admin(user),
            sections,
        }
    }

    /// Whether the caller may read build `name`/`number` created by `owner`.
    pub fn sees(&self, name: &str, number: &str, owner: Option<Uuid>) -> bool {
        if self.admin || owner == Some(self.user_id) {
            return true;
        }
        let full = format!("{name}/{number}");
        self.sections.iter().any(|s| {
            let candidates = [name, full.as_str()];
            candidates
                .iter()
                .any(|c| s.include.iter().any(|p| ant_match(p, c)))
                && !candidates
                    .iter()
                    .any(|c| s.exclude.iter().any(|p| ant_match(p, c)))
        })
    }
}

/// The token scope a build request needs before any entitlement check:
/// publishing and promoting write, deleting deletes, reads need nothing
/// beyond authentication.
fn required_scope(method: &Method, target: &Target) -> Option<&'static str> {
    match (method, target) {
        (&Method::DELETE, _) => Some("delete:artifacts"),
        (&Method::GET, _) | (&Method::HEAD, _) => None,
        _ => Some("write:artifacts"),
    }
}

// --------------------------------------------------------------- handler ----

pub(crate) fn refuse(status: StatusCode, message: impl Into<String>) -> Response {
    ArtifactoryError::new(status, message).into_response()
}

pub(crate) fn db_err(e: arsenal_store::Error) -> Response {
    tracing::warn!(error = %e, "build-info query failed");
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Build-info storage error",
    )
}

pub(crate) fn text(status: StatusCode, body: String) -> Response {
    let mut r = (status, body).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r
}

pub(crate) async fn caller(
    auth: &CompatAuthState,
    request: &mut Request,
) -> ApiResult<AuthExtension> {
    let path = request.uri().path().to_string();
    match try_resolve_auth_outcome(&auth.auth_service, extract_token(request), true).await {
        AuthOutcome::Resolved(user) => Ok(user),
        outcome => Err(super::npm_api::refusal(&path, outcome)),
    }
}

pub(crate) async fn read_body(body: Body) -> ApiResult<Vec<u8>> {
    let mut stream = body.into_data_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| refuse(StatusCode::BAD_REQUEST, "Unreadable body"))?;
        if buf.len() + chunk.len() > BODY_CAP {
            return Err(refuse(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Build-info body is too large",
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// `/artifactory/api/build...`; `rest` is the raw path after `api/build`.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    mut request: Request,
    rest: &str,
) -> Response {
    let user = match caller(auth, &mut request).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    let method = request.method().clone();
    let Some(target) = parse_target(&method, rest) else {
        return refuse(StatusCode::NOT_FOUND, "Not Found");
    };
    if let Some(scope) = required_scope(&method, &target) {
        if !user.has_scope(scope) {
            return refuse(
                StatusCode::FORBIDDEN,
                format!("The token does not carry the {scope} scope"),
            );
        }
    }
    let base = super::repos::handlers::artifactory_base(request.headers(), request.uri());
    if let Some(k) = super::later::project_builds::project_of(request.uri().query()) {
        return super::later::project_builds::serve(state, &user, &base, &target, &k, request)
            .await; // H11 (wave rest)
    }
    let result = match (&method, target) {
        (&Method::PUT, Target::Root) | (&Method::POST, Target::Root) => {
            publish(state, auth, &user, request).await
        }
        (&Method::GET, Target::Root) => {
            match viewer(state, auth, &user, presented_secret(request.headers())).await {
                Ok(v) => list_names(state, &v, &base, recent_limit(request.uri().query())).await,
                Err(r) => Err(r),
            }
        }
        (&Method::GET, Target::Name(n)) => {
            match viewer(state, auth, &user, presented_secret(request.headers())).await {
                Ok(v) => list_numbers(state, &v, &base, &n).await,
                Err(r) => Err(r),
            }
        }
        (&Method::GET, Target::Number(n, r)) => {
            match viewer(state, auth, &user, presented_secret(request.headers())).await {
                Ok(v) => {
                    let q = super::storage::parse_query(request.uri().query());
                    match super::build_runs::started_param(&q) {
                        Ok(started) => get_info(state, &v, &user, &base, (&n, &r), started).await,
                        Err(m) => Err(refuse(StatusCode::BAD_REQUEST, m)),
                    }
                }
                Err(e) => Err(e),
            }
        }
        (&Method::DELETE, Target::Name(n)) => delete(state, auth, native, &user, request, &n).await,
        (&Method::POST, Target::Promote(n, r)) => {
            promote(state, auth, native, &user, request, &n, &r).await
        }
        (m, _) => Err(refuse(
            StatusCode::METHOD_NOT_ALLOWED,
            format!("Method {m} is not allowed here"),
        )),
    };
    result.unwrap_or_else(|r| r)
}

async fn owner_of(
    state: &SharedState,
    name: &str,
    number: &str,
) -> ApiResult<Option<Option<Uuid>>> {
    arsenal_store::query_scalar(arsenal_store::AssertSqlSafe(format!(
        "SELECT created_by FROM compat_build_info WHERE name = $1 AND number = $2 {}",
        super::build_runs::LATEST_FIRST
    )))
    .bind(name)
    .bind(number)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)
}

async fn publish(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    request: Request,
) -> ApiResult<Response> {
    let secret = presented_secret(request.headers());
    let origin = build_events::origin(request.headers(), request.uri());
    let body = read_body(request.into_body()).await?;
    let p = validate(&body, Utc::now()).map_err(|m| refuse(StatusCode::BAD_REQUEST, m))?;
    let p = register(state, auth, user, secret, p).await?;
    let run = super::build_runs::Run {
        name: &p.name,
        number: &p.number,
        started: p.started,
        body: &p.body,
        build_id: None,
        created_by: user.user_id,
    };
    super::build_runs::mirror(state, &run).await;
    // REQ-INTEGRATIONS-010: `build.uploaded` for subscribed webhooks.
    let runs = [(p.number.clone(), p.body.clone())];
    build_events::raise(state, user, &origin, "uploaded", &p.name, &runs).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Register a validated run as `user` (also the deploy of a build-info file,
/// REQ-AF-BUILDS-025): the overwrite rules, the native twin and the stored
/// row. Returns the stamped run; storing its file is the caller's business.
pub(crate) async fn register(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    secret: Option<String>,
    mut p: Published,
) -> ApiResult<Published> {
    p.body = super::build_runs::stamp(p.body, &user.username);
    if let Some(owner) = owner_of(state, &p.name, &p.number).await? {
        // A build the caller cannot read is answered as reads answer it,
        // never by a refusal that names it (review 2026-11-24b, item 19).
        let seen_by = viewer(state, auth, user, secret).await?;
        if !seen_by.sees(&p.name, &p.number, owner) {
            return Err(no_build(&p.name, &p.number));
        }
        if !may_change(user, owner) {
            return Err(refuse(
                StatusCode::FORBIDDEN,
                format!(
                    "User '{}' may not overwrite build {}/{}",
                    user.username, p.name, p.number
                ),
            ));
        }
    }
    // A re-publish replaces the build and its native twin.
    unlink_native(state, &[(p.name.clone(), p.number.clone())]).await?;
    let build_id = link_native(state, &p, user.user_id).await;
    let run = super::build_runs::Run {
        name: &p.name,
        number: &p.number,
        started: p.started,
        body: &p.body,
        build_id,
        created_by: user.user_id,
    };
    super::build_runs::upsert(&state.db, &run)
        .await
        .map_err(db_err)?;
    Ok(p)
}

/// Best effort: the fork's `builds` row for `p`. The build-info row is the
/// source of truth, so a failure here only costs the native view.
async fn link_native(state: &SharedState, p: &Published, user: Uuid) -> Option<Uuid> {
    let input = native_input(p, user)?;
    let service = BuildService::new(state.db.clone());
    let build = match service.create(input).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, build = %p.name, "native build row not created");
            return None;
        }
    };
    let finished = arsenal_store::query(
        "UPDATE builds SET status = 'success', finished_at = started_at, \
         duration_ms = $2 WHERE id = $1",
    )
    .bind(build.id)
    .bind(p.body.get("durationMillis").and_then(Value::as_i64))
    .execute(&state.db)
    .await;
    if let Err(e) = finished {
        tracing::warn!(error = %e, "native build status not set");
    }
    let rows = native_artifacts(&artifacts(&p.body));
    if !rows.is_empty() {
        if let Err(e) = service.add_artifacts(build.id, rows).await {
            tracing::warn!(error = %e, build = %p.name, "native build artifacts not linked");
        }
    }
    Some(build.id)
}

/// Remove the native twins of the given builds.
pub(crate) async fn unlink_native(
    state: &SharedState,
    builds: &[(String, String)],
) -> ApiResult<()> {
    for (name, number) in builds {
        arsenal_store::query(
            "DELETE FROM builds WHERE id IN (SELECT build_id FROM compat_build_info \
             WHERE name = $1 AND number = $2 AND build_id IS NOT NULL)",
        )
        .bind(name)
        .bind(number)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    }
    Ok(())
}

fn json_response(v: Value) -> Response {
    Json(v).into_response()
}

/// The caller's [`BuildViewer`]: the permission targets and the principal
/// names it acts as (a group-narrowed token holds only its groups' grants,
/// as on the content paths). AQL build criteria use it too (R33).
pub(crate) async fn viewer(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    secret: Option<String>,
) -> ApiResult<BuildViewer> {
    if super::auth::is_unscoped_admin(user) {
        return Ok(BuildViewer::new(user, &[], &[], &[]));
    }
    let targets = super::security::permissions::load_targets(&state.db)
        .await
        .map_err(IntoResponse::into_response)?;
    if !targets.iter().any(|t| t.sections.contains_key("build")) {
        return Ok(BuildViewer::new(user, &[], &[], &[]));
    }
    let mut groups = super::content::access::group_names(state, user.user_id).await;
    let narrowed = match secret {
        Some(secret) => {
            super::access_tokens::narrowed_groups(&state.db, &auth.auth_service, &secret).await
        }
        None => None,
    };
    let users = match narrowed {
        Some(only) => {
            groups.retain(|g| only.contains(g));
            Vec::new()
        }
        None => vec![user.username.clone()],
    };
    Ok(BuildViewer::new(user, &targets, &users, &groups))
}

/// Build rows as `(name, number, body, started, created_by)`.
type BuildRow = (String, String, Value, DateTime<Utc>, Option<Uuid>);

/// The latest visible number of each build name, in name order.
pub fn latest_visible(viewer: &BuildViewer, rows: Vec<BuildRow>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (name, number, body, started, owner) in rows {
        if out.last().is_some_and(|(n, _)| *n == name) || !viewer.sees(&name, &number, owner) {
            continue;
        }
        out.push((name, started_text(&body, started)));
    }
    out
}

/// Opt-in to a bounded, newest-first listing without changing existing clients.
pub(crate) fn recent_limit(query: Option<&str>) -> Option<usize> {
    url::form_urlencoded::parse(query?.as_bytes())
        .find(|(key, _)| key == "recent")
        .map(|(_, value)| value.parse::<usize>().unwrap_or(5).clamp(1, 25))
}

async fn list_names(
    state: &SharedState,
    viewer: &BuildViewer,
    base: &str,
    recent: Option<usize>,
) -> ApiResult<Response> {
    if let Some(limit) = recent {
        let rows = state
            .db
            .recent_builds(None, limit, |name, number, owner| {
                viewer.sees(name, number, owner)
            })
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|(name, started)| (name, iso(started)))
            .collect::<Vec<_>>();
        return Ok(json_response(names_body(base, &rows)));
    }
    let rows: Vec<BuildRow> = arsenal_store::query_as(
        "SELECT name, number, body, started, created_by FROM compat_build_info \
         ORDER BY name, started DESC, created_at DESC LIMIT $1",
    )
    .bind(LIST_CAP)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(json_response(names_body(
        base,
        &latest_visible(viewer, rows),
    )))
}

async fn list_numbers(
    state: &SharedState,
    viewer: &BuildViewer,
    base: &str,
    name: &str,
) -> ApiResult<Response> {
    let rows: Vec<(String, Value, DateTime<Utc>, Option<Uuid>)> = arsenal_store::query_as(
        "SELECT number, body, started, created_by FROM compat_build_info WHERE name = $1 \
         ORDER BY started DESC, created_at DESC LIMIT $2",
    )
    .bind(name)
    .bind(LIST_CAP)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    // A build the caller may not read is reported as absent, not forbidden.
    let rows: Vec<(String, String)> = rows
        .into_iter()
        .filter(|(r, _, _, owner)| viewer.sees(name, r, *owner))
        .map(|(r, b, t, _)| (r, started_text(&b, t)))
        .collect();
    if rows.is_empty() {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!("No build was found for build name: {name}"),
        ));
    }
    Ok(json_response(numbers_body(base, name, &rows)))
}

pub(crate) fn no_build(name: &str, number: &str) -> Response {
    refuse(
        StatusCode::NOT_FOUND,
        format!("No build was found for build name: {name}, build number: {number}"),
    )
}

async fn get_info(
    state: &SharedState,
    viewer: &BuildViewer,
    user: &AuthExtension,
    base: &str,
    (name, number): (&str, &str),
    started: Option<DateTime<Utc>>,
) -> ApiResult<Response> {
    let missing = || match started {
        Some(t) => refuse(
            StatusCode::NOT_FOUND,
            format!(
                "No build was found for build name: {name}, build number: {number}, \
                 build started: {}",
                iso(t)
            ),
        ),
        None => no_build(name, number),
    };
    let (body, owner) = super::build_runs::load(&state.db, name, number, started)
        .await
        .map_err(db_err)?
        .ok_or_else(missing)?;
    if !viewer.sees(name, number, owner) {
        return Err(super::later::build_perms::read_refusal(&user.username)); // H28 (wave rest)
    }
    let body = confined(state, user, body).await?;
    Ok(json_response(info_body(base, name, number, body)))
}

/// `body` as `user` may read it: every caller but an unrestricted admin sees
/// only the artifacts of repositories it may read (R37: not only
/// repository-restricted tokens).
pub(crate) async fn confined(
    state: &SharedState,
    user: &AuthExtension,
    body: Value,
) -> ApiResult<Value> {
    let mut bodies = confined_all(state, user, vec![body]).await?;
    Ok(bodies.pop().unwrap_or(Value::Null))
}

/// [`confined`] for many records at once, with one repository lookup (an
/// AQL build query loads up to thousands of runs; M4 of the wave-core
/// review).
pub(crate) async fn confined_all(
    state: &SharedState,
    user: &AuthExtension,
    bodies: Vec<Value>,
) -> ApiResult<Vec<Value>> {
    if !confines_artifacts(user) {
        return Ok(bodies);
    }
    let mut keys: Vec<String> = bodies.iter().flat_map(artifact_repos).collect();
    keys.sort();
    keys.dedup();
    let known: Vec<(String, Uuid, RepositoryVisibility)> =
        arsenal_store::query_as("SELECT key, id, visibility FROM repositories WHERE key = ANY($1)")
            .bind(&keys)
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?;
    let candidates: Vec<_> = known.iter().map(|(_, id, v)| (*id, *v)).collect();
    let readable: std::collections::HashSet<Uuid> =
        super::auth::readable_repo_ids(state, Some(user), &candidates)
            .await
            .map_err(IntoResponse::into_response)?
            .into_iter()
            .collect();
    let allowed: std::collections::HashSet<String> = known
        .into_iter()
        .filter(|(_, id, _)| readable.contains(id))
        .map(|(k, ..)| k)
        .collect();
    Ok(bodies
        .into_iter()
        .map(|b| confine_artifacts(b, |repo| repo.is_some_and(|r| allowed.contains(r))))
        .collect())
}

/// Whether a build read confines its artifact lists to the caller's readable
/// repositories: for everyone but an admin with an unrestricted token (R37).
pub fn confines_artifacts(user: &AuthExtension) -> bool {
    !(user.is_admin && matches!(user.allowed_repo_ids, AccessScope::Admin))
}

/// An internal request with the caller's identity and headers.
fn internal(parts: &Parts, method: Method, uri: &str) -> Request {
    let mut p = parts.clone_without_body();
    p.method = method;
    p.uri = uri
        .parse()
        .unwrap_or_else(|_| "/artifactory/".parse().expect("static uri"));
    for h in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::TRANSFER_ENCODING,
        header::EXPECT,
    ] {
        p.headers.remove(h);
    }
    Request::from_parts(p, Body::empty())
}

fn encode_path(path: &str) -> String {
    path.split('/').map(seg).collect::<Vec<_>>().join("/")
}

/// The stored files an artifact entry names: `originalDeploymentRepo` +
/// `path` when the client recorded them, else every live file at `path`
/// with the same checksum (as Artifactory finds build artifacts).
async fn locate(state: &SharedState, a: &ArtifactRef) -> ApiResult<Vec<(String, String)>> {
    let Some(path) = a.path.clone() else {
        return Ok(Vec::new());
    };
    if let Some(repo) = &a.repo {
        return Ok(vec![(repo.clone(), path)]);
    }
    if a.sha1.is_none() && a.sha256.is_none() {
        return Ok(Vec::new());
    }
    arsenal_store::query_as(
        "SELECT r.key, a.path FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         WHERE a.is_deleted = false AND a.path = $1 \
           AND (a.checksum_sha256 = $2 OR a.checksum_sha1::text = $3) \
         ORDER BY r.key LIMIT 100",
    )
    .bind(&path)
    .bind(a.sha256.as_deref().unwrap_or(""))
    .bind(a.sha1.as_deref().unwrap_or(""))
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

async fn delete(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    user: &AuthExtension,
    request: Request,
    name: &str,
) -> ApiResult<Response> {
    let q = super::storage::parse_query(request.uri().query());
    let req = delete_request(&q);
    let secret = presented_secret(request.headers());
    let (parts, _) = request.into_parts();
    delete_builds(state, auth, native, user, (&parts, secret), name, &req).await
}

/// One stored run as the discard paths see it.
pub(crate) struct StoredRun {
    pub number: String,
    pub started: DateTime<Utc>,
    pub body: Value,
    pub owner: Option<Uuid>,
}

/// The runs of `name` the caller can see, newest first, optionally only
/// those numbers (`None` = all).
pub(crate) async fn visible_runs(
    state: &SharedState,
    seen_by: &BuildViewer,
    name: &str,
    numbers: Option<&[String]>,
) -> ApiResult<Vec<StoredRun>> {
    let all = numbers.is_none();
    let numbers = numbers.unwrap_or(&[]);
    let rows: Vec<(String, DateTime<Utc>, Value, Option<Uuid>)> = arsenal_store::query_as(
        "SELECT number, started, body, created_by FROM compat_build_info \
         WHERE name = $1 AND ($2 OR number = ANY($3)) \
         ORDER BY started DESC, created_at DESC LIMIT $4",
    )
    .bind(name)
    .bind(all)
    .bind(numbers)
    .bind(LIST_CAP)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    // Builds the caller cannot read are absent to it (item 19).
    Ok(rows
        .into_iter()
        .filter(|(r, _, _, owner)| seen_by.sees(name, r, *owner))
        .map(|(number, started, body, owner)| StoredRun {
            number,
            started,
            body,
            owner,
        })
        .collect())
}

/// `DELETE api/build/<name>` and `POST api/build/delete` (REQ-CLI-037,
/// REQ-AF-BUILDS-009).
pub(crate) async fn delete_builds(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    user: &AuthExtension,
    (parts, secret): (&Parts, Option<String>),
    name: &str,
    req: &DeleteRequest,
) -> ApiResult<Response> {
    let seen_by = viewer(state, auth, user, secret).await?;
    let wanted = (!req.all).then_some(req.numbers.as_slice());
    let rows = visible_runs(state, &seen_by, name, wanted).await?;
    if rows.is_empty() {
        if req.all {
            return Ok(text(
                StatusCode::OK,
                format!("All builds for build name {name} were deleted successfully."),
            ));
        }
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!(
                "Not found: build name {name}, build numbers {}",
                req.numbers.join(",")
            ),
        ));
    }
    if rows.iter().any(|r| !may_change(user, r.owner)) {
        return Err(super::later::build_perms::delete_refusal(&user.username)); // H29 (wave rest)
    }
    let Discarded {
        numbers, failed, ..
    } = discard(state, auth, native, user, parts, name, rows, req.artifacts).await?;
    let mut msg = format!(
        "Successfully deleted builds of {name}: {}",
        numbers.join(",")
    );
    if !failed.is_empty() {
        msg.push_str(&format!(". Artifacts not deleted: {}", failed.join(", ")));
    }
    Ok(text(StatusCode::OK, msg))
}

/// What [`discard`] did.
#[derive(Debug, Default)]
pub(crate) struct Discarded {
    /// The numbers removed, each once.
    pub numbers: Vec<String>,
    /// The artifacts that could not be deleted, with the reason.
    pub failed: Vec<String>,
    /// The artifacts the removed runs list (with `with_artifacts`).
    pub listed: u64,
    /// The stored files deleted, and their total size.
    pub deleted: u64,
    pub bytes: i64,
}

/// Remove the given runs of `name` (and, with `with_artifacts`, the files
/// they list): every run must be changeable by the caller.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn discard(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    user: &AuthExtension,
    parts: &Parts,
    name: &str,
    rows: Vec<StoredRun>,
    with_artifacts: bool,
) -> ApiResult<Discarded> {
    if let Some(r) = rows.iter().find(|r| !may_change(user, r.owner)) {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            format!(
                "User '{}' may not delete build {name}/{}",
                user.username, r.number
            ),
        ));
    }
    let mut out = Discarded::default();
    let failed = &mut out.failed;
    if with_artifacts {
        let mut deletable = PublisherDeletes::default();
        for run in &rows {
            for a in artifacts(&run.body) {
                out.listed += 1;
                for (repo, path) in locate(state, &a).await? {
                    // The build names its artifacts, so a delete only follows
                    // them into repositories its publisher could delete from
                    // (review 2026-11-24b, item 22; R37: `delete`, not `write`).
                    if !deletable.allows(state, run.owner, &repo).await? {
                        failed.push(format!(
                            "{repo}/{path} (outside the publisher's repositories)"
                        ));
                        continue;
                    }
                    // Only the file the build-info describes: a path re-deployed
                    // since with other content is not this build's (R37).
                    let size = match stored_checksums(state, &repo, &path).await? {
                        None => continue,
                        Some((sha256, sha1, size))
                            if checksum_matches(&a, &sha256, sha1.as_deref()) =>
                        {
                            size
                        }
                        Some(_) => {
                            failed.push(format!(
                                "{repo}/{path} (checksum differs from the build-info)"
                            ));
                            continue;
                        }
                    };
                    let uri = format!("/artifactory/{}/{}", seg(&repo), encode_path(&path));
                    let del = internal(parts, Method::DELETE, &uri);
                    let r = super::content::content(
                        state,
                        auth,
                        native.clone(),
                        del,
                        &seg(&repo),
                        &encode_path(&path),
                    )
                    .await;
                    if r.status().is_success() {
                        out.deleted += 1;
                        out.bytes += size;
                    } else if r.status() != StatusCode::NOT_FOUND {
                        failed.push(format!("{repo}/{path} ({})", r.status().as_u16()));
                    }
                }
            }
        }
    }
    // A number with several runs is named once.
    for r in &rows {
        if !out.numbers.contains(&r.number) {
            out.numbers.push(r.number.clone());
        }
    }
    // REQ-INTEGRATIONS-010: `build.deleted` per discarded run (every delete
    // path: `DELETE api/build`, `POST api/build/delete`, retention, cleanup).
    let deleted: Vec<(String, Value)> = rows
        .iter()
        .map(|r| (r.number.clone(), r.body.clone()))
        .collect();
    let runs: Vec<(String, DateTime<Utc>)> =
        rows.into_iter().map(|r| (r.number, r.started)).collect();
    let runs = super::build_runs::delete_runs(&state.db, name, &runs)
        .await
        .map_err(db_err)?;
    super::build_runs::unmirror(state, name, &runs).await;
    let origin = build_events::origin(&parts.headers, &parts.uri);
    build_events::raise(state, user, &origin, "deleted", name, &deleted).await;
    Ok(out)
}

/// The checksums of the live file at `repo`/`path`, if there is one.
async fn stored_checksums(
    state: &SharedState,
    repo: &str,
    path: &str,
) -> ApiResult<Option<(String, Option<String>, i64)>> {
    arsenal_store::query_as(
        "SELECT a.checksum_sha256::text, a.checksum_sha1::text, a.size_bytes FROM artifacts a \
         JOIN repositories r ON r.id = a.repository_id \
         WHERE r.key = $1 AND a.path = $2 AND a.is_deleted = false LIMIT 1",
    )
    .bind(repo)
    .bind(path)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)
}

/// Whether a stored file is the one a build-info artifact names: every
/// checksum the build-info records equals the stored one, and it records at
/// least one. A build-info without checksums matches nothing (R37).
pub fn checksum_matches(a: &ArtifactRef, stored_sha256: &str, stored_sha1: Option<&str>) -> bool {
    let same = |want: &str, have: &str| want.trim().eq_ignore_ascii_case(have.trim());
    let sha256 = a.sha256.as_deref().map(|w| same(w, stored_sha256));
    let sha1 = a
        .sha1
        .as_deref()
        .map(|w| stored_sha1.is_some_and(|h| same(w, h)));
    match (sha256, sha1) {
        (None, None) => false,
        (x, y) => x.unwrap_or(true) && y.unwrap_or(true),
    }
}

/// Whether a build's publisher may delete from a repository, memoised per
/// `(publisher, repository)` for one delete. An instance administrator may
/// delete everywhere; a build without a recorded publisher nowhere; anyone
/// else where the native `delete` action resolves for them (R37).
#[derive(Default)]
struct PublisherDeletes {
    known: std::collections::HashMap<(Uuid, String), bool>,
    admins: std::collections::HashMap<Uuid, bool>,
}

impl PublisherDeletes {
    async fn allows(
        &mut self,
        state: &SharedState,
        owner: Option<Uuid>,
        repo: &str,
    ) -> ApiResult<bool> {
        let Some(owner) = owner else {
            return Ok(false);
        };
        if let Some(v) = self.known.get(&(owner, repo.to_string())) {
            return Ok(*v);
        }
        let admin = match self.admins.get(&owner) {
            Some(a) => *a,
            None => {
                let a: bool = arsenal_store::query_scalar(
                    "SELECT COALESCE((SELECT is_admin AND is_active FROM users WHERE id = $1), false)",
                )
                .bind(owner)
                .fetch_one(&state.db)
                .await
                .map_err(db_err)?;
                self.admins.insert(owner, a);
                a
            }
        };
        let v = publisher_may_delete(state, owner, admin, repo).await?;
        self.known.insert((owner, repo.to_string()), v);
        Ok(v)
    }
}

async fn publisher_may_delete(
    state: &SharedState,
    owner: Uuid,
    admin: bool,
    repo: &str,
) -> ApiResult<bool> {
    let id: Option<Uuid> =
        arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
            .bind(repo)
            .fetch_optional(&state.db)
            .await
            .map_err(db_err)?;
    let Some(id) = id else {
        return Ok(false);
    };
    if admin {
        return Ok(true);
    }
    state
        .create_repository_service()
        .user_can_access_repo(
            id,
            owner,
            crate::services::repository_service::RepoAccess::Action("delete"),
        )
        .await
        .map_err(IntoResponse::into_response)
}

fn messages(status: StatusCode, list: Vec<Value>) -> Response {
    (status, Json(json!({"messages": list}))).into_response()
}

async fn promote(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    user: &AuthExtension,
    request: Request,
    name: &str,
    number: &str,
) -> ApiResult<Response> {
    let seen_by = viewer(state, auth, user, presented_secret(request.headers())).await?;
    let origin = build_events::origin(request.headers(), request.uri());
    let (parts, body) = request.into_parts();
    let body = read_body(body).await?;
    let numbers = [number.to_string()];
    let run = visible_runs(state, &seen_by, name, Some(&numbers))
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| no_build(name, number))?;
    let (info, owner, started) = (run.body, run.owner, run.started);
    let p = promotion(&body).map_err(|m| refuse(StatusCode::BAD_REQUEST, m))?;
    // Every promotion records a status on the build, so every promotion is
    // a change of the build (review 2026-11-24b, item 12): the target's own
    // write check only decides the copies.
    if !may_change(user, owner) {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            format!(
                "User '{}' may not promote build {name}/{number}",
                user.username
            ),
        ));
    }
    if let Some(target) = &p.target {
        let exists: bool = arsenal_store::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM repositories WHERE key = $1 AND key NOT LIKE '~%')",
        )
        .bind(target)
        .fetch_one(&state.db)
        .await
        .map_err(db_err)?;
        if !exists {
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                format!("Target repository {target} does not exist"),
            ));
        }
    }
    let mut sources = Vec::new();
    for a in artifacts(&info) {
        sources.extend(locate(state, &a).await?);
    }
    sources.sort();
    sources.dedup();
    let mut notes = Vec::new();
    if p.target.is_none() {
        notes.push(relocation_skipped());
    }
    if let (Some(target), Some(copy_op)) = (&p.target, p.copy) {
        let op = if copy_op {
            copy::Op::Copy
        } else {
            copy::Op::Move
        };
        let verb = if copy_op { "copy" } else { "move" };
        for (repo, path) in &sources {
            let src = format!("{}/{}", seg(repo), encode_path(path));
            let mut uri = format!(
                "/artifactory/api/{verb}/{src}?to={}",
                seg(&format!("/{target}/{path}"))
            );
            if p.dry_run {
                uri.push_str("&dry=1");
            }
            let mut req = internal(&parts, Method::POST, &uri);
            *req.body_mut() = Body::empty();
            let r = copy::serve(state, auth, native.clone(), req, op, &src).await;
            if !r.status().is_success() {
                let status = r.status();
                let reason = String::from_utf8(read_body(r.into_body()).await.unwrap_or_default())
                    .unwrap_or_default();
                let note = json!({"level": "ERROR", "message": format!("{verb} {repo}/{path} failed: {reason}")});
                if p.fail_fast {
                    return Ok(messages(status, vec![note]));
                }
                notes.push(note);
                continue;
            }
            if !p.dry_run && !p.properties.is_empty() {
                if let Err(e) = deploy::set_properties(&state.db, target, path, &p.properties).await
                {
                    tracing::warn!(error = %e, "promotion properties not stored");
                    notes.push(json!({"level": "WARNING", "message": format!("Properties not set on {target}/{path}")}));
                }
            }
        }
    }
    if p.dry_run {
        return Ok(messages(StatusCode::OK, notes));
    }
    if !status_recorded(&notes) {
        // A promotion whose copies or moves failed is not one: the build
        // keeps its statuses.
        return Ok(messages(StatusCode::BAD_REQUEST, notes));
    }
    let updated = with_status(info, status_entry(&p, &user.username, Utc::now()));
    super::build_runs::replace_body(&state.db, name, number, started, &updated)
        .await
        .map_err(db_err)?;
    super::build_runs::mirror(
        state,
        &super::build_runs::Run {
            name,
            number,
            started,
            body: &updated,
            build_id: None,
            created_by: owner.unwrap_or(user.user_id),
        },
    )
    .await;
    // REQ-INTEGRATIONS-010: `build.promoted`.
    let runs = [(number.to_string(), updated)];
    build_events::raise(state, user, &origin, "promoted", name, &runs).await;
    Ok(messages(StatusCode::OK, notes))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 20, 15, 38, 37).unwrap()
    }

    #[test]
    fn targets_are_parsed_and_decoded() {
        let get = Method::GET;
        assert_eq!(parse_target(&get, ""), Some(Target::Root));
        assert_eq!(parse_target(&get, "/"), Some(Target::Root));
        assert_eq!(
            parse_target(&get, "/a%20b"),
            Some(Target::Name("a b".into()))
        );
        assert_eq!(
            parse_target(&get, "/a%2Fb/7"),
            Some(Target::Number("a/b".into(), "7".into()))
        );
        assert_eq!(
            parse_target(&Method::POST, "/promote/n/1"),
            Some(Target::Promote("n".into(), "1".into()))
        );
        // A build called "promote" is still readable.
        assert_eq!(
            parse_target(&get, "/promote/1"),
            Some(Target::Number("promote".into(), "1".into()))
        );
        assert_eq!(parse_target(&get, "/a//b"), None);
        assert_eq!(parse_target(&get, "/a/b/c/d"), None);
    }

    #[test]
    fn started_accepts_the_cli_and_rfc3339_forms() {
        let t = parse_started("2026-11-20T16:38:37.445+0100").unwrap();
        assert_eq!(
            t.with_timezone(&Utc).to_rfc3339(),
            "2026-11-20T15:38:37.445+00:00"
        );
        assert!(parse_started("2026-11-20T16:38:37Z").is_some());
        assert!(parse_started("yesterday").is_none());
        assert_eq!(iso(now()), "2026-11-20T15:38:37.000+0000");
    }

    #[test]
    fn publish_body_needs_name_and_number() {
        let e = validate(
            br#"{"number":"1","started":"2026-01-01T00:00:00.000+0000"}"#,
            now(),
        );
        assert_eq!(e.unwrap_err(), "Build name is required");
        assert!(validate(br#"{"name":"n"}"#, now()).is_err());
        // REQ-AF-BUILDS-001: `started` is required too.
        assert_eq!(
            validate(br#"{"name":"n","number":"2"}"#, now()).unwrap_err(),
            MISSING_KEY
        );
        assert!(validate(b"[]", now()).is_err());
        assert!(validate(b"nope", now()).is_err());
        assert!(validate(br#"{"name":"n","number":"1","started":"bad"}"#, now()).is_err());
        assert!(validate(br#"{"name":"n","number":"1","modules":{}}"#, now()).is_err());
        assert!(validate(
            br#"{"name":"n","number":"1","modules":[{"artifacts":3}]}"#,
            now()
        )
        .is_err());
        let long = format!(r#"{{"name":"{}","number":"1"}}"#, "x".repeat(2000));
        assert!(validate(long.as_bytes(), now()).is_err());
    }

    #[test]
    fn publish_body_is_normalised() {
        let p = validate(
            br#"{"name":" n ","number":7,"url":"u","x":1,"started":"2026-11-20T15:38:37.000+0000"}"#,
            now(),
        )
        .unwrap();
        assert_eq!(p.name, "n");
        assert_eq!(p.number, "7");
        assert_eq!(p.body["number"], "7");
        assert_eq!(p.body["url"], "u");
        assert_eq!(p.started, now());
        let p = validate(
            br#"{"name":"n","number":"1","started":"2026-11-20T16:38:37.445+0100"}"#,
            now(),
        )
        .unwrap();
        assert_eq!(p.body["started"], "2026-11-20T16:38:37.445+0100");
    }

    fn sample() -> Value {
        json!({"name":"n","number":"3","modules":[
            {"id":"m1","artifacts":[
                {"name":"a.txt","path":"/bld/3/a.txt","originalDeploymentRepo":"r",
                 "sha1":"AB","sha256":"c".repeat(64)},
                {"path":"x/y.bin"},
                {"type":"no-name-no-path"}
            ]},
            {"id":"m2"}
        ]})
    }

    #[test]
    fn artifacts_are_read_from_every_module() {
        let list = artifacts(&sample());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].path.as_deref(), Some("bld/3/a.txt"));
        assert_eq!(list[0].repo.as_deref(), Some("r"));
        assert_eq!(list[0].sha1.as_deref(), Some("ab"));
        assert_eq!(list[0].module.as_deref(), Some("m1"));
        assert_eq!(list[1].name, "y.bin");
        assert!(artifacts(&json!({})).is_empty());
        let rows = native_artifacts(&list);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, "bld/3/a.txt");
    }

    #[test]
    fn native_twin_only_for_integer_numbers() {
        let user = Uuid::new_v4();
        let mut p = validate(
            br#"{"name":"n","number":"12","started":"2026-11-20T15:38:37.000+0000","agent":{"name":"jf"},"vcs":[{"url":"git","revision":"abc"}]}"#,
            now(),
        )
        .unwrap();
        let input = native_input(&p, user).unwrap();
        assert_eq!(input.build_number, 12);
        assert_eq!(input.agent.as_deref(), Some("jf"));
        assert_eq!(input.vcs_revision.as_deref(), Some("abc"));
        assert_eq!(input.created_by, Some(user));
        p.number = "1.2".into();
        assert!(native_input(&p, user).is_none());
        p.number = "-1".into();
        assert!(native_input(&p, user).is_none());
        p.number = "1".into();
        p.name = "x".repeat(300);
        assert!(native_input(&p, user).is_none());
    }

    #[test]
    fn listing_shapes() {
        let b = names_body("http://h/artifactory", &[("a b".into(), "t".into())]);
        assert_eq!(b["builds"][0]["uri"], "/a%20b");
        assert_eq!(b["builds"][0]["lastStarted"], "t");
        assert_eq!(b["uri"], "http://h/artifactory/api/build");
        let b = numbers_body(
            "B",
            "n",
            &[("2".into(), "t2".into()), ("1".into(), "t1".into())],
        );
        assert_eq!(b["buildsNumbers"][0]["uri"], "/2");
        assert_eq!(b["buildsNumbers"][1]["started"], "t1");
        assert_eq!(b["uri"], "B/api/build/n?buildRepo=artifactory-build-info");
        let b = info_body("B", "n", "1", json!({"name":"n"}));
        assert_eq!(b["buildInfo"]["name"], "n");
        assert_eq!(b["uri"], "B/api/build/n/1?buildRepo=artifactory-build-info");
        assert_eq!(started_text(&json!({"started":"s"}), now()), "s");
        assert_eq!(started_text(&json!({}), now()), iso(now()));
    }

    #[test]
    fn delete_parameters() {
        let q = |s: &str| crate::compat::storage::parse_query(Some(s));
        let r = delete_request(&q("buildNumbers=1,%202,,3&artifacts=1"));
        assert_eq!(r.numbers, vec!["1", "2", "3"]);
        assert!(r.artifacts);
        assert!(!r.all);
        let r = delete_request(&q("deleteAll=true&artifacts=0"));
        assert!(r.all && !r.artifacts && r.numbers.is_empty());
        assert_eq!(delete_request(&[]), DeleteRequest::default());
    }

    #[test]
    fn promotion_requests() {
        let p = promotion(
            br#"{"status":"released","comment":"ok","targetRepo":"dst","copy":true,
                 "dryRun":false,"failFast":true,"properties":{"promoted":["yes"],"n":1,"s":"v"}}"#,
        )
        .unwrap();
        assert_eq!(p.copy, Some(true));
        assert_eq!(p.target.as_deref(), Some("dst"));
        assert_eq!(p.properties.len(), 3);
        assert!(p
            .properties
            .contains(&("promoted".into(), vec!["yes".into()])));
        assert!(p.properties.contains(&("n".into(), vec!["1".into()])));
        // No copy flag with a target: move.
        assert_eq!(
            promotion(br#"{"targetRepo":"d"}"#).unwrap().copy,
            Some(false)
        );
        // Status only.
        let p = promotion(b"").unwrap();
        assert_eq!(p.copy, None);
        assert!(p.fail_fast && !p.dry_run);
        assert!(promotion(br#"{"copy":true}"#).is_err());
        assert!(promotion(br#"{"copy":false,"targetRepo":""}"#).is_err());
        assert!(promotion(br#"{"properties":[1]}"#).is_err());
        assert!(promotion(b"[]").is_err());
        assert!(promotion(b"{").is_err());
    }

    #[test]
    fn statuses_are_appended() {
        let p = promotion(br#"{"status":"released","comment":"c","targetRepo":"d","ciUser":"ci"}"#)
            .unwrap();
        let e = status_entry(&p, "admin", now());
        assert_eq!(e["status"], "released");
        assert_eq!(e["repository"], "d");
        assert_eq!(e["user"], "admin");
        assert_eq!(e["ciUser"], "ci");
        assert_eq!(e["timestamp"], iso(now()));
        assert_eq!(e["timestampDate"], now().timestamp_millis());
        let body = with_status(json!({"name":"n"}), e.clone());
        let body = with_status(body, json!({"status":"second"}));
        assert_eq!(body["statuses"].as_array().unwrap().len(), 2);
        assert_eq!(body["statuses"][0], e);
        let bare = status_entry(&promotion(b"{}").unwrap(), "u", now());
        assert_eq!(bare["status"], "promoted");
        assert!(bare.get("repository").is_none());
        // Status only: an INFO note, which does not stop the status.
        let note = relocation_skipped();
        assert_eq!(note["level"], "INFO");
        assert!(note["message"]
            .as_str()
            .unwrap()
            .contains("relocation was skipped"));
        assert!(status_recorded(&[note]));
    }

    #[test]
    fn only_owners_and_admins_change_builds() {
        let user = AuthExtension {
            user_id: Uuid::new_v4(),
            ..Default::default()
        };
        assert!(may_change(&user, Some(user.user_id)));
        assert!(!may_change(&user, Some(Uuid::new_v4())));
        assert!(!may_change(&user, None));
        let admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: crate::models::access_scope::AccessScope::Admin,
            ..Default::default()
        };
        assert!(may_change(&admin, None));
        // Token scope binds ahead of admin: restricted to some repositories,
        // an admin token changes only its own builds.
        let restricted = AuthExtension {
            allowed_repo_ids: crate::models::access_scope::AccessScope::Restricted(vec![
                Uuid::new_v4(),
            ]),
            ..admin
        };
        assert!(!may_change(&restricted, None));
        assert!(may_change(&restricted, Some(restricted.user_id)));
    }

    #[test]
    fn a_failed_copy_records_no_status() {
        assert!(status_recorded(&[]));
        assert!(status_recorded(&[
            json!({"level": "WARNING", "message": "x"})
        ]));
        assert!(!status_recorded(&[
            json!({"level": "WARNING", "message": "x"}),
            json!({"level": "ERROR", "message": "move failed"}),
        ]));
    }

    #[test]
    fn restricted_reads_keep_only_artifacts_in_admitted_repositories() {
        let body = json!({"modules": [
            {"id": "m1", "artifacts": [
                {"name": "a.jar", "path": "g/a.jar", "originalDeploymentRepo": "libs"},
                {"name": "b.jar", "path": "g/b.jar", "originalDeploymentRepo": "secret"},
                {"name": "c.jar", "path": "g/c.jar"}
            ], "dependencies": [{"id": "d"}]},
            {"id": "m2", "artifacts": [
                {"name": "d.jar", "originalDeploymentRepo": " libs "}
            ]}
        ]});
        assert_eq!(artifact_repos(&body), vec!["libs", "secret"]);
        let out = confine_artifacts(body, |r| r == Some("libs"));
        let names: Vec<&str> = out["modules"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["artifacts"].as_array().unwrap())
            .map(|a| a["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["a.jar", "d.jar"]);
        assert_eq!(out["modules"][0]["dependencies"], json!([{"id": "d"}]));
        // A body without modules is left alone.
        assert_eq!(
            confine_artifacts(json!({"name": "x"}), |_| false),
            json!({"name": "x"})
        );
    }

    fn build_target(name: &str, v: Value) -> PermissionTarget {
        PermissionTarget::parse(name, v.as_object().unwrap()).unwrap()
    }

    #[test]
    fn build_reads_are_limited_to_admins_creators_and_read_grants() {
        let alice = AuthExtension {
            user_id: Uuid::new_v4(),
            username: "alice".into(),
            ..Default::default()
        };
        let bob = Uuid::new_v4();
        let nobody = BuildViewer::new(&alice, &[], &["alice".into()], &[]);
        assert!(nobody.sees("app", "1", Some(alice.user_id)));
        assert!(!nobody.sees("app", "1", Some(bob)));
        assert!(!nobody.sees("app", "1", None));

        let admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: crate::models::access_scope::AccessScope::Admin,
            ..Default::default()
        };
        assert!(BuildViewer::new(&admin, &[], &[], &[]).sees("app", "1", Some(bob)));
        // A repository-restricted admin token is not an instance-wide admin.
        let restricted = AuthExtension {
            allowed_repo_ids: crate::models::access_scope::AccessScope::Restricted(vec![]),
            ..admin
        };
        assert!(!BuildViewer::new(&restricted, &[], &[], &[]).sees("app", "1", Some(bob)));

        let targets = [
            build_target(
                "app-builds",
                json!({"build": {"repositories": ["artifactory-build-info"],
                    "include-patterns": ["app/**"], "exclude-patterns": ["app/9*"],
                    "actions": {"groups": {"readers": ["read"]}}}}),
            ),
            build_target(
                "deploy-only",
                json!({"build": {"repositories": ["artifactory-build-info"],
                    "actions": {"users": {"alice": ["write"]}}}}),
            ),
        ];
        let reader = BuildViewer::new(&alice, &targets, &["alice".into()], &["readers".into()]);
        assert!(reader.sees("app", "1", Some(bob)));
        assert!(!reader.sees("app", "90", Some(bob)), "exclude pattern");
        assert!(!reader.sees("other", "1", Some(bob)), "not included");
        // Write without read does not reveal other people's builds.
        let writer = BuildViewer::new(&alice, &targets, &["alice".into()], &[]);
        assert!(!writer.sees("other", "1", Some(bob)));
        assert!(!writer.sees("app", "1", Some(bob)));
    }

    #[test]
    fn listings_keep_the_latest_visible_number_per_name() {
        let me = Uuid::new_v4();
        let other = Uuid::new_v4();
        let viewer = BuildViewer {
            user_id: me,
            ..Default::default()
        };
        let t = now();
        let rows = vec![
            ("a".into(), "3".into(), json!({}), t, Some(other)),
            ("a".into(), "2".into(), json!({}), t, Some(me)),
            ("a".into(), "1".into(), json!({}), t, Some(me)),
            ("b".into(), "1".into(), json!({}), t, Some(other)),
        ];
        let listed = latest_visible(&viewer, rows);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].0, "a");
    }

    #[test]
    fn build_writes_need_write_and_delete_scopes() {
        let root = Target::Root;
        assert_eq!(required_scope(&Method::GET, &root), None);
        assert_eq!(required_scope(&Method::PUT, &root), Some("write:artifacts"));
        assert_eq!(
            required_scope(&Method::POST, &Target::Promote("b".into(), "1".into())),
            Some("write:artifacts")
        );
        assert_eq!(
            required_scope(&Method::DELETE, &Target::Name("b".into())),
            Some("delete:artifacts")
        );
        let read_only = AuthExtension {
            scopes: Some(vec!["read:artifacts".into()]),
            ..Default::default()
        };
        assert!(!read_only.has_scope("delete:artifacts"));
        assert!(!read_only.has_scope("write:artifacts"));
    }

    fn artifact(sha256: Option<&str>, sha1: Option<&str>) -> ArtifactRef {
        ArtifactRef {
            module: None,
            name: "a.jar".into(),
            path: Some("g/a.jar".into()),
            repo: Some("r".into()),
            sha1: sha1.map(str::to_string),
            sha256: sha256.map(str::to_string),
        }
    }

    #[test]
    fn a_build_delete_takes_only_files_with_the_build_checksum() {
        let (s256, s1) = ("ab".repeat(32), "cd".repeat(20));
        let upper = s256.to_uppercase();
        assert!(checksum_matches(
            &artifact(Some(&s256), None),
            &s256,
            Some(&s1)
        ));
        assert!(checksum_matches(&artifact(Some(&upper), None), &s256, None));
        assert!(checksum_matches(
            &artifact(None, Some(&s1)),
            &s256,
            Some(&s1)
        ));
        assert!(checksum_matches(
            &artifact(Some(&s256), Some(&s1)),
            &s256,
            Some(&s1)
        ));
        // No checksum in the build-info matches nothing.
        assert!(!checksum_matches(&artifact(None, None), &s256, Some(&s1)));
        // Any recorded checksum that differs refuses.
        let other = "ef".repeat(32);
        assert!(!checksum_matches(
            &artifact(Some(&other), None),
            &s256,
            Some(&s1)
        ));
        assert!(!checksum_matches(
            &artifact(Some(&s256), Some("00")),
            &s256,
            Some(&s1)
        ));
        assert!(!checksum_matches(&artifact(None, Some(&s1)), &s256, None));
    }

    #[test]
    fn build_reads_confine_artifacts_for_all_but_unrestricted_admins() {
        let user = AuthExtension::default();
        assert!(confines_artifacts(&user));
        let admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        };
        assert!(!confines_artifacts(&admin));
        let unrestricted_user = AuthExtension {
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        };
        assert!(confines_artifacts(&unrestricted_user));
        let restricted_admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: AccessScope::Restricted(vec![Uuid::nil()]),
            ..Default::default()
        };
        assert!(confines_artifacts(&restricted_admin));
    }
}
