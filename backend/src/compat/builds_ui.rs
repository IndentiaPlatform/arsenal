//! The web-UI build browser, `/artifactory/api/builds/...` (plan 5.7,
//! REQ-AF-BUILDS-018..021, 023, 030, 031, 034..036).
//!
//! Everything reads the runs stored by [`super::builds`] /
//! [`super::build_runs`] (`compat_build_info`) through the caller's
//! [`BuildViewer`], so a build the caller may not read is absent here too.
//! A run is addressed as `<name>/<number>/<date>`, `<date>` being its
//! `started` time in epoch milliseconds.
//!
//! - listings: `builds` (`limit` + `continueState` paging), `names`,
//!   `namesPaged`, `search`, `search/<name>`, `history/<name>`,
//!   `repository`, `projectInfo/<key>` (only the `default` project exists);
//! - run views: `buildInfo`, `buildJson`, `buildIssues`, `releaseHistory`
//!   (`404 "Failed to locate build <name>:<number>-<started>"`),
//!   `buildProps/env|system`, `publishedModules`, `modulesArtifact`,
//!   `modulesDependency` (empty pages for an unknown run);
//! - diffs: `buildDiff`, `artifactDiff`, `dependencyDiff`;
//! - `buildEffectivePermission[ByEntity]` from the permission targets'
//!   `build` sections;
//! - admin-only bulk deletes `buildsDelete` / `deleteAllBuilds` (runs only,
//!   artifacts kept);
//! - `prevBuild`, `content/<name>/<number>`,
//!   `buildArtifacts/<name>/<number>/<buildRepo>[/<epoch>]`.

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, Uri},
    response::{IntoResponse, Response},
    routing::any,
    Extension, Json, Router,
};
use chrono::{DateTime, TimeZone, Utc};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

use super::access_tokens::presented_secret;
use super::auth::{CompatAuthState, CompatUser};
use super::build_runs::DEFAULT_BUILD_REPO;
use super::builds::{self, BuildViewer, StoredRun};
use super::content::policy::ant_match;
use super::error::ArtifactoryError;
use super::items::{full_path, ItemFilter, LoadedItem};
use super::search::Ctx;
use super::security::permissions::{self, Target as PermissionTarget};

type ApiResult<T> = std::result::Result<T, Response>;

/// The UI path of a run that has no stored file for a build-info entry.
pub const NO_PATH: &str = "No path found (externally resolved or deleted/overwritten)";

/// The routes, mounted behind the compat auth.
pub fn routes(auth: CompatAuthState) -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/builds", any(serve))
        .route("/artifactory/api/builds/{*rest}", any(serve))
        .layer(Extension(auth))
}

// ------------------------------------------------------------- pure parts ---

/// The decoded segments after `/artifactory/api/builds`.
pub fn segments(path: &str) -> Vec<String> {
    path.strip_prefix("/artifactory/api/builds")
        .unwrap_or("")
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            urlencoding::decode(s)
                .map(|d| d.into_owned())
                .unwrap_or_else(|_| s.to_string())
        })
        .collect()
}

/// A run's `started` from the `<date>` segment.
pub fn epoch(s: &str) -> Option<DateTime<Utc>> {
    s.trim()
        .parse::<i64>()
        .ok()
        .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
}

/// `404 "Failed to locate build <name>:<number>-<started>"`.
pub fn not_located(name: &str, number: &str, date: &str) -> Response {
    let started = epoch(date)
        .map(builds::iso)
        .unwrap_or_else(|| date.to_string());
    ArtifactoryError::not_found(format!("Failed to locate build {name}:{number}-{started}"))
        .into_response()
}

fn modules(body: &Value) -> Vec<&Value> {
    body.get("modules")
        .and_then(Value::as_array)
        .map(|m| m.iter().collect())
        .unwrap_or_default()
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn module_named<'a>(body: &'a Value, id: &str) -> Option<&'a Value> {
    modules(body)
        .into_iter()
        .find(|m| m.get("id").and_then(Value::as_str) == Some(id))
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `buildStat`: `"Modules-<m>, Artifacts-<a>, Dependencies-<d>"`.
pub fn build_stat(body: &Value) -> String {
    let ms = modules(body);
    let a: usize = ms.iter().map(|m| list(m, "artifacts").len()).sum();
    let d: usize = ms.iter().map(|m| list(m, "dependencies").len()).sum();
    format!("Modules-{}, Artifacts-{a}, Dependencies-{d}", ms.len())
}

/// The build properties of `kind` (`env`: keys starting `buildInfo.env.`,
/// `system`: the others), by key.
pub fn props(body: &Value, kind: &str) -> Vec<(String, String)> {
    let env = kind == "env";
    let mut out: Vec<(String, String)> = body
        .get("properties")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter(|(k, _)| k.starts_with("buildInfo.env.") == env)
                .map(|(k, v)| {
                    let v = v
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_string());
                    (k.clone(), v)
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// `{totalItems, pagingData}`.
pub fn page(rows: Vec<Value>) -> Value {
    json!({"totalItems": rows.len(), "pagingData": rows})
}

/// The run's promotion statuses, newest first, in the UI row shape.
pub fn release_history(body: &Value) -> Vec<Value> {
    let mut rows: Vec<(i64, usize, Value)> = list(body, "statuses")
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut r = Map::new();
            for k in [
                "repository",
                "comment",
                "ciUser",
                "user",
                "status",
                "timestamp",
            ] {
                if let Some(v) = s.get(k).filter(|v| !v.is_null()) {
                    r.insert(k.into(), v.clone());
                }
            }
            for k in ["comment", "ciUser", "user"] {
                r.entry(k).or_insert(json!(""));
            }
            let at = s
                .get("timestampDate")
                .and_then(Value::as_i64)
                .or_else(|| {
                    s.get("timestamp")
                        .and_then(Value::as_str)
                        .and_then(builds::parse_started)
                        .map(|t| t.timestamp_millis())
                })
                .unwrap_or(0);
            (at, i, Value::Object(r))
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    rows.into_iter().map(|(_, _, r)| r).collect()
}

/// A build-info entry's identity: its name (dependency: `id`) and checksum.
fn entry_key(e: &Value, dep: bool) -> (String, String) {
    let name = if dep {
        e.get("id").or_else(|| e.get("name"))
    } else {
        e.get("name").or_else(|| e.get("id"))
    }
    .and_then(Value::as_str)
    .unwrap_or("")
    .to_string();
    let sum = ["sha1", "sha256", "md5"]
        .iter()
        .find_map(|k| e.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .to_ascii_lowercase();
    (name, sum)
}

fn diff_row(name: &str, status: &str, module: &str, prev: Option<&str>) -> Value {
    let mut r = json!({"name": name, "status": status, "moduleName": module});
    if let Some(p) = prev {
        r["prevName"] = json!(p);
    }
    r
}

/// Per-module diff by name: `Updated` (same name, other checksum),
/// `Unchanged`, `New` (only in `new`), `Removed` (only in `old`).
pub fn entries_diff(new: &[Value], old: &[Value], dep: bool, module: &str) -> Vec<Value> {
    let old: Vec<(String, String)> = old.iter().map(|e| entry_key(e, dep)).collect();
    let new: Vec<(String, String)> = new.iter().map(|e| entry_key(e, dep)).collect();
    let mut rows = Vec::new();
    for (n, s) in &new {
        let status = match old.iter().find(|(o, _)| o == n) {
            Some((_, os)) if os == s => "Unchanged",
            Some(_) => "Updated",
            None => "New",
        };
        rows.push(diff_row(n, status, module, None));
    }
    for (o, _) in &old {
        if !new.iter().any(|(n, _)| n == o) {
            rows.push(diff_row(o, "Removed", module, None));
        }
    }
    rows
}

/// The whole-run diff: per module, entries matched by name as in
/// [`entries_diff`]; the remaining new and old entries are paired by
/// position as `Updated` with `prevName`, the rest `New` / `Removed`.
pub fn run_diff(new: &Value, old: &Value, dep: bool) -> Vec<Value> {
    let key = if dep { "dependencies" } else { "artifacts" };
    let mut ids: Vec<String> = Vec::new();
    for m in modules(new).into_iter().chain(modules(old)) {
        let id = str_of(m, "id").to_string();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let mut changed = Vec::new();
    let mut same = Vec::new();
    for id in ids {
        let entries = |b: &Value| -> Vec<(String, String)> {
            module_named(b, &id)
                .map(|m| list(m, key).iter().map(|e| entry_key(e, dep)).collect())
                .unwrap_or_default()
        };
        let (n, o) = (entries(new), entries(old));
        let mut new_only = Vec::new();
        for (name, sum) in &n {
            match o.iter().find(|(x, _)| x == name) {
                Some((_, os)) if os == sum => same.push(diff_row(name, "Unchanged", &id, None)),
                Some(_) => changed.push(diff_row(name, "Updated", &id, Some(name))),
                None => new_only.push(name.clone()),
            }
        }
        let old_only: Vec<&String> = o
            .iter()
            .map(|(x, _)| x)
            .filter(|x| !n.iter().any(|(y, _)| y == *x))
            .collect();
        for (i, name) in new_only.iter().enumerate() {
            match old_only.get(i) {
                Some(prev) => changed.push(diff_row(name, "Updated", &id, Some(prev))),
                None => changed.push(diff_row(name, "New", &id, None)),
            }
        }
        for prev in old_only.iter().skip(new_only.len()) {
            changed.push(diff_row(prev, "Removed", &id, None));
        }
    }
    changed.extend(same);
    changed
}

/// The canonical actions of the build sections of `targets` that cover
/// `name`/`number`, per target name, for `users` and `groups`.
fn covering<'t>(
    targets: &'t [PermissionTarget],
    name: &str,
    number: &str,
) -> Vec<(&'t str, &'t permissions::Section)> {
    let full = format!("{name}/{number}");
    let cands = [name, full.as_str()];
    targets
        .iter()
        .filter_map(|t| t.sections.get("build").map(|s| (t.name.as_str(), s)))
        .filter(|(_, s)| {
            cands
                .iter()
                .any(|c| s.include.iter().any(|p| ant_match(p, c)))
                && !cands
                    .iter()
                    .any(|c| s.exclude.iter().any(|p| ant_match(p, c)))
        })
        .collect()
}

/// The names of the covering targets that grant `users`/`groups` anything,
/// and the union of the actions they grant.
pub fn grants(
    targets: &[PermissionTarget],
    (name, number): (&str, &str),
    users: &[String],
    groups: &[String],
) -> (Vec<String>, BTreeSet<String>) {
    let mut names = Vec::new();
    let mut actions = BTreeSet::new();
    for (t, s) in covering(targets, name, number) {
        let held = s.actions_of(users, groups);
        if !held.is_empty() {
            names.push(t.to_string());
            actions.extend(held);
        }
    }
    names.sort();
    (names, actions)
}

/// One effective-permission row.
pub fn permission_row(
    principal: &str,
    admin: bool,
    targets: Vec<String>,
    a: &BTreeSet<String>,
) -> Value {
    let has = |k: &str| admin || a.contains(k) || a.contains("manage");
    json!({
        "principal": principal,
        "admin": admin,
        "permissionTargets": targets,
        "permissionTargetsCount": targets.len(),
        "permissionTargetsCap": false,
        "permission": {
            "read": has("read"),
            "deploy": has("write"),
            "delete": has("delete"),
            "annotate": has("annotate"),
            "manage": has("manage"),
            "distribute": has("distribute"),
            "managedXrayMeta": has("managedXrayMeta"),
        }
    })
}

/// The `permissionTargets` rows of the targets covering the build.
pub fn target_rows(targets: &[PermissionTarget], name: &str, number: &str) -> Vec<Value> {
    covering(targets, name, number)
        .into_iter()
        .map(|(t, s)| {
            json!({
                "permissionName": t,
                "users": s.users.keys().collect::<Vec<_>>(),
                "groups": s.groups.keys().collect::<Vec<_>>(),
                "includePatterns": s.include,
                "excludePatterns": s.exclude,
            })
        })
        .collect()
}

/// The `{buildName[, buildNumber, date]}` coordinates of a bulk delete;
/// `None` when the list is missing or empty.
pub fn coordinates(body: &[u8]) -> Option<Vec<Coordinate>> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let list = v.get("buildsCoordinates")?.as_array()?;
    let text = |c: &Value, k: &str| match c.get(k) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    };
    let out: Vec<_> = list
        .iter()
        .filter_map(|c| {
            let name = text(c, "buildName").filter(|n| !n.is_empty())?;
            Some((name, text(c, "buildNumber"), text(c, "date")))
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

/// A window of `rows` from the `continueState` offset; the next state when
/// more rows follow (only with a `limit`).
pub fn window<T: Clone>(
    rows: &[T],
    limit: Option<usize>,
    state: Option<&str>,
) -> (Vec<T>, Option<String>) {
    let from = state
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
        .min(rows.len());
    let Some(limit) = limit else {
        return (rows[from..].to_vec(), None);
    };
    let to = (from + limit).min(rows.len());
    let next = (to < rows.len()).then(|| to.to_string());
    (rows[from..to].to_vec(), next)
}

// --------------------------------------------------------------- handler ----

struct Call<'a> {
    state: &'a SharedState,
    auth: &'a CompatAuthState,
    user: &'a AuthExtension,
    headers: &'a HeaderMap,
    uri: &'a Uri,
    viewer: BuildViewer,
    query: Vec<(String, Option<String>)>,
}

impl Call<'_> {
    fn q(&self, key: &str) -> Option<String> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| v.as_deref())
            .map(|v| {
                urlencoding::decode(&v.replace('+', " "))
                    .map(|d| d.into_owned())
                    .unwrap_or_else(|_| v.to_string())
            })
    }

    async fn runs(&self, name: &str) -> ApiResult<Vec<StoredRun>> {
        builds::visible_runs(self.state, &self.viewer, name, None).await
    }

    /// The visible run `name`/`number` started at `date` (epoch millis).
    async fn run(&self, name: &str, number: &str, date: &str) -> ApiResult<Option<StoredRun>> {
        let Some(at) = epoch(date) else {
            return Ok(None);
        };
        let numbers = [number.to_string()];
        let found = builds::visible_runs(self.state, &self.viewer, name, Some(&numbers))
            .await?
            .into_iter()
            .find(|r| r.started.timestamp_millis() == at.timestamp_millis());
        // Every view of a run lists only the artifacts of repositories the
        // caller may read (R37; M4 of the wave-core review: the module,
        // diff and artifact views answered from the raw record).
        let Some(mut run) = found else {
            return Ok(None);
        };
        run.body = builds::confined(self.state, self.user, run.body).await?;
        Ok(Some(run))
    }

    async fn items(&self, filter: &ItemFilter) -> ApiResult<Vec<LoadedItem>> {
        let ctx = Ctx::new(self.state, self.auth, self.user, self.headers, self.uri);
        ctx.items(&[], filter, false)
            .await
            .map_err(IntoResponse::into_response)
    }

    /// The stored file a build-info entry points to: by checksum, in its
    /// `originalDeploymentRepo` when recorded (else `prefer`), newest first.
    async fn locate(&self, e: &Value, prefer: Option<&str>) -> ApiResult<Option<LoadedItem>> {
        let sha1 = e
            .get("sha1")
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase);
        let sha256 = e
            .get("sha256")
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase);
        if sha1.is_none() && sha256.is_none() {
            return Ok(None);
        }
        let filter = ItemFilter {
            sha256: sha1.is_none().then_some(sha256).flatten(),
            sha1,
            ..Default::default()
        };
        let mut found = self.items(&filter).await?;
        let own = e.get("originalDeploymentRepo").and_then(Value::as_str);
        if let Some(r) = own {
            found.retain(|i| i.item.repo == r);
        }
        found.sort_by(|a, b| {
            let pa = prefer.is_some_and(|p| a.item.repo == p);
            let pb = prefer.is_some_and(|p| b.item.repo == p);
            pb.cmp(&pa).then(b.item.created.cmp(&a.item.created))
        });
        Ok(found.into_iter().next())
    }

    fn may_delete(&self, run: &StoredRun) -> bool {
        builds::may_change(self.user, run.owner)
    }
}

fn ok(v: Value) -> ApiResult<Response> {
    Ok(Json(v).into_response())
}

fn err(e: ArtifactoryError) -> Response {
    e.into_response()
}

/// Every `/artifactory/api/builds...` request.
pub async fn serve(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let viewer = match builds::viewer(&state, &auth, &user, presented_secret(&headers)).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let call = Call {
        state: &state,
        auth: &auth,
        user: &user,
        headers: &headers,
        uri: &uri,
        viewer,
        query: super::storage::parse_query(uri.query()),
    };
    dispatch(&call, &method, &uri, &body)
        .await
        .unwrap_or_else(|e| e)
}

async fn dispatch(call: &Call<'_>, method: &Method, uri: &Uri, body: &[u8]) -> ApiResult<Response> {
    let segs = segments(uri.path());
    let s: Vec<&str> = segs.iter().map(String::as_str).collect();
    match (method, s.as_slice()) {
        (&Method::GET, []) => list_builds(call).await,
        (&Method::GET, ["names"]) => names(call, false).await,
        (&Method::GET, ["namesPaged"]) => names(call, true).await,
        (&Method::GET, ["search"]) => search(call).await,
        (&Method::GET, ["search", name]) => versions(call, name, false).await,
        (&Method::GET, ["history", name]) => versions(call, name, true).await,
        (&Method::GET, ["repository"]) => ok(json!({"key": DEFAULT_BUILD_REPO})),
        (&Method::GET, ["projectInfo", key]) => project_info(call, key).await,
        (
            &Method::GET,
            [view @ ("buildInfo" | "buildJson" | "buildIssues" | "releaseHistory"), n, r, d],
        ) => run_view(call, view, (n, r, d)).await,
        (&Method::GET, ["buildProps", kind @ ("env" | "system"), n, r, d]) => {
            let rows = call
                .run(n, r, d)
                .await?
                .map(|run| props(&run.body, kind))
                .unwrap_or_default();
            ok(page(
                rows.into_iter()
                    .map(|(k, v)| json!({"key": k, "value": v}))
                    .collect(),
            ))
        }
        (&Method::GET, ["publishedModules", n, r, d]) => published_modules(call, (n, r, d)).await,
        (&Method::GET, [kind @ ("modulesArtifact" | "modulesDependency"), n, r, d, m]) => {
            module_entries(call, *kind == "modulesDependency", (n, r, d), m).await
        }
        (&Method::GET, ["buildDiff", n, r, d]) => build_diff(call, (n, r, d), None).await,
        (&Method::GET, [kind @ ("artifactDiff" | "dependencyDiff"), n, r, d, m]) => {
            build_diff(call, (n, r, d), Some((*kind == "dependencyDiff", m))).await
        }
        (&Method::GET, ["buildEffectivePermission", n, r, d]) => effective(call, (n, r, d)).await,
        (&Method::GET, ["buildEffectivePermissionByEntity", kind @ ("users" | "groups"), who]) => {
            by_entity(call, *kind == "groups", who).await
        }
        (&Method::POST, ["buildsDelete"]) => bulk_delete(call, body, false).await,
        (&Method::POST, ["deleteAllBuilds"]) => bulk_delete(call, body, true).await,
        (&Method::GET, ["prevBuild", n, r, d]) => prev_build(call, (n, r, d)).await,
        (&Method::GET, ["content", n, r]) => content(call, n, r).await,
        (&Method::GET, ["buildArtifacts", n, r, repo]) => {
            build_artifacts(call, (n, r), repo, None).await
        }
        (&Method::GET, ["buildArtifacts", n, r, repo, at]) => {
            build_artifacts(call, (n, r), repo, Some(at)).await
        }
        _ => Err(err(ArtifactoryError::not_found(format!(
            "Not found: {}",
            uri.path()
        )))),
    }
}

type Coords<'a> = (&'a str, &'a str, &'a str);

/// `(name, number, started, body, owner)` of one run.
type Latest = (String, String, DateTime<Utc>, Value, Option<Uuid>);
/// `(name, number, body, started, owner)` as selected.
type RunRow = (String, String, Value, DateTime<Utc>, Option<Uuid>);
/// One bulk-delete coordinate: `(name, number, date)`.
pub type Coordinate = (String, Option<String>, Option<String>);

/// `(name, number, started, owner)` of the latest visible run of every
/// name, newest first.
async fn latest_runs(call: &Call<'_>) -> ApiResult<Vec<Latest>> {
    let rows: Vec<RunRow> = arsenal_store::query_as(
        "SELECT name, number, body, started, created_by FROM compat_build_info \
         ORDER BY name, started DESC, created_at DESC LIMIT 100000",
    )
    .fetch_all(&call.state.db)
    .await
    .map_err(builds::db_err)?;
    let mut out: Vec<Latest> = Vec::new();
    for (name, number, body, started, owner) in rows {
        if out.last().is_some_and(|l| l.0 == name) || !call.viewer.sees(&name, &number, owner) {
            continue;
        }
        out.push((name, number, started, body, owner));
    }
    out.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    Ok(out)
}

async fn list_builds(call: &Call<'_>) -> ApiResult<Response> {
    let rows: Vec<Value> = latest_runs(call)
        .await?
        .into_iter()
        .map(|(name, number, started, body, owner)| {
            json!({
                "buildName": name,
                "buildNumber": number,
                "lastBuildTime": builds::started_text(&body, started),
                "buildRepo": DEFAULT_BUILD_REPO,
                "time": started.timestamp_millis(),
                "canDelete": builds::may_change(call.user, owner),
            })
        })
        .collect();
    let limit = call
        .q("limit")
        .and_then(|l| l.parse::<usize>().ok())
        .filter(|l| *l > 0);
    let (data, next) = window(&rows, limit, call.q("continueState").as_deref());
    let mut out = json!({ "data": data });
    if let Some(n) = next {
        out["continueState"] = json!(n);
    }
    ok(out)
}

async fn names(call: &Call<'_>, paged: bool) -> ApiResult<Response> {
    let mut names: Vec<String> = latest_runs(call).await?.into_iter().map(|r| r.0).collect();
    names.sort();
    if paged {
        return ok(json!({"totalRequiredDataAmount": names.len(), "data": names}));
    }
    ok(json!(names))
}

async fn search(call: &Call<'_>) -> ApiResult<Response> {
    let rows: Vec<Value> = latest_runs(call)
        .await?
        .into_iter()
        .map(|(name, number, started, body, owner)| {
            json!({
                "buildName": name,
                "lastBuildNumber": number,
                "lastBuildTime": builds::started_text(&body, started),
                "buildRepo": DEFAULT_BUILD_REPO,
                "time": started.timestamp_millis(),
                "canDelete": builds::may_change(call.user, owner),
                "releaseBundles": [],
            })
        })
        .collect();
    ok(json!({"builds": rows, "offset": 0}))
}

/// `search/<name>` (`versions`) and `history/<name>` (`data`).
async fn versions(call: &Call<'_>, name: &str, history: bool) -> ApiResult<Response> {
    let rows: Vec<Value> = call
        .runs(name)
        .await?
        .iter()
        .map(|r| {
            let t = builds::started_text(&r.body, r.started);
            if history {
                json!({
                    "buildNumber": r.number,
                    "lastBuildTime": t,
                    "time": r.started.timestamp_millis(),
                    "buildStat": build_stat(&r.body),
                })
            } else {
                json!({
                    "buildRepo": DEFAULT_BUILD_REPO,
                    "buildNumber": r.number,
                    "buildTime": t,
                    "time": r.started.timestamp_millis(),
                    "canDelete": call.may_delete(r),
                })
            }
        })
        .collect();
    if history {
        ok(json!({ "data": rows }))
    } else {
        ok(json!({"versions": rows, "offset": 0}))
    }
}

async fn project_info(call: &Call<'_>, key: &str) -> ApiResult<Response> {
    if key != "default" {
        return Err(err(ArtifactoryError::not_found(format!(
            "Project {key} was not found"
        ))));
    }
    let count = latest_runs(call).await?.len();
    ok(json!({"buildInfoRepo": DEFAULT_BUILD_REPO, "buildsCount": count}))
}

async fn run_view(call: &Call<'_>, view: &str, (n, r, d): Coords<'_>) -> ApiResult<Response> {
    let Some(run) = call.run(n, r, d).await? else {
        return Err(not_located(n, r, d));
    };
    match view {
        "buildInfo" => {
            let raw = serde_json::to_vec(&run.body).unwrap_or_default();
            let millis = run
                .body
                .get("durationMillis")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let may = call.may_delete(&run);
            let mut out = json!({
                "buildName": n,
                "buildNumber": run.number,
                "lastBuildTime": builds::started_text(&run.body, run.started),
                "duration": format_duration(millis),
                "artifactoryPrincipal": str_of(&run.body, "artifactoryPrincipal"),
                "buildRepo": DEFAULT_BUILD_REPO,
                "time": run.started.timestamp_millis(),
                "canManage": may,
                "canDelete": may,
                "sha256": hex::encode(Sha256::digest(&raw)),
            });
            for k in ["url", "principal", "agent", "buildAgent"] {
                if let Some(v) = run.body.get(k) {
                    out[k] = v.clone();
                }
            }
            ok(out)
        }
        "buildJson" => {
            // `run` is already confined ([`Call::run`]).
            let text = serde_json::to_string_pretty(&run.body).unwrap_or_default();
            ok(json!({ "fileContent": text }))
        }
        "buildIssues" => ok(run
            .body
            .pointer("/issues/affectedIssues")
            .filter(|v| v.is_array())
            .cloned()
            .unwrap_or_else(|| json!([]))),
        _ => ok(json!(release_history(&run.body))),
    }
}

/// A run duration as the UI shows it.
pub fn format_duration(millis: i64) -> String {
    let secs = millis.max(0) / 1000;
    match secs {
        s if s < 60 => format!("{s} seconds"),
        s if s < 3600 => format!("{} minutes, {} seconds", s / 60, s % 60),
        s => format!("{} hours, {} minutes", s / 3600, (s % 3600) / 60),
    }
}

async fn published_modules(call: &Call<'_>, (n, r, d): Coords<'_>) -> ApiResult<Response> {
    let rows = call
        .run(n, r, d)
        .await?
        .map(|run| {
            modules(&run.body)
                .into_iter()
                .map(|m| {
                    json!({
                        "moduleId": str_of(m, "id"),
                        "numOfArtifacts": list(m, "artifacts").len(),
                        "numOfDependencies": list(m, "dependencies").len(),
                        "type": m.get("type").and_then(Value::as_str).unwrap_or("generic"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    ok(page(rows))
}

async fn module_entries(
    call: &Call<'_>,
    dep: bool,
    (n, r, d): Coords<'_>,
    module: &str,
) -> ApiResult<Response> {
    let Some(run) = call.run(n, r, d).await? else {
        return ok(page(Vec::new()));
    };
    let Some(m) = module_named(&run.body, module) else {
        return ok(page(Vec::new()));
    };
    // A dependency without a recorded repository is looked for first where
    // the module's artifacts were deployed.
    let home = list(m, "artifacts")
        .iter()
        .find_map(|a| a.get("originalDeploymentRepo").and_then(Value::as_str));
    let mut rows = Vec::new();
    for e in list(m, if dep { "dependencies" } else { "artifacts" }) {
        let (name, _) = entry_key(e, dep);
        let mut row = json!({"name": name});
        for k in ["type", "sha1", "sha256", "md5", "scopes"] {
            if let Some(v) = e.get(k) {
                row[k] = v.clone();
            }
        }
        match call.locate(e, home).await? {
            Some(i) => {
                let path = full_path(&i.item);
                row["repoKey"] = json!(i.item.repo);
                row["repoPath"] = json!(format!("{}:{path}", i.item.repo));
                row["path"] = json!(path);
                row["actions"] = json!(["Download", "ShowInTree"]);
            }
            None => row["path"] = json!(NO_PATH),
        }
        rows.push(row);
    }
    ok(page(rows))
}

async fn build_diff(
    call: &Call<'_>,
    (n, r, d): Coords<'_>,
    module: Option<(bool, &str)>,
) -> ApiResult<Response> {
    let (Some(other), Some(other_date)) = (call.q("otherNumber"), call.q("otherDate")) else {
        return Err(err(ArtifactoryError::bad_request(
            "The parameters otherNumber and otherDate are required",
        )));
    };
    let (new, old) = (
        call.run(n, r, d).await?,
        call.run(n, &other, &other_date).await?,
    );
    let (Some(new), Some(old)) = (new, old) else {
        return match module {
            None => ok(json!({})),
            Some(_) => ok(page(Vec::new())),
        };
    };
    match module {
        None => ok(json!({
            "artifacts": run_diff(&new.body, &old.body, false),
            "dependencies": run_diff(&new.body, &old.body, true),
        })),
        Some((dep, id)) => {
            let key = if dep { "dependencies" } else { "artifacts" };
            let entries = |b: &Value| {
                module_named(b, id)
                    .map(|m| list(m, key).to_vec())
                    .unwrap_or_default()
            };
            ok(page(entries_diff(
                &entries(&new.body),
                &entries(&old.body),
                dep,
                id,
            )))
        }
    }
}

/// The permission targets, for an instance administrator only (the views
/// name every principal holding a grant).
async fn targets(call: &Call<'_>) -> ApiResult<Vec<PermissionTarget>> {
    if !super::auth::is_unscoped_admin(call.user) {
        return Err(err(ArtifactoryError::forbidden(
            "Only an administrator may view build permissions",
        )));
    }
    permissions::load_targets(&call.state.db)
        .await
        .map_err(IntoResponse::into_response)
}

/// `(id, admin)` of a user name.
async fn user_named(call: &Call<'_>, name: &str) -> ApiResult<Option<(Uuid, bool)>> {
    arsenal_store::query_as("SELECT id, is_admin FROM users WHERE username = $1")
        .bind(name)
        .fetch_optional(&call.state.db)
        .await
        .map_err(builds::db_err)
}

/// The grants of user `name` on the build: its own and its groups'.
async fn user_grants(
    call: &Call<'_>,
    targets: &[PermissionTarget],
    coords: (&str, &str),
    name: &str,
) -> ApiResult<Option<(bool, Vec<String>, BTreeSet<String>)>> {
    let Some((id, admin)) = user_named(call, name).await? else {
        return Ok(None);
    };
    let groups = super::content::access::group_names(call.state, id).await;
    let (t, a) = grants(targets, coords, &[name.to_string()], &groups);
    Ok(Some((admin, t, a)))
}

async fn effective(call: &Call<'_>, (n, r, d): Coords<'_>) -> ApiResult<Response> {
    let targets = targets(call).await?;
    if call.run(n, r, d).await?.is_none() {
        return Err(not_located(n, r, d));
    }
    let coords = (n, r);
    let covering = covering(&targets, n, r);
    let mut users: BTreeSet<String> = covering
        .iter()
        .flat_map(|(_, s)| s.users.keys().cloned())
        .collect();
    users.insert(call.user.username.clone());
    let groups: BTreeSet<String> = covering
        .iter()
        .flat_map(|(_, s)| s.groups.keys().cloned())
        .collect();
    let mut user_rows = Vec::new();
    // The caller first.
    let mut ordered: Vec<String> = vec![call.user.username.clone()];
    ordered.extend(users.into_iter().filter(|u| *u != call.user.username));
    for u in ordered {
        if let Some((admin, t, a)) = user_grants(call, &targets, coords, &u).await? {
            if admin || !t.is_empty() {
                user_rows.push(permission_row(&u, admin, t, &a));
            }
        }
    }
    let group_rows: Vec<Value> = groups
        .iter()
        .filter_map(|g| {
            let (t, a) = grants(&targets, coords, &[], std::slice::from_ref(g));
            (!t.is_empty()).then(|| permission_row(g, false, t, &a))
        })
        .collect();
    ok(json!({
        "userEffectivePermissions": user_rows,
        "groupEffectivePermissions": group_rows,
        "permissionTargets": target_rows(&targets, n, r),
    }))
}

async fn by_entity(call: &Call<'_>, group: bool, who: &str) -> ApiResult<Response> {
    let (Some(n), Some(r), Some(d)) = (
        call.q("buildName"),
        call.q("buildNumber"),
        call.q("buildDate"),
    ) else {
        return Err(err(ArtifactoryError::bad_request(
            "One or more of the following parameters is missing: buildName, buildNumber, buildDate",
        )));
    };
    let targets = targets(call).await?;
    if call.run(&n, &r, &d).await?.is_none() {
        return ok(json!([]));
    }
    let names = if group {
        grants(&targets, (&n, &r), &[], &[who.to_string()]).0
    } else {
        user_grants(call, &targets, (&n, &r), who)
            .await?
            .map(|(_, t, _)| t)
            .unwrap_or_default()
    };
    ok(json!(names))
}

async fn bulk_delete(call: &Call<'_>, body: &[u8], all: bool) -> ApiResult<Response> {
    if !super::auth::is_unscoped_admin(call.user) {
        return Err(err(ArtifactoryError::forbidden(
            "Only an administrator may delete builds",
        )));
    }
    let Some(coords) = coordinates(body) else {
        return Err(err(ArtifactoryError::bad_request(if all {
            "Invalid request, non build names were specified"
        } else {
            "Invalid request, no builds were specified"
        })));
    };
    let mut info = Vec::new();
    let mut warn = Vec::new();
    for (name, number, date) in coords {
        let runs = call.runs(&name).await?;
        let runs: Vec<StoredRun> = if all {
            runs
        } else {
            let at = date
                .as_deref()
                .and_then(epoch)
                .map(|t| t.timestamp_millis());
            runs.into_iter()
                .filter(|r| {
                    Some(&r.number) == number.as_ref() && Some(r.started.timestamp_millis()) == at
                })
                .collect()
        };
        if runs.is_empty() && !all {
            warn.push("Couldn't find requested build".to_string());
            continue;
        }
        let keys: Vec<(String, DateTime<Utc>)> =
            runs.into_iter().map(|r| (r.number, r.started)).collect();
        let gone = super::build_runs::delete_runs(&call.state.db, &name, &keys)
            .await
            .map_err(builds::db_err)?;
        super::build_runs::unmirror(call.state, &name, &gone).await;
        info.push(if all {
            format!("Successfully removed {name} build project")
        } else {
            format!(
                "Successfully removed {name} #{} build",
                number.unwrap_or_default()
            )
        });
    }
    let mut out = Map::new();
    if !info.is_empty() {
        out.insert("info".into(), json!(info.join("\n")));
    }
    if !warn.is_empty() {
        out.insert("warn".into(), json!(warn.join("\n")));
    }
    ok(Value::Object(out))
}

async fn prev_build(call: &Call<'_>, (n, r, d): Coords<'_>) -> ApiResult<Response> {
    let Some(run) = call.run(n, r, d).await? else {
        return ok(json!([]));
    };
    let rows: Vec<Value> = call
        .runs(n)
        .await?
        .iter()
        .filter(|o| o.started < run.started)
        .map(|o| {
            json!({
                "buildName": n,
                "buildNumber": o.number,
                "buildTime": builds::started_text(&o.body, o.started),
                "time": o.started.timestamp_millis(),
            })
        })
        .collect();
    ok(json!(rows))
}

async fn content(call: &Call<'_>, n: &str, r: &str) -> ApiResult<Response> {
    let numbers = [r.to_string()];
    let run = builds::visible_runs(call.state, &call.viewer, n, Some(&numbers))
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| {
            err(ArtifactoryError::not_found(format!(
                "Could not find build '{n}' #{r}"
            )))
        })?;
    let body = builds::confined(call.state, call.user, run.body.clone()).await?;
    let mut formats: BTreeMap<String, String> = BTreeMap::new();
    let mut rows = Vec::new();
    for m in modules(&body) {
        for a in list(m, "artifacts") {
            let Some(i) = call.locate(a, None).await? else {
                continue;
            };
            if !formats.contains_key(&i.item.repo) {
                let f: Option<String> = arsenal_store::query_scalar(
                    "SELECT format::text FROM repositories WHERE key = $1",
                )
                .bind(&i.item.repo)
                .fetch_optional(&call.state.db)
                .await
                .map_err(builds::db_err)?;
                formats.insert(
                    i.item.repo.clone(),
                    f.unwrap_or_else(|| "generic".into()).to_lowercase(),
                );
            }
            rows.push(json!({
                "packageType": formats[&i.item.repo],
                "name": i.item.name,
                "sha256": i.item.sha256,
                "downloadPath": format!("{}/{}", i.item.repo, full_path(&i.item)),
                "source": {
                    "buildName": n,
                    "buildNumber": run.number,
                    "buildRepository": DEFAULT_BUILD_REPO,
                    "buildStarted": run.started.timestamp_millis(),
                    "moduleName": str_of(m, "id"),
                    "moduleType": m.get("type").and_then(Value::as_str).unwrap_or("generic"),
                },
            }));
        }
    }
    ok(json!({"total": rows.len(), "releasables": rows}))
}

async fn build_artifacts(
    call: &Call<'_>,
    (n, r): (&str, &str),
    repo: &str,
    at: Option<&str>,
) -> ApiResult<Response> {
    let at = match at {
        None => None,
        Some(a) => match a.trim().parse::<i64>() {
            Ok(v) => Some(v),
            Err(_) => {
                return Err(err(ArtifactoryError::bad_request(
                    "Published epoch is not a number",
                )));
            }
        },
    };
    if repo != DEFAULT_BUILD_REPO && !super::build_deploy::is_build_repo(call.state, repo).await {
        return ok(json!([]));
    }
    let numbers = [r.to_string()];
    let runs = builds::visible_runs(call.state, &call.viewer, n, Some(&numbers)).await?;
    let sha1s: BTreeSet<String> = runs
        .iter()
        .flat_map(|run| builds::artifacts(&run.body))
        .filter_map(|a| a.sha1.map(|s| s.to_ascii_lowercase()))
        .collect();
    let mut props = vec![
        ("build.name".to_string(), n.to_string()),
        ("build.number".to_string(), r.to_string()),
    ];
    if let Some(t) = at {
        props.push(("build.timestamp".to_string(), t.to_string()));
    }
    let mut rows = Vec::new();
    for sha1 in sha1s {
        let filter = ItemFilter {
            sha1: Some(sha1),
            props: props.clone(),
            ..Default::default()
        };
        for i in call.items(&filter).await? {
            rows.push(json!({
                "repo": i.item.repo,
                "path": i.item.path,
                "name": i.item.name,
                "sha1": i.item.sha1,
                "md5": i.item.md5,
                "size": i.item.size,
            }));
        }
    }
    ok(json!(rows))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::security::permissions::Section;
    use axum::http::StatusCode;

    fn run2() -> Value {
        json!({"modules":[{"id":"m1","type":"generic",
            "artifacts":[{"name":"a.txt","sha1":"aa"}],
            "dependencies":[{"id":"d1","sha1":"bb"}]}],
            "properties":{"buildInfo.env.AFBK":"v1","os.name":"linux"},
            "statuses":[
                {"status":"QA","comment":"c1","ciUser":"ci1","user":"u","timestamp":"t1","timestampDate":1},
                {"status":"PROD","repository":"r","user":"u","timestamp":"t2","timestampDate":2}]})
    }

    fn run3() -> Value {
        json!({"modules":[{"id":"m1","artifacts":[{"name":"b.txt","sha1":"bb"}],"dependencies":[]}]})
    }

    #[test]
    fn segments_decode_each_part() {
        assert_eq!(
            segments("/artifactory/api/builds/search/a%2Fb"),
            vec!["search".to_string(), "a/b".to_string()]
        );
        assert!(segments("/artifactory/api/builds").is_empty());
    }

    #[test]
    fn epoch_and_not_located() {
        assert_eq!(
            epoch("1767312000000").map(builds::iso).unwrap(),
            "2026-01-02T00:00:00.000+0000"
        );
        assert!(epoch("x").is_none());
        assert_eq!(
            not_located("n", "9", "1767312000000").status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn stat_props_and_history() {
        assert_eq!(
            build_stat(&run2()),
            "Modules-1, Artifacts-1, Dependencies-1"
        );
        assert_eq!(
            build_stat(&json!({})),
            "Modules-0, Artifacts-0, Dependencies-0"
        );
        assert_eq!(
            props(&run2(), "env"),
            vec![("buildInfo.env.AFBK".into(), "v1".into())]
        );
        assert_eq!(
            props(&run2(), "system"),
            vec![("os.name".into(), "linux".into())]
        );
        let h = release_history(&run2());
        assert_eq!(h[0]["status"], "PROD");
        assert_eq!(h[0]["repository"], "r");
        assert_eq!(h[1]["ciUser"], "ci1");
        assert!(h[1].get("repository").is_none());
        assert!(release_history(&json!({})).is_empty());
    }

    #[test]
    fn diffs() {
        let all = run_diff(&run3(), &run2(), false);
        assert_eq!(
            all[0],
            json!({"name":"b.txt","status":"Updated","moduleName":"m1","prevName":"a.txt"})
        );
        let deps = run_diff(&run3(), &run2(), true);
        assert_eq!(deps[0]["status"], "Removed");
        assert_eq!(deps[0]["name"], "d1");
        let m = |b: &Value| list(module_named(b, "m1").unwrap(), "artifacts").to_vec();
        let per = entries_diff(&m(&run3()), &m(&run2()), false, "m1");
        let got: Vec<String> = per
            .iter()
            .map(|r| {
                format!(
                    "{}={}",
                    r["name"].as_str().unwrap(),
                    r["status"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(got, vec!["b.txt=New", "a.txt=Removed"]);
        let same = entries_diff(&m(&run2()), &m(&run2()), false, "m1");
        assert_eq!(same[0]["status"], "Unchanged");
    }

    #[test]
    fn permissions_from_build_sections() {
        let mut s = Section {
            include: vec!["app/**".into()],
            ..Default::default()
        };
        s.users.insert("bob".into(), vec!["read".into()]);
        s.groups
            .insert("readers".into(), vec!["read".into(), "write".into()]);
        let t = PermissionTarget {
            name: "t1".into(),
            sections: [("build".to_string(), s)].into_iter().collect(),
        };
        let targets = vec![t];
        let (names, acts) = grants(&targets, ("app", "1"), &["bob".into()], &[]);
        assert_eq!(names, vec!["t1"]);
        assert!(acts.contains("read"));
        assert!(grants(&targets, ("other", "1"), &["bob".into()], &[])
            .0
            .is_empty());
        let (_, g) = grants(&targets, ("app", "1"), &[], &["readers".into()]);
        let row = permission_row("readers", false, vec!["t1".into()], &g);
        assert_eq!(row["permission"]["deploy"], true);
        assert_eq!(row["permission"]["delete"], false);
        assert_eq!(target_rows(&targets, "app", "1")[0]["permissionName"], "t1");
        assert_eq!(
            permission_row("admin", true, vec![], &BTreeSet::new())["permission"]["read"],
            true
        );
    }

    #[test]
    fn coordinates_and_window() {
        assert!(coordinates(b"{}").is_none());
        assert!(coordinates(br#"{"buildsCoordinates":[]}"#).is_none());
        let c = coordinates(
            br#"{"buildsCoordinates":[{"buildName":"n","buildNumber":"2","date":"5"}]}"#,
        )
        .unwrap();
        assert_eq!(c, vec![("n".into(), Some("2".into()), Some("5".into()))]);
        let rows = [1, 2, 3];
        assert_eq!(window(&rows, None, None), (vec![1, 2, 3], None));
        assert_eq!(window(&rows, Some(1), None), (vec![1], Some("1".into())));
        assert_eq!(window(&rows, Some(2), Some("1")), (vec![2, 3], None));
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(0), "0 seconds");
        assert_eq!(format_duration(61_000), "1 minutes, 1 seconds");
        assert_eq!(page(vec![json!(1)])["totalItems"], 1);
    }
}
