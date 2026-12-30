//! Health and status endpoints.
//!
//! - `GET /v1/status`, `/v1/status/writable` (REQ-NEXUS-SYSTEM-001,
//!   REQ-NEXUS-SMOKE-001): `200` with an empty body, with or without
//!   credentials (the auth middleware lets them through unauthenticated).
//! - `GET /v1/status/check` (REQ-NEXUS-SYSTEM-002): production's 19 named
//!   checks, each `{healthy, message, error, details, time, duration,
//!   timestamp}`, derived from the fork's database and storage probes and
//!   the Nexus layer's own state.
//! - `GET /v1/system/node`, `GET /beta/status/check/{cluster,<nodeId>}`
//!   (REQ-NEXUS-SYSTEM-003): the stable node id (one row of
//!   `nexus_settings`) and the per-node view of the same checks.
//!
//! Arsenal replicas share one database; like a non-clustered Nexus they
//! report as one node.

use std::time::Instant;

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::error::AppError;

/// `GET /v1/status`: the server can serve reads.
pub const STATUS: &str = "/service/rest/v1/status";
/// `GET /v1/status/writable`: the server can accept writes.
pub const WRITABLE: &str = "/service/rest/v1/status/writable";
/// `GET /v1/status/check`: the named system checks.
pub const CHECK: &str = "/service/rest/v1/status/check";
/// `GET /v1/system/node`: the node id.
pub const NODE: &str = "/service/rest/v1/system/node";
/// `GET /beta/status/check/cluster`: the checks of every node.
pub const BETA_CLUSTER: &str = "/service/rest/beta/status/check/cluster";
/// `GET /beta/status/check/{nodeId}`: the checks of one node.
pub const BETA_NODE: &str = "/service/rest/beta/status/check/{node_id}";

/// Key of the node id row in `nexus_settings`.
pub const NODE_ID_KEY: &str = "node-id";

/// The 404 text of an unknown node.
pub const UNKNOWN_NODE: &str = "No recent system checks found for specified node";

/// Below this many CPUs Nexus reports `Available CPUs` unhealthy.
const MIN_CPUS: usize = 4;

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(STATUS, get(ok_empty))
        .route(WRITABLE, get(ok_empty))
}

/// The routes that read server state (the privilege gate runs first, from
/// the endpoint table).
pub fn check_routes() -> Router<SharedState> {
    Router::new()
        .route(CHECK, get(get_checks))
        .route(NODE, get(get_node))
        .route(BETA_CLUSTER, get(get_cluster))
        .route(BETA_NODE, get(get_one_node))
}

/// The process is up and the router answers, which is what Nexus reports
/// here; the detailed checks live under `/v1/status/check`.
async fn ok_empty() -> StatusCode {
    StatusCode::OK
}

/// What the checks are derived from, gathered once per request.
#[derive(Debug, Clone)]
pub struct Facts {
    pub cpus: usize,
    pub database_ok: bool,
    pub storage_ok: bool,
    /// Every blob store, `default` included.
    pub blob_stores: i64,
    /// The default admin password has not been changed yet.
    pub default_admin_password: bool,
    /// The mandatory telemetry acknowledgement has been recorded.
    pub telemetry_acknowledged: bool,
}

/// One evaluated check.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckResult {
    pub name: &'static str,
    pub healthy: bool,
    pub message: Option<String>,
}

fn ok(name: &'static str, message: Option<&str>) -> CheckResult {
    CheckResult {
        name,
        healthy: true,
        message: message.map(str::to_string),
    }
}

fn judged(name: &'static str, healthy: bool, message: String) -> CheckResult {
    CheckResult {
        name,
        healthy,
        message: Some(message),
    }
}

/// The 19 checks production answers, in its key order.
pub fn evaluate(f: &Facts) -> Vec<CheckResult> {
    let cpus = if f.cpus >= MIN_CPUS {
        format!(
            "The host system is allocating a maximum of {} cores to the application.",
            f.cpus
        )
    } else {
        format!(
            "The host system is allocating a maximum of {} cores to the application. \
             A minimum of {MIN_CPUS} is recommended.",
            f.cpus
        )
    };
    let failing_stores = i64::from(!f.storage_ok);
    let admin = if f.default_admin_password {
        "The default admin credentials have not been changed. It is strongly recommended \
         that the default admin password be changed."
    } else {
        "The default admin credentials have been changed."
    };
    let node = if f.database_ok {
        "Only a single non-clustered node is connected to your database."
    } else {
        "The database is not reachable."
    };
    let telemetry = if f.telemetry_acknowledged {
        "Baseline Telemetry status: Active."
    } else {
        "Baseline Telemetry status: Inactive. The mandatory telemetry acknowledgement \
         has not been recorded."
    };
    vec![
        judged("Available CPUs", f.cpus >= MIN_CPUS, cpus),
        judged(
            "Baseline Telemetry",
            f.telemetry_acknowledged,
            telemetry.to_string(),
        ),
        judged(
            "Blob Stores Quota",
            true,
            format!("0/{} blob stores violating their quota<br>", f.blob_stores),
        ),
        judged(
            "Blob Stores Ready",
            f.storage_ok,
            format!(
                "{failing_stores}/{} blob stores report issues<br>",
                f.blob_stores
            ),
        ),
        judged(
            "Default Admin Credentials",
            !f.default_admin_password,
            admin.to_string(),
        ),
        ok("Default Secret Encryption Key", None),
        ok("DefaultRoleRealm", Some("Default Role Realm not in use.")),
        ok("ECR Token Freshness", None),
        ok("File Blob Stores Path", None),
        ok(
            "Google Cloud Blob Stores",
            Some("0 Google Cloud Blob Store(s) are nominal"),
        ),
        judged("Node Health Check", f.database_ok, node.to_string()),
        ok(
            "NuGet V2 repositories",
            Some("No NuGet version 2 repositories found."),
        ),
        ok(
            "Pending Upgrade Tasks",
            Some("No upgrade tasks older than PT24H"),
        ),
        ok(
            "Re-encryption required",
            Some("All secrets using same encryption key. Re-encryption is not required."),
        ),
        ok("Recent version", None),
        ok(
            "Recommended Limits for H2",
            Some("Arsenal uses IndentiaDB. H2 limits do not apply."),
        ),
        ok("Scheduler", None),
        ok("Scripting", Some("Scripting is disabled.")),
        ok(
            "com.codahale.metrics.health.jvm.ThreadDeadlockHealthCheck",
            None,
        ),
    ]
}

/// `/v1/status/check`: each result with the evaluation instant.
pub fn render_full(results: &[CheckResult], at: DateTime<Utc>, duration_ms: u64) -> Value {
    let time = at.timestamp_millis();
    let timestamp = at.to_rfc3339_opts(SecondsFormat::Millis, true);
    let map: Map<String, Value> = results
        .iter()
        .map(|r| {
            (
                r.name.to_string(),
                json!({
                    "healthy": r.healthy,
                    "message": r.message,
                    "error": null,
                    "details": null,
                    "time": time,
                    "duration": duration_ms,
                    "timestamp": timestamp,
                }),
            )
        })
        .collect();
    Value::Object(map)
}

/// One node of `/beta/status/check/...`.
pub fn render_node(node_id: &str, hostname: &str, results: &[CheckResult]) -> Value {
    let map: Map<String, Value> = results
        .iter()
        .map(|r| {
            (
                r.name.to_string(),
                json!({"healthy": r.healthy, "message": r.message}),
            )
        })
        .collect();
    json!({"nodeId": node_id, "hostname": hostname, "results": map})
}

fn db_error(e: arsenal_store::Error) -> NexusError {
    AppError::Database(e.to_string()).into()
}

async fn gather(state: &SharedState) -> Facts {
    let database_ok = arsenal_store::query("SELECT 1")
        .fetch_one(&state.db)
        .await
        .is_ok();
    let storage_ok = state.storage.health_check().await.is_ok();
    // `default` is the native backend and has no row unless it carries a quota.
    let named: i64 = arsenal_store::query_scalar(
        "SELECT COUNT(*) FROM nexus_blob_stores WHERE name_lower <> 'default'",
    )
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);
    Facts {
        cpus: std::thread::available_parallelism().map_or(1, |n| n.get()),
        database_ok,
        storage_ok,
        blob_stores: 1 + named,
        default_admin_password: state
            .setup_required
            .load(std::sync::atomic::Ordering::Relaxed),
        telemetry_acknowledged: super::telemetry::acknowledged(&state.db)
            .await
            .unwrap_or(false),
    }
}

/// Evaluate every check, timed.
async fn run_checks(state: &SharedState) -> (Vec<CheckResult>, DateTime<Utc>, u64) {
    let at = Utc::now();
    let started = Instant::now();
    let facts = gather(state).await;
    let results = evaluate(&facts);
    let duration = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    (results, at, duration)
}

async fn get_checks(State(state): State<SharedState>) -> Response {
    let (results, at, duration) = run_checks(&state).await;
    Json(render_full(&results, at, duration)).into_response()
}

/// The stored node id, created on first use. Concurrent first reads (two
/// replicas) converge on whichever insert won.
pub async fn node_id(db: &StorePool) -> Result<String, arsenal_store::Error> {
    let fresh = new_node_id();
    arsenal_store::query(
        "INSERT INTO nexus_settings (key, value, updated_at) VALUES ($1, $2, NOW()) \
         ON CONFLICT (key) DO NOTHING",
    )
    .bind(NODE_ID_KEY)
    .bind(Value::String(fresh.clone()))
    .execute(db)
    .await?;
    let stored: Option<Value> =
        arsenal_store::query_scalar("SELECT value FROM nexus_settings WHERE key = $1")
            .bind(NODE_ID_KEY)
            .fetch_optional(db)
            .await?;
    Ok(stored
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|s| !s.is_empty())
        .unwrap_or(fresh))
}

/// Nexus's node id form: upper-case hex in dash-separated groups of 8.
pub fn new_node_id() -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string().to_uppercase();
    hex.as_bytes()
        .chunks(8)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// The host name this process reports for its node.
pub fn hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is a valid, writable buffer of the given length;
        // gethostname NUL-terminates within it on success.
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            let name = String::from_utf8_lossy(&buf[..end]).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    std::env::var("HOSTNAME")
        .ok()
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

async fn get_node(State(state): State<SharedState>) -> NexusResult<Response> {
    let id = node_id(&state.db).await.map_err(db_error)?;
    Ok(Json(json!({ "nodeId": id })).into_response())
}

async fn get_cluster(State(state): State<SharedState>) -> NexusResult<Response> {
    let id = node_id(&state.db).await.map_err(db_error)?;
    let (results, _, _) = run_checks(&state).await;
    Ok(Json(Value::Array(vec![render_node(&id, &hostname(), &results)])).into_response())
}

async fn get_one_node(
    State(state): State<SharedState>,
    Path(wanted): Path<String>,
) -> NexusResult<Response> {
    let id = node_id(&state.db).await.map_err(db_error)?;
    if wanted != id {
        return Err(NexusError::star_raw(StatusCode::NOT_FOUND, UNKNOWN_NODE));
    }
    let (results, _, _) = run_checks(&state).await;
    Ok(Json(render_node(&id, &hostname(), &results)).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use chrono::TimeZone;
    use tower::ServiceExt;

    #[tokio::test]
    async fn status_endpoints_answer_200_with_an_empty_body() {
        for (method, path) in [("GET", STATUS), ("GET", WRITABLE), ("HEAD", STATUS)] {
            let app: Router = routes();
            let resp = app
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{method} {path}");
            #[allow(clippy::disallowed_methods)]
            // STREAMING-EXEMPT: test reads an empty body
            let body = to_bytes(resp.into_body(), 1024).await.unwrap();
            assert!(body.is_empty(), "{method} {path}");
        }
    }

    #[tokio::test]
    async fn beta_node_route_captures_the_node_id() {
        async fn echo(Path(id): Path<String>) -> String {
            id
        }
        let app: Router = Router::new().route(BETA_NODE, get(echo));
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/service/rest/beta/status/check/AB-CD")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a short body
        let body = to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&body[..], b"AB-CD");
    }

    fn healthy_facts() -> Facts {
        Facts {
            cpus: 8,
            database_ok: true,
            storage_ok: true,
            blob_stores: 2,
            default_admin_password: false,
            telemetry_acknowledged: true,
        }
    }

    const PRODUCTION_KEYS: [&str; 19] = [
        "Available CPUs",
        "Baseline Telemetry",
        "Blob Stores Quota",
        "Blob Stores Ready",
        "Default Admin Credentials",
        "Default Secret Encryption Key",
        "DefaultRoleRealm",
        "ECR Token Freshness",
        "File Blob Stores Path",
        "Google Cloud Blob Stores",
        "Node Health Check",
        "NuGet V2 repositories",
        "Pending Upgrade Tasks",
        "Re-encryption required",
        "Recent version",
        "Recommended Limits for H2",
        "Scheduler",
        "Scripting",
        "com.codahale.metrics.health.jvm.ThreadDeadlockHealthCheck",
    ];

    #[test]
    fn check_set_is_productions() {
        let names: Vec<_> = evaluate(&healthy_facts()).iter().map(|r| r.name).collect();
        assert_eq!(names, PRODUCTION_KEYS);
        assert!(evaluate(&healthy_facts()).iter().all(|r| r.healthy));
    }

    #[test]
    fn checks_follow_the_facts() {
        let by = |f: &Facts, n: &str| evaluate(f).into_iter().find(|r| r.name == n).unwrap();
        let f = healthy_facts();
        assert_eq!(
            by(&f, "Available CPUs").message.as_deref(),
            Some("The host system is allocating a maximum of 8 cores to the application.")
        );
        assert_eq!(
            by(&f, "Blob Stores Ready").message.as_deref(),
            Some("0/2 blob stores report issues<br>")
        );
        let bad = Facts {
            cpus: 2,
            database_ok: false,
            storage_ok: false,
            blob_stores: 1,
            default_admin_password: true,
            telemetry_acknowledged: false,
        };
        for name in [
            "Available CPUs",
            "Baseline Telemetry",
            "Blob Stores Ready",
            "Node Health Check",
            "Default Admin Credentials",
        ] {
            assert!(!by(&bad, name).healthy, "{name}");
        }
        assert_eq!(
            by(&bad, "Blob Stores Ready").message.as_deref(),
            Some("1/1 blob stores report issues<br>")
        );
    }

    #[test]
    fn full_rendering_carries_time_and_iso_timestamp() {
        let at = Utc.timestamp_millis_opt(1_795_264_044_798).unwrap();
        let v = render_full(&evaluate(&healthy_facts()), at, 3);
        let cpu = &v["Available CPUs"];
        let mut keys: Vec<_> = cpu.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "details",
                "duration",
                "error",
                "healthy",
                "message",
                "time",
                "timestamp"
            ]
        );
        assert_eq!(cpu["time"], 1_795_264_044_798_i64);
        assert_eq!(cpu["timestamp"], "2026-11-21T12:27:24.798Z");
        assert_eq!(cpu["duration"], 3);
        assert_eq!(v["Scheduler"]["message"], Value::Null);
        assert_eq!(v.as_object().unwrap().len(), 19);
    }

    #[test]
    fn node_rendering_has_only_healthy_and_message() {
        let v = render_node("N1", "host", &evaluate(&healthy_facts()));
        assert_eq!(v["nodeId"], "N1");
        assert_eq!(v["hostname"], "host");
        let r = v["results"].as_object().unwrap();
        assert_eq!(r.len(), 19);
        assert!(r
            .values()
            .all(|e| e.as_object().unwrap().len() == 2 && e["healthy"].is_boolean()));
    }

    #[test]
    fn node_id_form_and_hostname() {
        let id = new_node_id();
        let groups: Vec<_> = id.split('-').collect();
        assert_eq!(groups.len(), 4);
        assert!(groups.iter().all(|g| g.len() == 8
            && g.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())));
        assert_ne!(id, new_node_id());
        assert!(!hostname().is_empty());
    }
}
