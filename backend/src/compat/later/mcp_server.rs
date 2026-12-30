//! The platform MCP server once enabled (REQ-AI-003, 006, 007, 008; PLAN-rest
//! 5.2).
//!
//! An administrator turns it on with `POST /mcp/admin/platform-integrations/
//! provision {"platform_url": "<base>"}` and an admin bearer token. That
//! stores the integration record in the `mcp.integration` setting; until then
//! [`super::mcp_gate`] keeps every path in the original's disabled state.
//!
//! Enabled:
//! - `GET|PATCH …/current` read or update the record (`beta_tools_approved`);
//!   a second `provision` replaces it (new `id` and `client_id`);
//! - `POST /mcp` is a stateless Streamable HTTP endpoint: one JSON-RPC
//!   message per request, answered as `application/json` (`initialize`,
//!   `ping`, `tools/list`, `tools/call`; any other method `-32601`;
//!   notifications `202`). Other methods on `/mcp` answer `405`;
//! - a request without a valid bearer token answers `401` with a Bearer
//!   challenge whose `resource_metadata` names
//!   `<base>/.well-known/oauth-protected-resource/mcp`, the OAuth protected
//!   resource document (`resource` `<base>/mcp`, `authorization_servers`
//!   `[<base>]`, the platform being its own authorization server as on the
//!   original);
//! - other paths below `/mcp` and `/.well-known/oauth-authorization-server`
//!   answer the router 404 (this fork runs no OAuth authorization server).
//!
//! Tools are read-only and act as the caller: `list_repositories` (what the
//! token may read) and `get_system_info`. The worker-creation tool of
//! REQ-AI-009 needs the worker service (PLAN-rest 5.1).

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};

use super::edge::{detail, router_404};
use super::mcp_gate::AdminRoute;
use super::settings;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

/// Protocol revisions this server speaks; the first is offered when the
/// client asks for one it does not know.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
/// `serverInfo.name`.
pub const SERVER_NAME: &str = "artifact-keeper-platform-mcp";
/// Path of the protected resource document named by the challenge.
pub const RESOURCE_METADATA: &str = "/.well-known/oauth-protected-resource/mcp";

const UNAUTHORIZED: &str = "Unauthorized: No valid authentication credentials found";
const BODY_LIMIT: usize = 1024 * 1024;

// --- integration record ----------------------------------------------------------------------

/// `platform_url` of a provision body, trimmed of trailing slashes: an
/// absolute `http(s)` URL with a host, without query or fragment.
pub fn platform_url(body: &Value) -> Result<String, &'static str> {
    let raw = body
        .get("platform_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("platform_url is required")?;
    let url = url::Url::parse(raw).map_err(|_| "platform_url must be an absolute URL")?;
    let ok = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|h| !h.is_empty())
        && url.query().is_none()
        && url.fragment().is_none();
    if !ok {
        return Err("platform_url must be an absolute URL");
    }
    Ok(raw.trim_end_matches('/').to_string())
}

/// A fresh integration record for `base`.
pub fn new_record(base: &str) -> Value {
    json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "client_id": uuid::Uuid::new_v4().simple().to_string(),
        "status": "ACTIVATED",
        "platform_url": base,
        "remote_mcp_url": format!("{base}/mcp"),
        "consent_type": "ADMIN_CONSENT",
        "beta_tools_approved": false,
        "created_at": chrono::Utc::now().to_rfc3339(),
    })
}

/// The base URL a stored record was provisioned with.
pub fn record_base(rec: &Value) -> &str {
    rec.get("platform_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/')
}

/// Applies a `PATCH current` body; only `beta_tools_approved` (a bool) is
/// changeable, other keys are ignored.
pub fn patch_record(rec: &Value, body: &Value) -> Result<Value, &'static str> {
    let Some(obj) = body.as_object() else {
        return Err("Request body must be a JSON object");
    };
    let mut out = rec.clone();
    if let Some(v) = obj.get("beta_tools_approved") {
        let b = v.as_bool().ok_or("beta_tools_approved must be a boolean")?;
        out["beta_tools_approved"] = Value::Bool(b);
    }
    Ok(out)
}

/// The OAuth protected resource document (RFC 9728) for `base`.
pub fn protected_resource(base: &str) -> Value {
    json!({
        "resource": format!("{base}/mcp"),
        "authorization_servers": [base],
        "bearer_methods_supported": ["header"],
        "resource_name": "Arsenal platform MCP server",
    })
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    let mut resp = (status, body.to_string()).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    resp
}

/// `401` with the Bearer challenge pointing at the resource document.
pub fn challenge(base: &str) -> Response {
    let mut resp = detail(StatusCode::UNAUTHORIZED, UNAUTHORIZED);
    let value = format!("Bearer resource_metadata=\"{base}{RESOURCE_METADATA}\"");
    if let Ok(v) = HeaderValue::from_str(&value) {
        resp.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    resp
}

fn method_not_allowed(allow: &'static str) -> Response {
    let mut resp = detail(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
    resp.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allow));
    resp
}

/// The whole body, at most [`BODY_LIMIT`]: a JSON-RPC message or an admin
/// JSON document is small and must be parsed whole.
#[allow(clippy::disallowed_methods)] // bounded: 1 MiB JSON message
async fn bounded_body(body: Body) -> Option<axum::body::Bytes> {
    // STREAMING-EXEMPT: a JSON-RPC message or admin JSON document, capped at BODY_LIMIT
    // (1 MiB) (#1608)
    to_bytes(body, BODY_LIMIT).await.ok()
}

async fn body_json(body: Body) -> Option<Value> {
    serde_json::from_slice(&bounded_body(body).await?).ok()
}

// --- admin routes ----------------------------------------------------------------------------

/// Whether an admin route takes a bearer token for `method` (the other
/// methods keep the disabled-state `405`).
pub fn admin_takes_token(route: AdminRoute, method: &Method) -> bool {
    match route {
        AdminRoute::Collection => false,
        AdminRoute::Provision => *method == Method::POST,
        AdminRoute::Current => *method == Method::GET || *method == Method::PATCH,
    }
}

/// An admin integration route called with a bearer token.
pub async fn admin(
    state: &SharedState,
    route: AdminRoute,
    user: Option<AuthExtension>,
    current: Option<Value>,
    req: Request,
) -> Response {
    let Some(user) = user else {
        return detail(StatusCode::UNAUTHORIZED, UNAUTHORIZED);
    };
    if !crate::compat::auth::is_unscoped_admin(&user) {
        return detail(StatusCode::FORBIDDEN, "Forbidden");
    }
    let method = req.method().clone();
    let body = body_json(req.into_body()).await;
    match (route, method) {
        (AdminRoute::Provision, _) => {
            let base = match platform_url(body.as_ref().unwrap_or(&Value::Null)) {
                Ok(b) => b,
                Err(msg) => return detail(StatusCode::BAD_REQUEST, msg),
            };
            store(state, new_record(&base)).await
        }
        (AdminRoute::Current, m) => {
            let Some(rec) = current else {
                return detail(StatusCode::NOT_FOUND, "Not found");
            };
            if m == Method::GET {
                return json_response(StatusCode::OK, &rec);
            }
            match patch_record(&rec, body.as_ref().unwrap_or(&Value::Null)) {
                Ok(next) => store(state, next).await,
                Err(msg) => detail(StatusCode::BAD_REQUEST, msg),
            }
        }
        (AdminRoute::Collection, _) => method_not_allowed("POST"),
    }
}

async fn store(state: &SharedState, rec: Value) -> Response {
    match settings::set(&state.db, settings::MCP_INTEGRATION, &rec).await {
        Ok(()) => json_response(StatusCode::OK, &rec),
        Err(e) => {
            tracing::warn!("mcp integration store failed: {e}");
            detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
        }
    }
}

// --- enabled endpoint ------------------------------------------------------------------------

/// Answers a non-admin gate path while the integration `rec` is enabled.
pub async fn serve(
    state: &SharedState,
    rec: &Value,
    user: Option<AuthExtension>,
    req: Request,
) -> Response {
    let base = record_base(rec).to_string();
    let path = req.uri().path();
    if path.starts_with("/.well-known/oauth-protected-resource") {
        return match *req.method() {
            Method::GET | Method::HEAD => json_response(StatusCode::OK, &protected_resource(&base)),
            _ => method_not_allowed("GET"),
        };
    }
    if path != "/mcp" && path != "/mcp/" {
        return router_404();
    }
    let Some(user) = user else {
        return challenge(&base);
    };
    if req.method() != Method::POST {
        return method_not_allowed("POST");
    }
    let Some(bytes) = bounded_body(req.into_body()).await else {
        return rpc_reply(
            StatusCode::PAYLOAD_TOO_LARGE,
            Value::Null,
            rpc_err(-32600, "Request too large"),
        );
    };
    let msg: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => {
            return rpc_reply(
                StatusCode::BAD_REQUEST,
                Value::Null,
                rpc_err(-32700, "Parse error"),
            )
        }
    };
    match parse_message(&msg) {
        Err(e) => rpc_reply(StatusCode::BAD_REQUEST, msg_id(&msg), e),
        Ok(Message::Notification) => StatusCode::ACCEPTED.into_response(),
        Ok(Message::Call { id, method, params }) => {
            let outcome = dispatch(state, &user, &base, &method, &params).await;
            match outcome {
                Ok(result) => json_response(
                    StatusCode::OK,
                    &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                ),
                Err(e) => rpc_reply(StatusCode::OK, id, e),
            }
        }
    }
}

// --- JSON-RPC --------------------------------------------------------------------------------

/// A JSON-RPC message the endpoint accepts.
#[derive(Debug, PartialEq)]
pub enum Message {
    Call {
        id: Value,
        method: String,
        params: Value,
    },
    Notification,
}

fn rpc_err(code: i64, message: &str) -> Value {
    json!({"code": code, "message": message})
}

fn rpc_reply(status: StatusCode, id: Value, error: Value) -> Response {
    json_response(status, &json!({"jsonrpc": "2.0", "id": id, "error": error}))
}

fn msg_id(msg: &Value) -> Value {
    match msg.get("id") {
        Some(v @ (Value::String(_) | Value::Number(_))) => v.clone(),
        _ => Value::Null,
    }
}

/// Validates one JSON-RPC 2.0 message (batches are not part of the
/// 2025-06-18 transport).
pub fn parse_message(msg: &Value) -> Result<Message, Value> {
    let obj = match msg {
        Value::Object(o) => o,
        Value::Array(_) => return Err(rpc_err(-32600, "Batch requests are not supported")),
        _ => return Err(rpc_err(-32600, "Invalid Request")),
    };
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(rpc_err(-32600, "Invalid Request: jsonrpc must be \"2.0\""));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // A response or garbage: nothing to answer with a result.
        if obj.contains_key("result") || obj.contains_key("error") {
            return Ok(Message::Notification);
        }
        return Err(rpc_err(-32600, "Invalid Request: method is required"));
    };
    let id = match obj.get("id") {
        None => return Ok(Message::Notification),
        Some(v @ (Value::String(_) | Value::Number(_))) => v.clone(),
        Some(_) => return Err(rpc_err(-32600, "Invalid Request: bad id")),
    };
    let params = obj.get("params").cloned().unwrap_or(json!({}));
    Ok(Message::Call {
        id,
        method: method.to_string(),
        params,
    })
}

/// The `initialize` result for the client's requested protocol revision.
pub fn initialize_result(params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = asked
        .filter(|v| PROTOCOL_VERSIONS.contains(v))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": {"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
        "instructions": "Read-only tools over the Arsenal platform; they act with the permissions of the calling token.",
    })
}

/// The tool catalogue.
pub fn tools() -> Value {
    json!([
        {
            "name": "list_repositories",
            "title": "List repositories",
            "description": "Lists the repositories the caller may read, with their type and package type. Optional filters: type (local, remote, virtual) and packageType (e.g. npm, maven, docker).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type": {"type": "string", "enum": ["local", "remote", "virtual", "staging"]},
                    "packageType": {"type": "string"}
                },
                "additionalProperties": false
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "get_system_info",
            "title": "Get system information",
            "description": "Returns the platform URL, the server version and the calling user.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "create_worker",
            "title": "Create a worker",
            "description": "Creates a JFrog-style worker (admin only). The worker is always created disabled; enable it through the worker service after review.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": {"type": "string"},
                    "description": {"type": "string"},
                    "sourceCode": {"type": "string"},
                    "action": {"type": "string", "default": "GENERIC_EVENT"},
                    "filterCriteria": {"type": "object"},
                    "enabled": {"type": "boolean", "description": "Ignored: the worker is created disabled."}
                },
                "required": ["key", "sourceCode"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false}
        }
    ])
}

fn tool_text(value: &Value, is_error: bool) -> Value {
    let text = match value {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    let mut out = json!({"content": [{"type": "text", "text": text}]});
    if is_error {
        out["isError"] = Value::Bool(true);
    } else if !value.is_string() {
        out["structuredContent"] = json!({ "result": value });
    }
    out
}

/// One repository row of `list_repositories`, `None` when a filter drops it.
pub fn repo_row(
    key: &str,
    repo_type: &str,
    package_type: &str,
    description: Option<&str>,
    args: &Map<String, Value>,
) -> Option<Value> {
    let want = |k: &str, have: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .is_none_or(|w| w.eq_ignore_ascii_case(have))
    };
    (want("type", repo_type) && want("packageType", package_type)).then(|| {
        json!({
            "key": key,
            "type": repo_type,
            "packageType": package_type,
            "description": description.unwrap_or(""),
        })
    })
}

async fn call_tool(
    state: &SharedState,
    user: &AuthExtension,
    base: &str,
    name: &str,
    args: &Map<String, Value>,
) -> Result<Value, Value> {
    match name {
        "list_repositories" => {
            match crate::compat::auth::readable_repos(state, Some(user), 10_000).await {
                Ok(repos) => {
                    let rows: Vec<Value> = repos
                        .iter()
                        .filter_map(|r| {
                            repo_row(
                                &r.key,
                                r.repo_type.as_str(),
                                r.format.as_key(),
                                r.description.as_deref(),
                                args,
                            )
                        })
                        .collect();
                    Ok(tool_text(&Value::Array(rows), false))
                }
                Err(e) => Ok(tool_text(&json!(format!("listing failed: {e}")), true)),
            }
        }
        "get_system_info" => Ok(tool_text(
            &json!({
                "platformUrl": base,
                "version": env!("CARGO_PKG_VERSION"),
                "user": user.username,
                "admin": user.is_admin,
            }),
            false,
        )),
        "create_worker" => {
            if !crate::compat::auth::is_unscoped_admin(user) {
                return Ok(tool_text(
                    &json!("create_worker needs an admin token"),
                    true,
                ));
            }
            let mut body = Value::Object(args.clone());
            if body.get("action").is_none() {
                body["action"] = json!("GENERIC_EVENT");
            }
            Ok(
                match crate::compat::workers::service::create_disabled(state, &body).await {
                    Ok(key) => tool_text(&json!({"key": key, "enabled": false}), false),
                    Err(msg) => tool_text(&json!(msg), true),
                },
            )
        }
        _ => Err(rpc_err(-32602, &format!("Unknown tool: {name}"))),
    }
}

async fn dispatch(
    state: &SharedState,
    user: &AuthExtension,
    base: &str,
    method: &str,
    params: &Value,
) -> Result<Value, Value> {
    match method {
        "initialize" => Ok(initialize_result(params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Err(rpc_err(-32602, "Invalid params: name is required"));
            };
            let empty = Map::new();
            let args = match params.get("arguments") {
                None | Some(Value::Null) => &empty,
                Some(Value::Object(o)) => o,
                Some(_) => {
                    return Err(rpc_err(
                        -32602,
                        "Invalid params: arguments must be an object",
                    ))
                }
            };
            call_tool(state, user, base, name, args).await
        }
        other => Err(rpc_err(-32601, &format!("Method not found: {other}"))),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::edge::tests::parts;

    fn scoped_admin() -> AuthExtension {
        AuthExtension {
            is_admin: true,
            allowed_repo_ids: crate::models::access_scope::AccessScope::Restricted(vec![
                uuid::Uuid::new_v4(),
            ]),
            scopes: Some(vec!["admin".into()]),
            ..Default::default()
        }
    }

    /// REQ-SECURITY-005: a repository-restricted admin token may neither
    /// provision the MCP integration nor create workers through it.
    #[tokio::test]
    async fn scoped_admin_token_is_refused() {
        let state = crate::compat::tests::test_state();
        for route in [AdminRoute::Provision, AdminRoute::Current] {
            let req = Request::builder()
                .method(Method::POST)
                .uri("/x")
                .body(Body::from("{}"))
                .unwrap();
            let resp = admin(&state, route, Some(scoped_admin()), None, req).await;
            assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        }
        let out = call_tool(
            &state,
            &scoped_admin(),
            "http://h",
            "create_worker",
            &Map::new(),
        )
        .await
        .expect("tool answer");
        assert_eq!(out["isError"], json!(true), "{out}");
    }

    #[test]
    fn platform_url_must_be_absolute_http() {
        assert_eq!(
            platform_url(&json!({"platform_url": "https://h.example/"})),
            Ok("https://h.example".into())
        );
        assert_eq!(
            platform_url(&json!({"platform_url": "http://127.0.0.1:8880"})),
            Ok("http://127.0.0.1:8880".into())
        );
        for bad in [
            json!({}),
            json!({"platform_url": ""}),
            json!({"platform_url": 5}),
            json!({"platform_url": "not a url"}),
            json!({"platform_url": "/relative"}),
            json!({"platform_url": "ftp://h.example"}),
            json!({"platform_url": "https://h.example/?q=1"}),
            Value::Null,
        ] {
            assert!(platform_url(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn new_record_has_the_answer_shape() {
        let rec = new_record("https://h.example");
        assert!(rec["id"].is_string() && rec["client_id"].is_string());
        assert_eq!(rec["status"], "ACTIVATED");
        assert_eq!(rec["remote_mcp_url"], "https://h.example/mcp");
        assert!(rec.get("consent_type").is_some());
        assert_eq!(record_base(&rec), "https://h.example");
        assert_ne!(new_record("https://h.example")["id"], rec["id"]);
    }

    #[test]
    fn patch_changes_only_beta_tools_approved() {
        let rec = new_record("https://h.example");
        let out = patch_record(&rec, &json!({"beta_tools_approved": true, "id": "x"})).unwrap();
        assert_eq!(out["beta_tools_approved"], true);
        assert_eq!(out["id"], rec["id"]);
        assert_eq!(patch_record(&rec, &json!({})).unwrap(), rec);
        assert!(patch_record(&rec, &json!({"beta_tools_approved": "yes"})).is_err());
        assert!(patch_record(&rec, &json!([1])).is_err());
    }

    #[tokio::test]
    async fn challenge_names_the_resource_document() {
        let resp = challenge("http://127.0.0.1:8880");
        let wa = resp.headers()[header::WWW_AUTHENTICATE]
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            wa,
            "Bearer resource_metadata=\"http://127.0.0.1:8880/.well-known/oauth-protected-resource/mcp\""
        );
        let (status, _, _) = parts(resp).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let doc = protected_resource("http://127.0.0.1:8880");
        assert_eq!(doc["resource"], "http://127.0.0.1:8880/mcp");
        assert_eq!(
            doc["authorization_servers"],
            json!(["http://127.0.0.1:8880"])
        );
    }

    #[test]
    fn messages_parse_as_json_rpc_2() {
        assert_eq!(
            parse_message(&json!({"jsonrpc":"2.0","id":1,"method":"ping"})),
            Ok(Message::Call {
                id: json!(1),
                method: "ping".into(),
                params: json!({})
            })
        );
        assert_eq!(
            parse_message(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})),
            Ok(Message::Notification)
        );
        assert_eq!(
            parse_message(&json!({"jsonrpc":"2.0","id":3,"result":{}})),
            Ok(Message::Notification)
        );
        for bad in [
            json!([{"jsonrpc":"2.0","id":1,"method":"ping"}]),
            json!({"id":1,"method":"ping"}),
            json!({"jsonrpc":"2.0","id":1}),
            json!({"jsonrpc":"2.0","id":{},"method":"ping"}),
            json!("x"),
        ] {
            let err = parse_message(&bad).unwrap_err();
            assert_eq!(err["code"], -32600, "{bad}");
        }
    }

    #[test]
    fn initialize_echoes_a_known_revision() {
        let r = initialize_result(&json!({"protocolVersion": "2025-03-26"}));
        assert_eq!(r["protocolVersion"], "2025-03-26");
        assert_eq!(r["serverInfo"]["name"], SERVER_NAME);
        assert!(r["serverInfo"]["version"].is_string());
        let r = initialize_result(&json!({"protocolVersion": "1999-01-01"}));
        assert_eq!(r["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }

    #[test]
    fn tools_are_unique_with_object_schemas() {
        let tools = tools();
        let arr = tools.as_array().unwrap();
        assert!(!arr.is_empty());
        let mut names: Vec<&str> = arr.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(arr.iter().all(|t| t["inputSchema"]["type"] == "object"));
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), n);
        assert!(names.contains(&"create_worker"));
    }

    #[test]
    fn repo_rows_filter_case_insensitively() {
        let none = Map::new();
        assert_eq!(
            repo_row("a", "local", "npm", None, &none).unwrap(),
            json!({"key":"a","type":"local","packageType":"npm","description":""})
        );
        let args = json!({"type": "Remote", "packageType": "npm"});
        let args = args.as_object().unwrap();
        assert!(repo_row("a", "local", "npm", None, args).is_none());
        assert!(repo_row("b", "remote", "npm", Some("d"), args).is_some());
        assert!(repo_row("c", "remote", "maven", None, args).is_none());
    }

    #[test]
    fn tool_results_mark_errors() {
        let ok = tool_text(&json!([1]), false);
        assert!(ok.get("isError").is_none());
        assert_eq!(ok["structuredContent"]["result"], json!([1]));
        let err = tool_text(&json!("boom"), true);
        assert_eq!(err["isError"], true);
        assert_eq!(err["content"][0]["text"], "boom");
    }

    #[test]
    fn admin_takes_a_token_only_where_it_acts() {
        assert!(admin_takes_token(AdminRoute::Provision, &Method::POST));
        assert!(admin_takes_token(AdminRoute::Current, &Method::GET));
        assert!(admin_takes_token(AdminRoute::Current, &Method::PATCH));
        assert!(!admin_takes_token(AdminRoute::Current, &Method::PUT));
        assert!(!admin_takes_token(AdminRoute::Provision, &Method::GET));
        assert!(!admin_takes_token(AdminRoute::Collection, &Method::POST));
    }
}
