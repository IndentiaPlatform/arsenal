//! The build cleanup API, `/artifactory/api/build_cleanup/...` (plan 5.8,
//! REQ-AF-BUILDS-022, 037), used by cleanup policies and the CLI.
//!
//! - `GET names`: every build name with its build repo and project;
//! - `POST numbers`: the runs of one name started before a bound, oldest
//!   first, paged by the `startedAfter` cursor;
//! - `DELETE <name>/<number>?project=&started=`: one run and the artifacts it
//!   lists, with counts.
//!
//! Only the `default` project exists, so project-admin access is instance
//! admin access: every route refuses anyone else with `403`.
//!
//! Dispatched from `content::dispatch` (the delete follows the run's
//! artifacts through the content handler, which needs the native router).

use axum::{
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use chrono::{DateTime, TimeZone, Utc};
use serde_json::{json, Value};

use super::access_tokens::presented_secret;
use super::auth::CompatAuthState;
use super::build_runs::DEFAULT_BUILD_REPO;
use super::builds::{self, db_err, refuse, StoredRun};
use crate::api::SharedState;

type ApiResult<T> = std::result::Result<T, Response>;

/// The only project.
pub const DEFAULT_PROJECT: &str = "default";
const DEFAULT_LIMIT: i64 = 1000;
const MAX_LIMIT: i64 = 5000;
const MAX_BUNDLES_LIMIT: i64 = 1000;

// ------------------------------------------------------------------ pure ----

/// A request served here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Names,
    Numbers,
    Delete(String, String),
}

/// The operation for `rest` (the path after `api/build_cleanup`).
pub fn op(method: &Method, rest: &str) -> Option<Op> {
    let rest = rest.strip_prefix('/')?.trim_end_matches('/');
    let segs: Vec<String> = rest
        .split('/')
        .map(|s| {
            urlencoding::decode(s)
                .map(|d| d.into_owned())
                .unwrap_or_else(|_| s.to_string())
        })
        .collect();
    if segs.iter().any(String::is_empty) {
        return None;
    }
    match (method, segs.as_slice()) {
        (&Method::GET, [n]) if n == "names" => Some(Op::Names),
        (&Method::POST, [n]) if n == "numbers" => Some(Op::Numbers),
        (&Method::DELETE, [name, number]) => Some(Op::Delete(name.clone(), number.clone())),
        _ => None,
    }
}

/// A validated `numbers` request. `page`, `includePatterns` and the release
/// bundle fields are accepted and have no effect (no bundles exist).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumbersRequest {
    pub name: String,
    pub before: i64,
    pub after: Option<i64>,
    pub limit: i64,
}

/// A field as epoch millis / integer, given as a JSON number or a string.
fn int(v: &Value, key: &str) -> Option<Option<i64>> {
    match v.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::Number(n)) => n.as_i64().map(Some),
        Some(Value::String(s)) if s.trim().is_empty() => Some(None),
        Some(Value::String(s)) => s.trim().parse().ok().map(Some),
        Some(_) => None,
    }
}

fn present(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Validate a `numbers` body (REQ-AF-BUILDS-022/037 messages, in this order).
pub fn numbers_request(body: &[u8]) -> Result<NumbersRequest, String> {
    let v: Value = serde_json::from_slice(body).map_err(|_| "Invalid request body".to_string())?;
    if !v.is_object() {
        return Err("Invalid request body".into());
    }
    let name = present(&v, "buildName").ok_or("Name is required")?;
    present(&v, "project").ok_or("Project is required")?;
    let before = int(&v, "startedBefore")
        .ok_or("Started before must be epoch milliseconds")?
        .ok_or("Started before is required")?;
    let after = int(&v, "startedAfter").ok_or("Started after must be epoch milliseconds")?;
    let limit = match int(&v, "limit") {
        Some(None) => DEFAULT_LIMIT,
        Some(Some(l)) if (1..=MAX_LIMIT).contains(&l) => l,
        _ => return Err(format!("Limit must be between 1 and {MAX_LIMIT}")),
    };
    match int(&v, "releaseBundlesLimit") {
        Some(None) => {}
        Some(Some(b)) if (1..=MAX_BUNDLES_LIMIT).contains(&b) => {}
        _ => {
            return Err(format!(
                "Bundles limit must be between 1 and {MAX_BUNDLES_LIMIT}"
            ))
        }
    }
    Ok(NumbersRequest {
        name,
        before,
        after,
        limit,
    })
}

/// A `numbers` row: number, started, recorded principal, publisher's name.
type RunRow = (String, DateTime<Utc>, Option<String>, Option<String>);

/// One listed run: `(number, started millis, createdBy)`.
pub type Listed = (String, i64, String);

/// The `numbers` answer; `nextStartedAfter` is the last listed `started`.
pub fn numbers_body(name: &str, rows: &[Listed]) -> Value {
    let next = rows.last().map_or(0, |(_, t, _)| *t);
    json!({
        "repo": DEFAULT_BUILD_REPO,
        "buildName": name,
        "buildNumbers": rows
            .iter()
            .map(|(n, t, by)| json!({
                "number": n,
                "started": t,
                "createdBy": by,
                "releaseBundles": [],
            }))
            .collect::<Vec<_>>(),
        "nextStartedAfter": next,
    })
}

/// The `names` answer.
pub fn names_body(names: &[String]) -> Value {
    json!({
        "builds": names
            .iter()
            .map(|n| json!({
                "buildName": n,
                "buildRepo": DEFAULT_BUILD_REPO,
                "projectKey": DEFAULT_PROJECT,
                "projectName": DEFAULT_PROJECT,
            }))
            .collect::<Vec<_>>(),
    })
}

/// The `project` and `started` query params of a delete, validated.
pub fn delete_params(query: &[(String, Option<String>)]) -> Result<(String, i64), String> {
    let get = |k: &str| {
        query
            .iter()
            .find(|(n, _)| n == k)
            .and_then(|(_, v)| v.as_deref())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let started = get("started").ok_or("The 'started' query param is required")?;
    get("project").ok_or("The 'project' query param is required")?;
    let millis = started
        .parse::<i64>()
        .map_err(|_| format!("Invalid 'started' query param '{started}'"))?;
    Ok((started.to_string(), millis))
}

/// `404 "Build not found: <buildRepo>/<name>/<number>-<started>.json"`.
pub fn not_found_message(name: &str, number: &str, started: &str) -> String {
    format!("Build not found: {DEFAULT_BUILD_REPO}/{name}/{number}-{started}.json")
}

// --------------------------------------------------------------- handler ----

pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    mut request: Request,
    op: Op,
) -> Response {
    let user = match builds::caller(auth, &mut request).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    if let Some(why) = super::auth::unscoped_admin_refusal(&user) {
        return refuse(StatusCode::FORBIDDEN, why);
    }
    let result = match op {
        Op::Names => names(state).await,
        Op::Numbers => numbers(state, request).await,
        Op::Delete(name, number) => {
            delete(state, auth, native, &user, request, (&name, &number)).await
        }
    };
    result.unwrap_or_else(|e| e)
}

async fn names(state: &SharedState) -> ApiResult<Response> {
    let names: Vec<String> =
        arsenal_store::query_scalar("SELECT DISTINCT name FROM compat_build_info ORDER BY name")
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?;
    Ok(Json(names_body(&names)).into_response())
}

fn millis(t: i64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(t)
        .single()
        .unwrap_or(DateTime::<Utc>::MIN_UTC)
}

async fn numbers(state: &SharedState, request: Request) -> ApiResult<Response> {
    let body = builds::read_body(request.into_body()).await?;
    let req = numbers_request(&body).map_err(|m| refuse(StatusCode::BAD_REQUEST, m))?;
    let rows: Vec<RunRow> = arsenal_store::query_as(
        "SELECT c.number, c.started, c.body->>'artifactoryPrincipal', u.username \
         FROM compat_build_info c LEFT JOIN users u ON u.id = c.created_by \
         WHERE c.name = $1 AND c.started < $2 \
           AND ($3::timestamptz IS NULL OR c.started > $3) \
         ORDER BY c.started ASC, c.number ASC LIMIT $4",
    )
    .bind(&req.name)
    .bind(millis(req.before))
    .bind(req.after.map(millis))
    .bind(req.limit)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let listed: Vec<Listed> = rows
        .into_iter()
        .map(|(n, t, principal, user)| {
            let by = principal
                .filter(|p| !p.is_empty())
                .or(user)
                .unwrap_or_default();
            (n, t.timestamp_millis(), by)
        })
        .collect();
    Ok(Json(numbers_body(&req.name, &listed)).into_response())
}

async fn delete(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    user: &crate::api::middleware::auth::AuthExtension,
    request: Request,
    (name, number): (&str, &str),
) -> ApiResult<Response> {
    let query = super::storage::parse_query(request.uri().query());
    let (raw, at) = delete_params(&query).map_err(|m| refuse(StatusCode::BAD_REQUEST, m))?;
    let secret = presented_secret(request.headers());
    let viewer = builds::viewer(state, auth, user, secret).await?;
    let numbers = [number.to_string()];
    let runs: Vec<StoredRun> = builds::visible_runs(state, &viewer, name, Some(&numbers))
        .await?
        .into_iter()
        .filter(|r| r.started.timestamp_millis() == at)
        .collect();
    if runs.is_empty() {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            not_found_message(name, number, &raw),
        ));
    }
    let (parts, _) = request.into_parts();
    let done = builds::discard(state, auth, native, user, &parts, name, runs, true).await?;
    if !done.failed.is_empty() {
        tracing::warn!(build = %name, failed = ?done.failed, "build cleanup left artifacts behind");
    }
    Ok(Json(json!({
        "status": "SUCCESS",
        "totalArtifactsCount": done.listed,
        "deletedArtifactsCount": done.deleted,
        "deletedArtifactsVirtualBytes": done.bytes,
    }))
    .into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn op_routes() {
        assert_eq!(op(&Method::GET, "/names"), Some(Op::Names));
        assert_eq!(op(&Method::POST, "/numbers"), Some(Op::Numbers));
        assert_eq!(
            op(&Method::DELETE, "/a%2Fb/7"),
            Some(Op::Delete("a/b".into(), "7".into()))
        );
        assert_eq!(op(&Method::GET, "/numbers"), None);
        assert_eq!(op(&Method::DELETE, "/a//7"), None);
        assert_eq!(op(&Method::GET, ""), None);
        assert_eq!(op(&Method::GET, "s/names"), None);
    }

    fn msg(body: &str) -> String {
        numbers_request(body.as_bytes()).unwrap_err()
    }

    #[test]
    fn numbers_validation() {
        assert_eq!(
            msg(r#"{"project":"default","startedBefore":"1"}"#),
            "Name is required"
        );
        assert_eq!(
            msg(r#"{"buildName":"b","startedBefore":"1"}"#),
            "Project is required"
        );
        assert_eq!(
            msg(r#"{"buildName":"b","project":"default"}"#),
            "Started before is required"
        );
        let b = r#""buildName":"b","project":"default","startedBefore":"10""#;
        for bad in [r#""limit":0"#, r#""limit":5001"#, r#""limit":"x""#] {
            assert_eq!(
                msg(&format!("{{{b},{bad}}}")),
                "Limit must be between 1 and 5000"
            );
        }
        for bad in [
            r#""releaseBundlesLimit":0"#,
            r#""releaseBundlesLimit":1001"#,
        ] {
            assert_eq!(
                msg(&format!("{{{b},{bad}}}")),
                "Bundles limit must be between 1 and 1000"
            );
        }
        let ok = numbers_request(
            format!(
                r#"{{{b},"limit":5000,"releaseBundlesLimit":1000,"startedAfter":"4","page":2,"includePatterns":["x*"]}}"#
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(
            ok,
            NumbersRequest {
                name: "b".into(),
                before: 10,
                after: Some(4),
                limit: 5000
            }
        );
        let dflt = numbers_request(format!("{{{b}}}").as_bytes()).unwrap();
        assert_eq!((dflt.limit, dflt.after), (1000, None));
        assert!(numbers_request(b"[]").is_err());
    }

    #[test]
    fn bodies() {
        let v = numbers_body(
            "b",
            &[("1".into(), 5, "admin".into()), ("2".into(), 9, "u".into())],
        );
        assert_eq!(v["repo"], "artifactory-build-info");
        assert_eq!(v["nextStartedAfter"], 9);
        assert_eq!(v["buildNumbers"][0]["started"], 5);
        assert_eq!(v["buildNumbers"][1]["createdBy"], "u");
        assert!(v["buildNumbers"][0]["releaseBundles"].is_array());
        assert_eq!(numbers_body("b", &[])["nextStartedAfter"], 0);
        let n = names_body(&["x".into()]);
        assert_eq!(n["builds"][0]["projectKey"], "default");
        assert_eq!(n["builds"][0]["buildRepo"], "artifactory-build-info");
    }

    #[test]
    fn delete_validation() {
        let q = |p: &[(&str, &str)]| -> Vec<(String, Option<String>)> {
            p.iter()
                .map(|(k, v)| (k.to_string(), Some(v.to_string())))
                .collect()
        };
        assert_eq!(
            delete_params(&q(&[("project", "default")])).unwrap_err(),
            "The 'started' query param is required"
        );
        assert_eq!(
            delete_params(&q(&[("started", "5")])).unwrap_err(),
            "The 'project' query param is required"
        );
        assert!(delete_params(&q(&[("started", "x"), ("project", "default")])).is_err());
        assert_eq!(
            delete_params(&q(&[("started", "5"), ("project", "default")])).unwrap(),
            ("5".into(), 5)
        );
        assert_eq!(
            not_found_message("n", "7", "5"),
            "Build not found: artifactory-build-info/n/7-5.json"
        );
    }
}
