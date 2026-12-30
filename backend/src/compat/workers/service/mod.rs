//! The worker service (PLAN-rest 5.1, REQ-WORKERS-020..044 [LATER]), gated by
//! the `workers.enabled` setting (off by default, like the original's trial,
//! which runs no worker service).
//!
//! Off: every `/worker/...` path and the runtime worker-events route answer
//! the platform router's `404 page not found`, so the conformance probes
//! keep SKIPping. On: `/worker/api/v1|v2/...` is served here: system probes,
//! worker CRUD, the action catalogue, test-runs, HTTP execution, execution
//! history and rerun, alerts, and the runtime worker-events stream. Worker
//! code runs out of process in Deno ([`runtime`]).
//!
//! Authentication is bearer-only (Basic and invalid tokens get `401`); the
//! management routes need an admin token, `execute` also takes a non-admin
//! token for a `shared` worker. Errors use `{"errors":[{"status","message"}]}`.

pub mod exec;
pub mod hooks;
pub mod model;
pub mod runtime;
pub mod schedule;
pub mod store;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use serde_json::{json, Map, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::later::edge::router_404;
use crate::compat::later::{jfbus, settings};

/// The runtime service's worker-events route (REQ-WORKERS-036).
pub const RUNTIME_EVENTS: &str = "/runtime/api/v1/workers/events";

/// Largest request body read.
const MAX_BODY: usize = 4 * 1024 * 1024;

fn json_resp(status: StatusCode, body: &Value) -> Response {
    let mut r = (status, body.to_string()).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r
}

fn err(status: StatusCode, message: &str) -> Response {
    json_resp(status, &model::errors(status.as_u16(), message))
}

fn empty(status: StatusCode) -> Response {
    (status, Body::empty()).into_response()
}

fn text(body: &'static str) -> Response {
    let mut r = (StatusCode::OK, body).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r
}

/// The authenticated caller of a request.
pub enum Caller {
    /// No `Authorization` header.
    Anonymous,
    /// Credentials that are not a valid bearer token (Basic, bad token).
    Refused,
    /// A valid bearer token.
    User(Box<AuthExtension>, String),
}

impl Caller {
    pub async fn of(state: &SharedState, headers: &axum::http::HeaderMap) -> Self {
        if !headers.contains_key(header::AUTHORIZATION) {
            return Caller::Anonymous;
        }
        let Some(token) = jfbus::bearer(headers).map(str::to_owned) else {
            return Caller::Refused;
        };
        match jfbus::verify(state, &token).await {
            Some(ext) => Caller::User(Box::new(ext), token),
            None => Caller::Refused,
        }
    }
}

/// A request split into what the handlers need.
struct Call {
    method: Method,
    /// Segments after `/worker/api/` (`["v1","workers","k"]`).
    segs: Vec<String>,
    query: Map<String, Value>,
    body: Value,
}

fn query_map(q: Option<&str>) -> Map<String, Value> {
    url::form_urlencoded::parse(q.unwrap_or_default().as_bytes())
        .map(|(k, v)| (k.into_owned(), Value::String(v.into_owned())))
        .collect()
}

async fn gate(State(state): State<SharedState>, req: Request) -> Response {
    if !settings::workers_enabled(&state.db).await {
        return router_404();
    }
    let path = req.uri().path().to_string();
    let Some(rest) = path.strip_prefix("/worker/api/") else {
        return router_404();
    };
    let segs: Vec<String> = rest
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            urlencoding::decode(s)
                .map(|c| c.into_owned())
                .unwrap_or_else(|_| s.to_string())
        })
        .collect();
    let method = req.method().clone();
    // Anonymous probes.
    if method == Method::GET || method == Method::HEAD {
        match segs
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
        {
            ["v1", "system", "ping"] => return text("OK\n"),
            ["v1", "system", "liveness" | "readiness"] => {
                return json_resp(StatusCode::OK, &json!({"code": "OK"}))
            }
            _ => {}
        }
    }
    let caller = Caller::of(&state, req.headers()).await;
    let query = query_map(req.uri().query());
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a worker-service JSON request, capped at MAX_BODY (4 MiB) (#1608)
    let bytes = match axum::body::to_bytes(req.into_body(), MAX_BODY).await {
        Ok(b) => b,
        Err(_) => return err(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large"),
    };
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => return err(StatusCode::BAD_REQUEST, &format!("Invalid JSON body: {e}")),
        }
    };
    let (user, token) = match caller {
        Caller::User(u, t) => (u, t),
        Caller::Anonymous | Caller::Refused => {
            return err(
                StatusCode::UNAUTHORIZED,
                "Authentication required: use a bearer access token",
            )
        }
    };
    let call = Call {
        method,
        segs,
        query,
        body,
    };
    route(&state, &user, &token, call).await
}

async fn route(state: &SharedState, user: &AuthExtension, token: &str, c: Call) -> Response {
    let segs: Vec<&str> = c.segs.iter().map(String::as_str).collect();
    let (version, tail) = match segs.split_first() {
        Some((&v @ ("v1" | "v2"), tail)) => (v, tail),
        _ => return err(StatusCode::NOT_FOUND, "Not Found"),
    };
    let m = &c.method;
    // Routes any authenticated caller may use.
    match (m.as_str(), tail) {
        ("POST", ["execute", key]) => return execute(state, user, token, key, c.body).await,
        ("POST", ["system", "support", "bundle"]) => return support_bundle(state),
        ("PUT", ["system", "support", "bundle", _]) => return empty(StatusCode::NO_CONTENT),
        _ => {}
    }
    if !crate::compat::auth::is_unscoped_admin(user) {
        return err(
            StatusCode::FORBIDDEN,
            "Forbidden: the worker service requires an admin token",
        );
    }
    match (m.as_str(), tail) {
        ("GET", ["workers"]) => list(state, &c.query).await,
        ("POST", ["workers"]) => create(state, &c.query, &c.body).await,
        ("PUT", ["workers"]) => update(state, &c.query, &c.body).await,
        ("GET", ["workers", key]) => get(state, key).await,
        ("DELETE", ["workers", key]) => delete(state, key).await,
        ("POST", ["workers", key, op @ ("enable" | "disable")]) => {
            set_enabled(state, key, *op == "enable").await
        }
        ("GET", ["actions"]) if version == "v1" => {
            json_resp(StatusCode::OK, &Value::Array(model::action_names()))
        }
        ("GET", ["actions"]) => json_resp(StatusCode::OK, &Value::Array(model::actions().to_vec())),
        ("GET", ["actions", "request-json-schema", app, name]) => match model::action_of(app, name)
        {
            Some(_) => json_resp(StatusCode::OK, &json!({})),
            None => err(StatusCode::NOT_FOUND, "Unknown action"),
        },
        ("GET", ["code-samples", app, name]) => match model::action_of(app, name) {
            Some(a) => {
                let mut r = (
                    StatusCode::OK,
                    a["sampleCode"].as_str().unwrap_or_default().to_string(),
                )
                    .into_response();
                r.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/plain; charset=utf-8"),
                );
                r
            }
            None => err(StatusCode::NOT_FOUND, "Unknown action"),
        },
        ("GET", ["options"]) => json_resp(StatusCode::OK, &model::options()),
        ("POST", ["actions", "cache", "invalidate"]) => empty(StatusCode::NO_CONTENT),
        ("POST", ["test"]) => test_run(state, token, None, &c.body).await,
        ("POST", ["test", key]) => test_run(state, token, Some(key), &c.body).await,
        ("GET", ["execution_history"]) => history(state, &c.query).await,
        ("POST", ["rerun", key]) => rerun(state, user, token, key, &c.query, &c.body).await,
        ("GET", ["alerts"]) => match store::alerts(&state.db).await {
            Ok(m) => json_resp(StatusCode::OK, &Value::Object(m)),
            Err(e) => db_err(e),
        },
        ("POST", ["alerts", key]) => raise_alert(state, key, &c.body).await,
        ("DELETE", ["alerts", key, id]) => match store::delete_alert(&state.db, key, id).await {
            Ok(true) => empty(StatusCode::NO_CONTENT),
            Ok(false) => err(StatusCode::NOT_FOUND, "Alert not found"),
            Err(e) => db_err(e),
        },
        _ => err(StatusCode::NOT_FOUND, "Not Found"),
    }
}

fn db_err(e: arsenal_store::Error) -> Response {
    tracing::error!("worker service: {e}");
    err(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Internal error of the worker service",
    )
}

fn support_bundle(state: &SharedState) -> Response {
    let id = uuid::Uuid::new_v4().to_string();
    let base = exec::platform_url(&state.config.bind_address);
    json_resp(
        StatusCode::OK,
        &json!({
            "id": id,
            "artifactory": {
                "service_id": "jfrt@worker",
                "bundle_url": format!("{base}/worker/api/v1/system/support/bundle/{id}"),
            }
        }),
    )
}

async fn list(state: &SharedState, q: &Map<String, Value>) -> Response {
    let all = match store::list(&state.db).await {
        Ok(a) => a,
        Err(e) => return db_err(e),
    };
    let project = q
        .get("projectKey")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty());
    let action = q
        .get("action")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty());
    let picked: Vec<_> = all
        .into_iter()
        .filter(|w| project.is_none_or(|p| w.project_key.as_deref() == Some(p)))
        .filter(|w| action.is_none_or(|a| w.action == a))
        .collect();
    if q.get("keysOnly").and_then(Value::as_str) == Some("true") {
        let keys: Vec<_> = picked.iter().map(|w| json!(w.key)).collect();
        return json_resp(StatusCode::OK, &json!({"keys": keys}));
    }
    let workers: Vec<_> = picked
        .iter()
        .map(|w| model::answer(&w.stored, &w.secret_keys, w.version))
        .collect();
    json_resp(StatusCode::OK, &json!({"workers": workers}))
}

async fn get(state: &SharedState, key: &str) -> Response {
    match store::get(&state.db, key).await {
        Ok(Some(w)) => json_resp(
            StatusCode::OK,
            &model::answer(&w.stored, &w.secret_keys, w.version),
        ),
        Ok(None) => err(StatusCode::NOT_FOUND, &format!("Worker '{key}' not found")),
        Err(e) => db_err(e),
    }
}

/// Validate a definition and check its repository filter; a refusal is
/// `(status, message)`.
async fn validated(
    state: &SharedState,
    q: &Map<String, Value>,
    body: &Value,
) -> Result<model::Definition, (StatusCode, String)> {
    let project = q.get("projectKey").and_then(Value::as_str);
    let def = model::validate(body, project).map_err(|(s, m)| {
        (
            StatusCode::from_u16(s).unwrap_or(StatusCode::BAD_REQUEST),
            m,
        )
    })?;
    if !def.repo_keys.is_empty() {
        let types = store::repo_types(&state.db, &def.repo_keys)
            .await
            .map_err(|e| {
                tracing::error!("worker service: {e}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal error of the worker service".to_string(),
                )
            })?;
        for k in &def.repo_keys {
            match types.iter().find(|(key, _)| key == k).map(|(_, t)| t.as_str()) {
                None => {
                    return Err((StatusCode::BAD_REQUEST, format!("Repository '{k}' does not exist")))
                }
                Some("virtual") => {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        format!("Repository '{k}' is a virtual repository: workers filter local, remote and federated repositories only"),
                    ))
                }
                _ => {}
            }
        }
    }
    Ok(def)
}

async fn create(state: &SharedState, q: &Map<String, Value>, body: &Value) -> Response {
    let def = match validated(state, q, body).await {
        Ok(d) => d,
        Err((status, msg)) => return err(status, &msg),
    };
    match store::insert(&state.db, &def).await {
        Ok(true) => {
            exec::publish("CREATED", &def.key, &def.action);
            empty(StatusCode::CREATED)
        }
        Ok(false) => err(
            StatusCode::CONFLICT,
            &format!("Worker '{}' already exists", def.key),
        ),
        Err(e) => db_err(e),
    }
}

/// Create a worker from MCP tool arguments (REQ-AI-009): always disabled,
/// whatever `enabled` says. `Err` carries the refusal message.
pub(crate) async fn create_disabled(state: &SharedState, args: &Value) -> Result<String, String> {
    if !settings::workers_enabled(&state.db).await {
        return Err("The worker service is not enabled on this platform".into());
    }
    let mut body = args.clone();
    if !body.is_object() {
        return Err("The arguments must be a JSON object".into());
    }
    body["enabled"] = json!(false);
    let def = validated(state, &Map::new(), &body)
        .await
        .map_err(|(_, msg)| msg)?;
    match store::insert(&state.db, &def).await {
        Ok(true) => {
            exec::publish("CREATED", &def.key, &def.action);
            Ok(def.key)
        }
        Ok(false) => Err(format!("Worker '{}' already exists", def.key)),
        Err(e) => Err(format!("worker not stored: {e}")),
    }
}

async fn update(state: &SharedState, q: &Map<String, Value>, body: &Value) -> Response {
    let def = match validated(state, q, body).await {
        Ok(d) => d,
        Err((status, msg)) => return err(status, &msg),
    };
    let current = match store::get(&state.db, &def.key).await {
        Ok(Some(w)) => w,
        Ok(None) => {
            return err(
                StatusCode::NOT_FOUND,
                &format!("Worker '{}' not found", def.key),
            )
        }
        Err(e) => return db_err(e),
    };
    let stored = current.secrets();
    let secrets = match &def.secrets {
        Some(given) => model::merge_secrets(&stored, given),
        None => stored,
    };
    let mut def = def;
    if def.project_key.is_none() {
        if let Some(p) = &current.project_key {
            def.stored["projectKey"] = json!(p);
        }
    }
    match store::update(&state.db, &def, &secrets).await {
        Ok(_) => {
            exec::reset_backoff(&def.key);
            let _ = store::delete_alert(&state.db, &def.key, exec::BACKOFF_ALERT).await;
            exec::publish("UPDATED", &def.key, &def.action);
            empty(StatusCode::NO_CONTENT)
        }
        Err(e) => db_err(e),
    }
}

async fn set_enabled(state: &SharedState, key: &str, on: bool) -> Response {
    let w = match store::get(&state.db, key).await {
        Ok(Some(w)) => w,
        Ok(None) => return err(StatusCode::NOT_FOUND, &format!("Worker '{key}' not found")),
        Err(e) => return db_err(e),
    };
    let mut body = w.stored.clone();
    body["enabled"] = json!(on);
    let def = match model::validate(&body, None) {
        Ok(d) => d,
        Err((_, m)) => return err(StatusCode::BAD_REQUEST, &m),
    };
    match store::update(&state.db, &def, &w.secrets()).await {
        Ok(_) => {
            exec::publish("UPDATED", key, &w.action);
            empty(StatusCode::NO_CONTENT)
        }
        Err(e) => db_err(e),
    }
}

async fn delete(state: &SharedState, key: &str) -> Response {
    match store::delete(&state.db, key).await {
        Ok(true) => {
            exec::reset_backoff(key);
            exec::publish("DELETED", key, "");
            empty(StatusCode::NO_CONTENT)
        }
        Ok(false) => err(StatusCode::NOT_FOUND, &format!("Worker '{key}' not found")),
        Err(e) => db_err(e),
    }
}

/// The answer of a test-run.
pub fn test_answer(out: &runtime::Outcome) -> Value {
    let mut result = json!({"data": out.data, "executionStatus": out.status()});
    if let Some(code) = out.error_code {
        result["errorCode"] = json!(code);
    }
    json!({
        "result": result,
        "logs": out.logs,
        "metrics": {"durationMillis": out.duration_ms},
        "executionLimits": runtime::execution_limits(),
    })
}

async fn test_run(state: &SharedState, token: &str, key: Option<&str>, body: &Value) -> Response {
    let worker = match key {
        Some(k) => match store::get(&state.db, k).await {
            Ok(Some(w)) => Some(w),
            Ok(None) => return err(StatusCode::NOT_FOUND, &format!("Worker '{k}' not found")),
            Err(e) => return db_err(e),
        },
        None => None,
    };
    let code = body["code"]
        .as_str()
        .or_else(|| body["sourceCode"].as_str())
        .map(str::to_owned)
        .or_else(|| {
            worker
                .as_ref()
                .and_then(|w| w.stored["sourceCode"].as_str().map(str::to_owned))
        });
    let Some(code) = code else {
        return err(StatusCode::BAD_REQUEST, "Missing mandatory field: code");
    };
    if model::imports_a_module(&runtime::decode_source(&code)) {
        return err(
            StatusCode::BAD_REQUEST,
            "Imports are not supported in worker code: use the APIs of the worker context",
        );
    }
    let data = body.get("data").cloned().unwrap_or_else(|| json!({}));
    let with_secrets = body["noSecrets"].as_bool() != Some(true);
    let mut out = exec::run_code(
        state,
        &code,
        data,
        worker.as_ref(),
        with_secrets,
        Some(token.to_string()),
    )
    .await;
    // A test-run never persists state.
    out.state = None;
    json_resp(StatusCode::OK, &test_answer(&out))
}

/// The `platformToken` an `execute` run gets: the caller's own token only
/// for an instance-wide admin (who may read and change every worker anyway).
/// A non-admin running a shared worker hands the worker no token, so the
/// worker's author cannot harvest it and send it out through
/// `workers.allowed_hosts`.
fn execute_token(user: &AuthExtension, token: &str) -> Option<String> {
    crate::compat::auth::is_unscoped_admin(user).then(|| token.to_string())
}

async fn execute(
    state: &SharedState,
    user: &AuthExtension,
    token: &str,
    key: &str,
    body: Value,
) -> Response {
    let w = match store::get(&state.db, key).await {
        Ok(Some(w)) => w,
        Ok(None) => return err(StatusCode::NOT_FOUND, &format!("Worker '{key}' not found")),
        Err(e) => return db_err(e),
    };
    if !crate::compat::auth::is_unscoped_admin(user) && w.stored["shared"].as_bool() != Some(true) {
        return err(
            StatusCode::FORBIDDEN,
            "Forbidden: only an admin may execute a worker that is not shared",
        );
    }
    if w.action != model::GENERIC_EVENT {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("Worker '{key}' is not an HTTP-triggered (GENERIC_EVENT) worker"),
        );
    }
    if !w.enabled {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("Worker '{key}' is disabled"),
        );
    }
    if exec::in_backoff(key, std::time::Instant::now()) {
        return err(
            StatusCode::TOO_MANY_REQUESTS,
            &format!("Worker '{key}' is backing off after repeated failures"),
        );
    }
    let data = if body.is_null() { json!({}) } else { body };
    let trigger = exec::Trigger::user(&user.username, execute_token(user, token));
    let (out, _) = exec::execute(state, &w, data, &trigger).await;
    json_resp(
        StatusCode::OK,
        &json!({"data": out.data, "executionStatus": out.status()}),
    )
}

fn int_param(q: &Map<String, Value>, k: &str) -> Option<i64> {
    q.get(k)
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
}

async fn history(state: &SharedState, q: &Map<String, Value>) -> Response {
    let query = store::HistoryQuery {
        worker_key: q
            .get("workerKey")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        start: int_param(q, "start"),
        end: int_param(q, "end"),
        max_items: int_param(q, "maxItems")
            .filter(|n| *n > 0)
            .unwrap_or(100)
            .min(1000),
    };
    match store::history(&state.db, &query).await {
        Ok(list) => json_resp(StatusCode::OK, &Value::Array(list)),
        Err(e) => db_err(e),
    }
}

async fn rerun(
    state: &SharedState,
    user: &AuthExtension,
    token: &str,
    key: &str,
    q: &Map<String, Value>,
    body: &Value,
) -> Response {
    let w = match store::get(&state.db, key).await {
        Ok(Some(w)) => w,
        Ok(None) => return err(StatusCode::NOT_FOUND, &format!("Worker '{key}' not found")),
        Err(e) => return db_err(e),
    };
    let Some(id) = body["historyEntryId"].as_str().filter(|s| !s.is_empty()) else {
        return err(
            StatusCode::BAD_REQUEST,
            "Missing mandatory field: historyEntryId",
        );
    };
    let entry = match store::history_entry(&state.db, key, id).await {
        Ok(Some(e)) => e,
        Ok(None) => {
            return err(
                StatusCode::NOT_FOUND,
                &format!("Execution history entry '{id}' not found"),
            )
        }
        Err(e) => return db_err(e),
    };
    let mut trigger = exec::Trigger::user(&user.username, Some(token.to_string()));
    trigger.force_record = q.get("forceRecord").and_then(Value::as_str) == Some("true");
    trigger.extra.insert("rerunOf".into(), json!(id));
    let data = entry["executionRequest"].clone();
    let (out, rec) = exec::execute(state, &w, data, &trigger).await;
    json_resp(
        StatusCode::OK,
        &json!({
            "data": out.data,
            "executionStatus": out.status(),
            "historyEntryId": rec["historyEntryId"],
        }),
    )
}

async fn raise_alert(state: &SharedState, key: &str, body: &Value) -> Response {
    match store::get(&state.db, key).await {
        Ok(Some(_)) => {}
        Ok(None) => return err(StatusCode::NOT_FOUND, &format!("Worker '{key}' not found")),
        Err(e) => return db_err(e),
    }
    let Some(message) = body["message"].as_str().filter(|m| !m.is_empty()) else {
        return err(StatusCode::BAD_REQUEST, "Missing mandatory field: message");
    };
    let removal = body["removalCondition"].as_str().unwrap_or("STICKY");
    let id = body["customAlertId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let condition = if removal == "ON_EXPIRY" {
        json!({"expiryTime": body["conditionData"]["expiryTime"].clone()})
    } else {
        Value::Null
    };
    let rec = json!({
        "id": id,
        "message": message,
        "removalCondition": removal,
        "conditionData": condition,
        "createdAt": chrono::Utc::now().to_rfc3339(),
    });
    match store::put_alert(&state.db, key, &id, &rec).await {
        Ok(()) => json_resp(StatusCode::CREATED, &json!(id)),
        Err(e) => db_err(e),
    }
}

/// `/runtime/api/v1/workers/events`: the action list (JSON) or a live
/// stream of worker changes (`Accept: text/event-stream`).
async fn runtime_events(State(state): State<SharedState>, req: Request) -> Response {
    if !settings::workers_enabled(&state.db).await {
        return router_404();
    }
    let user = match Caller::of(&state, req.headers()).await {
        Caller::User(u, _) => u,
        _ => {
            return err(
                StatusCode::UNAUTHORIZED,
                "Authentication required: use a bearer access token",
            )
        }
    };
    let _ = user;
    let wants_stream = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/event-stream"));
    if !wants_stream {
        return json_resp(StatusCode::OK, &Value::Array(model::actions().to_vec()));
    }
    use axum::response::sse::{Event, KeepAlive, Sse};
    let mut rx = exec::changes().subscribe();
    let stream = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(v) => yield Ok::<_, std::convert::Infallible>(Event::default().data(v.to_string())),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    };
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// Routes outside the compat auth layer (the service authenticates itself).
pub fn edge_routes() -> Router<SharedState> {
    Router::new()
        .route("/worker", any(gate))
        .route("/worker/", any(gate))
        .route("/worker/{*rest}", any(gate))
        .route(RUNTIME_EVENTS, any(runtime_events))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_answer_has_result_logs_metrics_and_limits() {
        let out = runtime::Outcome {
            success: true,
            data: json!({"echo": "hi"}),
            state: None,
            logs: vec!["[log] hi".into()],
            error_code: None,
            duration_ms: 1,
        };
        let a = test_answer(&out);
        assert_eq!(a["result"]["data"]["echo"], "hi");
        assert_eq!(a["result"]["executionStatus"], "STATUS_SUCCESS");
        assert!(a["logs"].is_array() && a["metrics"].is_object());
        assert_eq!(a["executionLimits"]["maxCpuTimeMillis"], 1000);
    }

    #[test]
    fn query_strings_are_decoded() {
        let q = query_map(Some("workerKey=a%20b&maxItems=1"));
        assert_eq!(q["workerKey"], "a b");
        assert_eq!(int_param(&q, "maxItems"), Some(1));
    }

    /// REQ-SECURITY-005: a repository-restricted admin token cannot manage
    /// workers (arbitrary code with stored secrets and egress).
    #[tokio::test]
    async fn scoped_admin_token_cannot_manage_workers() {
        let state = crate::compat::tests::test_state();
        let scoped = AuthExtension {
            is_admin: true,
            allowed_repo_ids: crate::models::access_scope::AccessScope::Restricted(vec![
                uuid::Uuid::new_v4(),
            ]),
            scopes: Some(vec!["admin".into()]),
            ..Default::default()
        };
        for (m, segs) in [
            (Method::GET, vec!["v1", "workers"]),
            (Method::POST, vec!["v1", "workers"]),
            (Method::POST, vec!["v1", "workers", "k", "enable"]),
        ] {
            let call = Call {
                method: m,
                segs: segs.into_iter().map(String::from).collect(),
                query: Map::new(),
                body: json!({}),
            };
            let resp = route(&state, &scoped, "t", call).await;
            assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        }
    }

    /// REQ-WORKERS-040 (SUSPECT-TESTS.md): a keyed test-run of a worker
    /// that was never deployed answers `404`, before any code runs.
    #[tokio::test]
    async fn keyed_test_run_of_an_unknown_worker_is_404() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let state = crate::compat::tests::test_state_with_pool(db);
        let admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: crate::models::access_scope::AccessScope::Admin,
            ..Default::default()
        };
        let key = format!("never-{}", uuid::Uuid::new_v4().simple());
        let call = Call {
            method: Method::POST,
            segs: vec!["v1".into(), "test".into(), key],
            query: Map::new(),
            body: json!({"code": "export default async () => ({})", "data": {}}),
        };
        let resp = route(&state, &admin, "t", call).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn only_admins_lend_their_token_to_execute() {
        let admin = AuthExtension {
            is_admin: true,
            allowed_repo_ids: crate::models::access_scope::AccessScope::Admin,
            ..Default::default()
        };
        assert_eq!(execute_token(&admin, "t").as_deref(), Some("t"));
        let plain = AuthExtension {
            is_admin: false,
            ..admin.clone()
        };
        assert_eq!(execute_token(&plain, "t"), None);
    }

    #[tokio::test]
    async fn edge_routes_build() {
        let _ = edge_routes();
    }
}
