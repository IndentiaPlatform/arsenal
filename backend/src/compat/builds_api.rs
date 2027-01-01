//! `api/build/...` verbs beyond publish/list/get/delete/promote
//! (REQ-AF-BUILDS-005, 006, 008, 009, 010, 024).
//!
//! Dispatched from `content::dispatch` before the `api/build` branch of
//! [`super::builds`]: [`verb`] names the requests served here, every other
//! `api/build` request goes on to the MVP handler.
//!
//! - `GET api/build/<name>/<number>?diff=<older>`: artifacts, dependencies and
//!   properties compared as `new|updated|unchanged|removed`;
//! - `POST api/build/append/<name>/<number>`: append an array of modules;
//! - `POST api/build/rename/<name>?to=<new>`: asynchronous rename (a task in
//!   [`super::tasks`]);
//! - `POST api/build/delete`: bulk delete by JSON body;
//! - `POST api/build/retention/<name>`: one-shot discard by count, date and
//!   exclusions;
//! - `POST api/build/patternArtifacts`: the runs a Gradle/Ivy plugin asks for.

use std::collections::HashMap;

use axum::{
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};

use super::access_tokens::presented_secret;
use super::auth::CompatAuthState;
use super::build_runs;
use super::builds::{self, refuse, DeleteRequest, StoredRun};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

type ApiResult<T> = std::result::Result<T, Response>;

// ------------------------------------------------------------------ pure ----

/// A request served here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    Diff {
        name: String,
        number: String,
        older: String,
    },
    Append(String, String),
    Rename(String),
    Delete,
    Retention(String),
    PatternArtifacts,
}

fn decode(segment: &str) -> String {
    urlencoding::decode(segment)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| segment.to_string())
}

fn query_value(query: Option<&str>, key: &str) -> Option<String> {
    super::storage::parse_query(query)
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| decode(&v.unwrap_or_default().replace('+', " ")))
}

/// The verb `rest` (the path after `api/build`) names, if it is one of ours.
pub fn verb(method: &Method, rest: &str, query: Option<&str>) -> Option<Verb> {
    let rest = rest.strip_prefix('/')?.trim_end_matches('/');
    let segs: Vec<String> = rest.split('/').map(decode).collect();
    if segs.iter().any(String::is_empty) {
        return None;
    }
    let s: Vec<&str> = segs.iter().map(String::as_str).collect();
    if *method == Method::GET {
        let older = query_value(query, "diff")?;
        return match s.as_slice() {
            [n, r] => Some(Verb::Diff {
                name: n.to_string(),
                number: r.to_string(),
                older,
            }),
            _ => None,
        };
    }
    if *method != Method::POST {
        return None;
    }
    match s.as_slice() {
        ["append", n, r] => Some(Verb::Append(n.to_string(), r.to_string())),
        ["rename", n] => Some(Verb::Rename(n.to_string())),
        ["delete"] => Some(Verb::Delete),
        ["retention", n] => Some(Verb::Retention(n.to_string())),
        ["patternArtifacts"] => Some(Verb::PatternArtifacts),
        _ => None,
    }
}

/// The token scope a verb needs.
fn required_scope(v: &Verb) -> Option<&'static str> {
    match v {
        Verb::Diff { .. } | Verb::PatternArtifacts => None,
        Verb::Delete | Verb::Retention(_) => Some("delete:artifacts"),
        Verb::Append(..) | Verb::Rename(_) => Some("write:artifacts"),
    }
}

fn str_of(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| str_of(Some(x))).collect())
        .unwrap_or_default()
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// A `POST api/build/delete` body: the build name and the request.
pub fn delete_body(body: &[u8]) -> Result<(String, DeleteRequest), String> {
    let v: Value =
        serde_json::from_slice(body).map_err(|_| "Invalid delete request".to_string())?;
    let name = str_of(v.get("buildName")).ok_or("Build name is required")?;
    let req = DeleteRequest {
        numbers: strings(v.get("buildNumbers")),
        artifacts: truthy(v.get("deleteArtifacts")),
        all: truthy(v.get("deleteAll")),
    };
    if !req.all && req.numbers.is_empty() {
        return Err("Please provide build numbers or deleteAll".into());
    }
    Ok((name, req))
}

/// A `POST api/build/retention` body (REQ-AF-BUILDS-010).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Retention {
    pub count: Option<i64>,
    pub minimum: Option<DateTime<Utc>>,
    pub keep: Vec<String>,
    pub delete_artifacts: bool,
}

pub const COUNT_NOT_POSITIVE: &str = "Max count retention needs to be a positive number";

pub fn retention(body: &[u8]) -> Result<Retention, String> {
    let v: Value = if body.iter().all(u8::is_ascii_whitespace) {
        json!({})
    } else {
        serde_json::from_slice(body).map_err(|_| "Invalid retention request".to_string())?
    };
    let count = match v.get("count") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::Number(n)) => Some(n.as_i64().ok_or(COUNT_NOT_POSITIVE)?),
        Some(Value::String(s)) => Some(s.trim().parse::<i64>().map_err(|_| COUNT_NOT_POSITIVE)?),
        Some(_) => return Err(COUNT_NOT_POSITIVE.into()),
    };
    if count.is_some_and(|c| c < 1) {
        return Err(COUNT_NOT_POSITIVE.into());
    }
    let minimum = match v.get("minimumBuildDate") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(
            builds::parse_started(s.trim())
                .ok_or_else(|| format!("Invalid minimumBuildDate '{s}'"))?
                .with_timezone(&Utc),
        ),
        Some(Value::Number(n)) => n.as_i64().and_then(DateTime::<Utc>::from_timestamp_millis),
        Some(_) => return Err("Invalid minimumBuildDate".into()),
    };
    Ok(Retention {
        count,
        minimum,
        keep: strings(v.get("buildNumbersNotToBeDiscarded")),
        delete_artifacts: truthy(v.get("deleteBuildArtifacts")),
    })
}

/// Indices of the runs (newest first, as `(number, started)`) a retention
/// discards: excluded numbers survive and do not count; of the rest the
/// newest `count` stay and those started before `minimum` go.
pub fn discarded(runs: &[(String, DateTime<Utc>)], r: &Retention) -> Vec<usize> {
    let mut out = Vec::new();
    let mut kept = 0i64;
    for (i, (number, started)) in runs.iter().enumerate() {
        if r.keep.contains(number) {
            continue;
        }
        let too_old = r.minimum.is_some_and(|m| *started < m);
        let over = r.count.is_some_and(|c| kept >= c);
        if too_old || over {
            out.push(i);
        } else {
            kept += 1;
        }
    }
    out
}

/// The modules an append body carries: a JSON array of objects.
pub fn append_modules(body: &[u8]) -> Result<Vec<Value>, String> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Array(a)) if a.iter().all(Value::is_object) => Ok(a),
        _ => Err("The request body must be a JSON array of build modules".into()),
    }
}

/// `body` with `modules` extended by `more`.
pub fn appended(mut body: Value, more: Vec<Value>) -> Value {
    if let Some(obj) = body.as_object_mut() {
        let modules = obj
            .entry("modules")
            .or_insert_with(|| Value::Array(Vec::new()));
        if !modules.is_array() {
            *modules = Value::Array(Vec::new());
        }
        if let Some(list) = modules.as_array_mut() {
            list.extend(more);
        }
    }
    body
}

/// One `patternArtifacts` request entry: `(buildName, buildNumber)`.
pub fn pattern_requests(body: &[u8]) -> Result<Vec<(String, String)>, String> {
    let Ok(Value::Array(list)) = serde_json::from_slice::<Value>(body) else {
        return Err("The request body must be a JSON array".into());
    };
    Ok(list
        .iter()
        .filter_map(|e| Some((str_of(e.get("buildName"))?, str_of(e.get("buildNumber"))?)))
        .collect())
}

// ----------------------------------------------------------------- diff ----

/// `(module id, key, entry)` of every element of `field` in every module.
fn module_items<'a>(body: &'a Value, field: &str, key: &str) -> Vec<(String, String, &'a Value)> {
    let mut out = Vec::new();
    for m in body
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let module = str_of(m.get("id")).unwrap_or_default();
        for e in m.get(field).and_then(Value::as_array).into_iter().flatten() {
            let k = str_of(e.get(key))
                .or_else(|| str_of(e.get("name")))
                .or_else(|| str_of(e.get("id")))
                .unwrap_or_default();
            out.push((module.clone(), k, e));
        }
    }
    out
}

fn fingerprint(e: &Value) -> Value {
    for k in ["sha1", "sha256", "md5"] {
        if let Some(v) = str_of(e.get(k)) {
            return Value::String(v);
        }
    }
    e.clone()
}

fn diff_entry(
    fields: &[&str],
    module: &str,
    cur: Option<&Value>,
    old: Option<&Value>,
    status: &str,
) -> Value {
    let mut o = Map::new();
    let main = cur.or(old);
    for f in fields {
        if let Some(v) = main.and_then(|e| e.get(*f)) {
            o.insert((*f).to_string(), v.clone());
        }
        if let Some(v) = old.and_then(|e| e.get(*f)) {
            let mut d = String::from("diff");
            let mut cs = f.chars();
            if let Some(c) = cs.next() {
                d.extend(c.to_uppercase());
                d.push_str(cs.as_str());
            }
            o.insert(d, v.clone());
        }
    }
    o.insert("module".into(), Value::String(module.to_string()));
    o.insert("status".into(), Value::String(status.to_uppercase()));
    Value::Object(o)
}

fn empty_sets() -> Map<String, Value> {
    let mut m = Map::new();
    for k in ["new", "updated", "unchanged", "removed"] {
        m.insert(k.into(), Value::Array(Vec::new()));
    }
    m
}

fn push(sets: &mut Map<String, Value>, set: &str, v: Value) {
    if let Some(Value::Array(a)) = sets.get_mut(set) {
        a.push(v);
    }
}

fn diff_list(new: &Value, old: &Value, field: &str, key: &str, fields: &[&str]) -> Value {
    let cur = module_items(new, field, key);
    let before = module_items(old, field, key);
    let index: HashMap<(&str, &str), &Value> = before
        .iter()
        .map(|(m, k, e)| ((m.as_str(), k.as_str()), *e))
        .collect();
    let now: std::collections::HashSet<(&str, &str)> = cur
        .iter()
        .map(|(m, k, _)| (m.as_str(), k.as_str()))
        .collect();
    let mut sets = empty_sets();
    for (m, k, e) in &cur {
        match index.get(&(m.as_str(), k.as_str())) {
            None => push(
                &mut sets,
                "new",
                diff_entry(fields, m, Some(e), None, "new"),
            ),
            Some(o) if fingerprint(o) == fingerprint(e) => push(
                &mut sets,
                "unchanged",
                diff_entry(fields, m, Some(e), Some(o), "unchanged"),
            ),
            Some(o) => push(
                &mut sets,
                "updated",
                diff_entry(fields, m, Some(e), Some(o), "updated"),
            ),
        }
    }
    for (m, k, o) in &before {
        if !now.contains(&(m.as_str(), k.as_str())) {
            push(
                &mut sets,
                "removed",
                diff_entry(fields, m, None, Some(o), "removed"),
            );
        }
    }
    Value::Object(sets)
}

fn diff_properties(new: &Value, old: &Value) -> Value {
    let props = |b: &Value| -> Map<String, Value> {
        b.get("properties")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    let (cur, before) = (props(new), props(old));
    let mut sets = empty_sets();
    for (k, v) in &cur {
        let (set, entry) = match before.get(k) {
            None => ("new", json!({"key": k, "value": v, "status": "NEW"})),
            Some(o) if o == v => (
                "unchanged",
                json!({"key": k, "value": v, "diffValue": o, "status": "UNCHANGED"}),
            ),
            Some(o) => (
                "updated",
                json!({"key": k, "value": v, "diffValue": o, "status": "UPDATED"}),
            ),
        };
        push(&mut sets, set, entry);
    }
    for (k, o) in &before {
        if !cur.contains_key(k) {
            push(
                &mut sets,
                "removed",
                json!({"key": k, "value": o, "diffValue": o, "status": "REMOVED"}),
            );
        }
    }
    Value::Object(sets)
}

/// The `?diff=` answer for the run `new` against the run `old` (005).
pub fn diff(new: &Value, old: &Value) -> Value {
    json!({
        "artifacts": diff_list(new, old, "artifacts", "name",
            &["name", "type", "sha1", "sha256", "md5", "path"]),
        "dependencies": diff_list(new, old, "dependencies", "id",
            &["id", "type", "scopes", "sha1", "sha256", "md5"]),
        "properties": diff_properties(new, old),
    })
}

// --------------------------------------------------------------- handler ----

/// Serve `verb` for the caller of `request`.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    mut request: Request,
    verb: Verb,
) -> Response {
    let user = match builds::caller(auth, &mut request).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    if let Some(scope) = required_scope(&verb) {
        if !user.has_scope(scope) {
            return refuse(
                StatusCode::FORBIDDEN,
                format!("The token does not carry the {scope} scope"),
            );
        }
    }
    let result = match verb {
        Verb::Diff {
            name,
            number,
            older,
        } => serve_diff(state, auth, &user, request, (&name, &number, &older)).await,
        Verb::Append(n, r) => append(state, auth, &user, request, &n, &r).await,
        Verb::Rename(n) => rename(state, auth, &user, request, &n).await,
        Verb::Delete => bulk_delete(state, auth, native, &user, request).await,
        Verb::Retention(n) => retain(state, auth, native, &user, request, &n).await,
        Verb::PatternArtifacts => pattern_artifacts(state, auth, &user, request).await,
    };
    result.unwrap_or_else(|r| r)
}

async fn seen_by(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    secret: Option<String>,
) -> ApiResult<builds::BuildViewer> {
    builds::viewer(state, auth, user, secret).await
}

/// The newest visible run of `name`/`number`.
async fn latest(
    state: &SharedState,
    viewer: &builds::BuildViewer,
    name: &str,
    number: &str,
) -> ApiResult<Option<StoredRun>> {
    let numbers = [number.to_string()];
    Ok(builds::visible_runs(state, viewer, name, Some(&numbers))
        .await?
        .into_iter()
        .next())
}

async fn body_of(request: Request) -> ApiResult<Vec<u8>> {
    builds::read_body(request.into_body()).await
}

async fn serve_diff(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    request: Request,
    (name, number, older): (&str, &str, &str),
) -> ApiResult<Response> {
    let secret = presented_secret(request.headers());
    let viewer = seen_by(state, auth, user, secret).await?;
    let cur = latest(state, &viewer, name, number)
        .await?
        .ok_or_else(|| builds::no_build(name, number))?;
    let old = latest(state, &viewer, name, older)
        .await?
        .ok_or_else(|| builds::no_build(name, older))?;
    let cur = builds::confined(state, user, cur.body).await?;
    let old = builds::confined(state, user, old.body).await?;
    Ok(Json(diff(&cur, &old)).into_response())
}

fn not_found(name: &str, number: &str) -> Response {
    refuse(
        StatusCode::NOT_FOUND,
        format!("The build {name}/{number} is not found"),
    )
}

fn may_not_change(user: &AuthExtension, name: &str, number: &str) -> Response {
    refuse(
        StatusCode::FORBIDDEN,
        format!(
            "User '{}' may not change build {name}/{number}",
            user.username
        ),
    )
}

async fn append(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    request: Request,
    name: &str,
    number: &str,
) -> ApiResult<Response> {
    let secret = presented_secret(request.headers());
    let viewer = seen_by(state, auth, user, secret).await?;
    let modules =
        append_modules(&body_of(request).await?).map_err(|m| refuse(StatusCode::BAD_REQUEST, m))?;
    let run = latest(state, &viewer, name, number)
        .await?
        .ok_or_else(|| not_found(name, number))?;
    if !builds::may_change(user, run.owner) {
        return Err(may_not_change(user, name, number));
    }
    let body = appended(run.body, modules);
    build_runs::replace_body(&state.db, name, number, run.started, &body)
        .await
        .map_err(builds::db_err)?;
    build_runs::mirror(
        state,
        &build_runs::Run {
            name,
            number,
            started: run.started,
            body: &body,
            build_id: None,
            created_by: run.owner.unwrap_or(user.user_id),
        },
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn rename(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    request: Request,
    name: &str,
) -> ApiResult<Response> {
    let to = query_value(request.uri().query(), "to")
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| {
            refuse(
                StatusCode::BAD_REQUEST,
                "Please state a new name for the build using the 'to' parameter",
            )
        })?;
    let secret = presented_secret(request.headers());
    let viewer = seen_by(state, auth, user, secret).await?;
    let runs = builds::visible_runs(state, &viewer, name, None).await?;
    if runs.is_empty() {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!("No build was found for build name: {name}"),
        ));
    }
    if let Some(r) = runs.iter().find(|r| !builds::may_change(user, r.owner)) {
        return Err(may_not_change(user, name, &r.number));
    }
    // The target name is changed too: its runs the caller cannot see or
    // change are not merged into (M3 of the wave-core review).
    let joined = builds::visible_runs(state, &viewer, &to, None).await?;
    if let Some(r) = joined.iter().find(|r| !builds::may_change(user, r.owner)) {
        return Err(may_not_change(user, &to, &r.number));
    }
    if build_runs::run_count(&state.db, &to)
        .await
        .map_err(builds::db_err)?
        > joined.len() as i64
    {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            format!("User '{}' may not change build {to}", user.username),
        ));
    }
    let checked: Vec<(String, DateTime<Utc>)> =
        runs.iter().map(|r| (r.number.clone(), r.started)).collect();
    let (state2, from, to2, by) = (state.clone(), name.to_string(), to.clone(), user.user_id);
    let mut task = super::tasks::start("build-rename", format!("Rename build {from} to {to}"));
    tokio::spawn(async move {
        match build_runs::rename(&state2.db, &from, &to2, &checked).await {
            Ok(moved) => {
                let old: Vec<(String, DateTime<Utc>)> =
                    moved.iter().map(|(n, t, ..)| (n.clone(), *t)).collect();
                build_runs::unmirror(&state2, &from, &old).await;
                for (number, started, body, owner) in &moved {
                    let run = build_runs::Run {
                        name: &to2,
                        number,
                        started: *started,
                        body,
                        build_id: None,
                        created_by: owner.unwrap_or(by),
                    };
                    build_runs::mirror(&state2, &run).await;
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, build = %from, "build rename failed");
                task.fail();
            }
        }
        drop(task);
    });
    Ok(builds::text(
        StatusCode::OK,
        format!("Build renaming of '{name}' to '{to}' was successfully started.\n"),
    ))
}

async fn bulk_delete(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    user: &AuthExtension,
    request: Request,
) -> ApiResult<Response> {
    let secret = presented_secret(request.headers());
    let (parts, body) = request.into_parts();
    let (name, req) = delete_body(&builds::read_body(body).await?)
        .map_err(|m| refuse(StatusCode::BAD_REQUEST, m))?;
    builds::delete_builds(state, auth, native, user, (&parts, secret), &name, &req).await
}

async fn retain(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    user: &AuthExtension,
    request: Request,
    name: &str,
) -> ApiResult<Response> {
    let secret = presented_secret(request.headers());
    let viewer = seen_by(state, auth, user, secret).await?;
    let (parts, body) = request.into_parts();
    let rule = retention(&builds::read_body(body).await?)
        .map_err(|m| builds::text(StatusCode::BAD_REQUEST, m))?;
    let runs = builds::visible_runs(state, &viewer, name, None).await?;
    let keys: Vec<(String, DateTime<Utc>)> =
        runs.iter().map(|r| (r.number.clone(), r.started)).collect();
    let drop_at = discarded(&keys, &rule);
    if drop_at.is_empty() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let doomed: Vec<StoredRun> = runs
        .into_iter()
        .enumerate()
        .filter(|(i, _)| drop_at.contains(i))
        .map(|(_, r)| r)
        .collect();
    let failed = builds::discard(
        state,
        auth,
        native,
        user,
        &parts,
        name,
        doomed,
        rule.delete_artifacts,
    )
    .await?
    .failed;
    if !failed.is_empty() {
        tracing::warn!(build = %name, ?failed, "retention left artifacts behind");
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn pattern_artifacts(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &AuthExtension,
    request: Request,
) -> ApiResult<Response> {
    let secret = presented_secret(request.headers());
    let viewer = seen_by(state, auth, user, secret).await?;
    let wanted = pattern_requests(&body_of(request).await?)
        .map_err(|m| refuse(StatusCode::BAD_REQUEST, m))?;
    let mut out = Vec::new();
    for (name, number) in wanted {
        let run = if number == "LATEST" {
            builds::visible_runs(state, &viewer, &name, None)
                .await?
                .into_iter()
                .next()
        } else {
            latest(state, &viewer, &name, &number).await?
        };
        if let Some(run) = run {
            out.push(json!({
                "buildName": name,
                "buildNumber": run.number,
                "started": builds::started_text(&run.body, run.started),
            }));
        }
    }
    Ok(Json(Value::Array(out)).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn verbs_are_recognised() {
        let post = Method::POST;
        assert_eq!(
            verb(&post, "/append/a%20b/1", None),
            Some(Verb::Append("a b".into(), "1".into()))
        );
        assert_eq!(
            verb(&post, "/rename/x", Some("to=y")),
            Some(Verb::Rename("x".into()))
        );
        assert_eq!(verb(&post, "/delete", None), Some(Verb::Delete));
        assert_eq!(
            verb(&post, "/retention/x", Some("async=false")),
            Some(Verb::Retention("x".into()))
        );
        assert_eq!(
            verb(&post, "/patternArtifacts", None),
            Some(Verb::PatternArtifacts)
        );
        assert_eq!(verb(&post, "", None), None);
        assert_eq!(verb(&post, "/promote/a/1", None), None);
        assert_eq!(verb(&Method::PUT, "/delete", None), None);
        assert_eq!(
            verb(&Method::GET, "/n/2", Some("diff=1")),
            Some(Verb::Diff {
                name: "n".into(),
                number: "2".into(),
                older: "1".into()
            })
        );
        assert_eq!(verb(&Method::GET, "/n/2", Some("started=x")), None);
        assert_eq!(verb(&Method::GET, "/n", Some("diff=1")), None);
        assert_eq!(required_scope(&Verb::Delete), Some("delete:artifacts"));
        assert_eq!(required_scope(&Verb::PatternArtifacts), None);
        assert_eq!(
            required_scope(&Verb::Rename("x".into())),
            Some("write:artifacts")
        );
    }

    #[test]
    fn delete_bodies() {
        let (n, r) =
            delete_body(br#"{"buildName":"b","buildNumbers":["1",2],"deleteArtifacts":true}"#)
                .unwrap();
        assert_eq!(n, "b");
        assert_eq!(r.numbers, vec!["1", "2"]);
        assert!(r.artifacts && !r.all);
        let (_, r) = delete_body(br#"{"buildName":"b","deleteAll":true}"#).unwrap();
        assert!(r.all);
        assert!(delete_body(br#"{"buildNumbers":["1"]}"#).is_err());
        assert!(delete_body(br#"{"buildName":"b"}"#).is_err());
        assert!(delete_body(b"nope").is_err());
    }

    fn day(d: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, d, 0, 0, 0).unwrap()
    }

    #[test]
    fn retention_rules() {
        assert_eq!(retention(b"").unwrap(), Retention::default());
        assert_eq!(
            retention(br#"{"count":0}"#).unwrap_err(),
            COUNT_NOT_POSITIVE
        );
        assert_eq!(
            retention(br#"{"count":"-1"}"#).unwrap_err(),
            COUNT_NOT_POSITIVE
        );
        let r = retention(
            br#"{"count":"2","minimumBuildDate":"2026-01-03T00:00:00.000+0000",
                "buildNumbersNotToBeDiscarded":null,"deleteBuildArtifacts":true}"#,
        )
        .unwrap();
        assert_eq!(r.count, Some(2));
        assert_eq!(r.minimum, Some(day(3)));
        assert!(r.delete_artifacts && r.keep.is_empty());
        assert!(retention(br#"{"minimumBuildDate":"soon"}"#).is_err());
        assert!(retention(b"[").is_err());

        let runs: Vec<(String, DateTime<Utc>)> =
            (1..=5).rev().map(|i| (i.to_string(), day(i))).collect();
        let keep = |r: &Retention| -> Vec<String> {
            let gone = discarded(&runs, r);
            runs.iter()
                .enumerate()
                .filter(|(i, _)| !gone.contains(i))
                .map(|(_, (n, _))| n.clone())
                .collect()
        };
        assert_eq!(keep(&Retention::default()), ["5", "4", "3", "2", "1"]);
        let count = |c, k: &[&str]| Retention {
            count: Some(c),
            keep: k.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        assert_eq!(keep(&count(3, &[])), ["5", "4", "3"]);
        assert_eq!(keep(&count(1, &["3"])), ["5", "3"]);
        let dated = Retention {
            minimum: Some(day(4)),
            keep: vec!["1".into()],
            ..Default::default()
        };
        assert_eq!(keep(&dated), ["5", "4", "1"]);
    }

    #[test]
    fn appended_modules() {
        assert!(append_modules(br#"{"id":"x"}"#).is_err());
        assert!(append_modules(br#"[1]"#).is_err());
        let m = append_modules(br#"[{"id":"b"}]"#).unwrap();
        let b = appended(json!({"modules":[{"id":"a"}]}), m.clone());
        assert_eq!(b["modules"], json!([{"id":"a"},{"id":"b"}]));
        assert_eq!(appended(json!({}), m)["modules"], json!([{"id":"b"}]));
    }

    #[test]
    fn pattern_bodies() {
        assert!(pattern_requests(b"{}").is_err());
        assert_eq!(
            pattern_requests(br#"[{"buildName":"n","buildNumber":2,"filePattern":"*"},{"x":1}]"#)
                .unwrap(),
            vec![("n".to_string(), "2".to_string())]
        );
    }

    #[test]
    fn runs_are_compared() {
        let old = json!({
            "properties": {"K": "v", "gone": "x", "chg": "1"},
            "modules": [{"id": "m1",
                "artifacts": [{"name": "a.txt", "sha1": "11"}, {"name": "same", "sha1": "s"},
                              {"name": "old.txt", "sha1": "o"}],
                "dependencies": [{"id": "dep1", "sha1": "d1"}]}]
        });
        let new = json!({
            "properties": {"K": "v", "chg": "2", "add": "y"},
            "modules": [{"id": "m1",
                "artifacts": [{"name": "a.txt", "sha1": "22"}, {"name": "same", "sha1": "s"},
                              {"name": "new.txt", "sha1": "n"}],
                "dependencies": [{"id": "dep2", "sha1": "d2"}]}]
        });
        let d = diff(&new, &old);
        assert_eq!(d["artifacts"]["updated"][0]["name"], "a.txt");
        assert_eq!(d["artifacts"]["updated"][0]["diffName"], "a.txt");
        assert_eq!(d["artifacts"]["updated"][0]["diffSha1"], "11");
        assert_eq!(d["artifacts"]["updated"][0]["module"], "m1");
        assert_eq!(d["artifacts"]["unchanged"][0]["name"], "same");
        assert_eq!(d["artifacts"]["new"][0]["name"], "new.txt");
        assert_eq!(d["artifacts"]["removed"][0]["diffName"], "old.txt");
        assert_eq!(d["dependencies"]["removed"][0]["diffId"], "dep1");
        assert_eq!(d["dependencies"]["new"][0]["id"], "dep2");
        assert!(d["dependencies"]["new"][0].get("diffId").is_none());
        assert_eq!(d["properties"]["unchanged"][0]["key"], "K");
        assert_eq!(d["properties"]["updated"][0]["diffValue"], "1");
        assert_eq!(d["properties"]["new"][0]["key"], "add");
        assert_eq!(d["properties"]["removed"][0]["key"], "gone");
        let empty = diff(&json!({}), &json!({}));
        for k in ["artifacts", "dependencies", "properties"] {
            for s in ["new", "updated", "unchanged", "removed"] {
                assert_eq!(empty[k][s], json!([]));
            }
        }
    }
}
