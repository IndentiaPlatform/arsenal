//! Plan task 8.3 (REQ-PLATFORM-028..037): admin configuration and runtime
//! read-outs under `/artifactory/api/system`.
//!
//! - `configuration/platform/{baseUrl,federatedUrl,saas,security,mail,
//!   proxies[/<key>]}` and `configuration/logoUrl` (`204`, no custom logo).
//! - `service`, `security/access`, `service/registry`, `service/info`.
//! - `info` (host numbers; the JVM names are kept, the values are the
//!   process and host figures), `serverTime`, `storage/size`.
//! - `status`, `locks/type[/local]`, `version/{product,service}`,
//!   `postgresql/properties/listInvalidProperties`.
//!
//! Every route is admin only ([`CompatAdmin`]: anonymous `401`, others
//! `403`). Nothing here writes; the mail read-out never names a password.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use once_cell::sync::Lazy;
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::access::system::SERVICE_ID as ACCESS_SERVICE_ID;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::compat::system::ARTIFACTORY_VERSION;
use crate::config::Config;
use crate::error::AppError;

use super::system::SERVICE_ID;

/// The single node this server reports.
pub const NODE_ID: &str = "arsenal";

/// The lock implementation the node reports (locks live in the database).
pub const LOCK_TYPE: &str = "DB";

/// Content type of the version documents.
pub const VERSION_CONTENT_TYPE: &str = "application/vnd.org.jfrog.artifactory.system.Version+json";

/// Default subject prefix of outgoing mail.
pub const MAIL_SUBJECT_PREFIX: &str = "[Artifactory]";

/// When the routes were built (server start), for the uptime figure.
static STARTED: Lazy<Instant> = Lazy::new(Instant::now);

const SYS: &str = "/artifactory/api/system";

/// The routes of plan task 8.3.
pub fn routes() -> Router<SharedState> {
    Lazy::force(&STARTED);
    let p = |rest: &str| format!("{SYS}/{rest}");
    Router::new()
        .route(&p("configuration/platform/baseUrl"), get(base_url))
        .route(
            &p("configuration/platform/federatedUrl"),
            get(federated_url),
        )
        .route(&p("configuration/platform/saas"), get(saas))
        .route(&p("configuration/platform/security"), get(security))
        .route(&p("configuration/platform/mail"), get(mail))
        .route(&p("configuration/platform/proxies"), get(proxies))
        .route(&p("configuration/platform/proxies/{key}"), get(proxy))
        .route(&p("configuration/logoUrl"), get(logo_url))
        .route(&p("service"), get(service))
        .route(&p("security/access"), get(access_service))
        .route(
            &p("service/registry"),
            get(registry).post(super::dashboard::register_service),
        )
        .route(&p("service/info"), get(service_info))
        .route(&p("info"), get(info))
        .route(&p("serverTime"), get(server_time))
        .route(&p("storage/size"), get(storage_size))
        .route(&p("status"), get(status))
        .route(&p("locks/type"), get(locks))
        .route(&p("locks/type/local"), get(lock_local))
        .route(&p("version/product"), get(version_doc))
        .route(&p("version/service"), get(version_doc))
        .route(
            &p("postgresql/properties/listInvalidProperties"),
            get(invalid_properties),
        )
}

/// The public base URL without a trailing slash.
fn base(headers: &HeaderMap, uri: &Uri) -> String {
    crate::api::extractors::request_base_url_from_request(headers, Some(uri))
        .trim_end_matches('/')
        .to_string()
}

fn text_plain(body: String) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn base_url(_a: CompatAdmin, headers: HeaderMap, uri: Uri) -> Json<Value> {
    Json(json!({ "base_url": base(&headers, &uri) }))
}

async fn federated_url(_a: CompatAdmin, headers: HeaderMap, uri: Uri) -> Json<Value> {
    Json(json!({ "base_url": format!("{}/artifactory", base(&headers, &uri)) }))
}

async fn saas(_a: CompatAdmin) -> Json<Value> {
    Json(json!({ "saas": false }))
}

async fn security(_a: CompatAdmin, State(state): State<SharedState>) -> Json<Value> {
    Json(security_doc(state.guest_access_policy.is_enabled().await))
}

/// The platform security document.
pub fn security_doc(anonymous: bool) -> Value {
    json!({
        "anonymous_access_enabled": anonymous,
        "hide_unauthorized_resources": false,
    })
}

async fn mail(_a: CompatAdmin, State(state): State<SharedState>) -> Json<Value> {
    Json(mail_doc(&state.config))
}

/// The outgoing-mail settings, snake_case, never a password. The port is
/// the configured one while an SMTP server is set, else the default `25`.
pub fn mail_doc(config: &Config) -> Value {
    let enabled = config.smtp_host.is_some();
    let mode = config.smtp_tls_mode.to_ascii_lowercase();
    json!({
        "enabled": enabled,
        "host": config.smtp_host.clone().unwrap_or_default(),
        "port": if enabled && config.smtp_port > 0 { config.smtp_port } else { 25 },
        "username": config.smtp_username.clone().unwrap_or_default(),
        "from": config.smtp_from_address,
        "subject_prefix": MAIL_SUBJECT_PREFIX,
        "tls": mode.starts_with("starttls"),
        "ssl": mode == "tls",
    })
}

async fn proxies(_a: CompatAdmin) -> Json<Value> {
    Json(json!({ "proxies": [] }))
}

async fn proxy(_a: CompatAdmin, Path(key): Path<String>) -> ArtifactoryError {
    ArtifactoryError::not_found(proxy_not_found(&key))
}

/// No outbound proxy is configured per service.
pub fn proxy_not_found(key: &str) -> String {
    format!("Proxy configuration for service '{key}' not found")
}

async fn logo_url(_a: CompatAdmin) -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn service(_a: CompatAdmin, headers: HeaderMap, uri: Uri) -> Json<Value> {
    Json(service_doc(&base(&headers, &uri)))
}

/// The Artifactory service identity.
pub fn service_doc(base: &str) -> Value {
    json!({
        "id": SERVICE_ID,
        "type": "jfrt",
        "url": format!("{base}/artifactory"),
        "utc_time_offset": 0,
        "timezone_id": "UTC",
    })
}

async fn access_service(_a: CompatAdmin, headers: HeaderMap, uri: Uri) -> Json<Value> {
    Json(json!({
        "id": ACCESS_SERVICE_ID,
        "url": format!("{}/artifactory/api/access/", base(&headers, &uri)),
    }))
}

async fn registry(_a: CompatAdmin) -> Json<Value> {
    Json(json!({ "id": "", "url": "" }))
}

async fn service_info(_a: CompatAdmin, headers: HeaderMap, uri: Uri) -> Json<Value> {
    Json(json!({
        "serverId": NODE_ID,
        "hostname": hostname(),
        "baseUrl": format!("{}/artifactory", base(&headers, &uri)),
        "npmBaseUrl": "",
        "skipDockerDns": false,
    }))
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| NODE_ID.to_string())
}

async fn info(_a: CompatAdmin) -> Json<Value> {
    Json(info_doc(
        &HostFacts::read(),
        STARTED.elapsed().as_millis() as u64,
    ))
}

/// Host and process figures, from `/proc` where it exists (0 otherwise).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct HostFacts {
    pub rss_bytes: u64,
    pub threads: u64,
    pub mem_total: u64,
    pub mem_free: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    pub open_fds: u64,
    pub max_fds: u64,
    pub load1: f64,
}

impl HostFacts {
    fn read() -> Self {
        let file = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
        let status = file("/proc/self/status");
        let meminfo = file("/proc/meminfo");
        Self {
            rss_bytes: kb_field(&status, "VmRSS"),
            threads: field(&status, "Threads"),
            mem_total: kb_field(&meminfo, "MemTotal"),
            mem_free: kb_field(&meminfo, "MemAvailable").max(kb_field(&meminfo, "MemFree")),
            swap_total: kb_field(&meminfo, "SwapTotal"),
            swap_free: kb_field(&meminfo, "SwapFree"),
            open_fds: std::fs::read_dir("/proc/self/fd").map_or(0, |d| d.count() as u64),
            max_fds: max_open_files(&file("/proc/self/limits")),
            load1: file("/proc/loadavg")
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0),
        }
    }
}

/// The first number of the `name:` line of a `/proc` status-style file.
pub fn field(text: &str, name: &str) -> u64 {
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

/// [`field`] of a line counted in kB, in bytes.
pub fn kb_field(text: &str, name: &str) -> u64 {
    field(text, name).saturating_mul(1024)
}

/// The soft `Max open files` limit of `/proc/self/limits`.
pub fn max_open_files(limits: &str) -> u64 {
    limits
        .lines()
        .find_map(|l| l.strip_prefix("Max open files"))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

/// The `system/info` document: the original's JVM field names over the
/// process (heap = resident set, bounded by the host memory) and host.
pub fn info_doc(f: &HostFacts, uptime_ms: u64) -> Value {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
    let load = (f.load1 / cores as f64).clamp(0.0, 1.0);
    json!({
        "committedVirtualMemorySize": f.rss_bytes,
        "totalPhysicalMemorySize": f.mem_total,
        "freePhysicalMemorySize": f.mem_free,
        "totalSwapSpaceSize": f.swap_total,
        "freeSwapSpaceSize": f.swap_free,
        "processCpuTime": 0,
        "processCpuLoad": load,
        "systemCpuLoad": load,
        "openFileDescriptorCount": f.open_fds,
        "maxFileDescriptorCount": f.max_fds,
        "heapMemoryUsage": f.rss_bytes,
        "heapMemoryMax": f.rss_bytes.max(f.mem_total),
        "noneHeapMemoryUsage": 0,
        "noneHeapMemoryMax": 0,
        "threadCount": f.threads.max(1),
        "numberOfCores": cores,
        "jvmUpTime": uptime_ms,
    })
}

async fn server_time(_a: CompatAdmin) -> Response {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    text_plain(ms.to_string())
}

async fn storage_size(
    _a: CompatAdmin,
    State(state): State<SharedState>,
) -> Result<Response, ArtifactoryError> {
    let bytes: i64 = arsenal_store::query_scalar(
        "SELECT COALESCE(SUM(size_bytes), 0)::BIGINT FROM artifacts WHERE is_deleted = false",
    )
    .fetch_one(&state.db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(text_plain(bytes.max(0).to_string()))
}

async fn status(_a: CompatAdmin) -> Json<Value> {
    Json(status_doc())
}

/// The cluster status: one node, running.
pub fn status_doc() -> Value {
    json!({
        "isHa": false,
        "nodes": [{
            "id": NODE_ID,
            "state": "RUNNING",
            "version": ARTIFACTORY_VERSION,
            "licenceHash": "",
        }],
    })
}

fn local_lock() -> Value {
    json!({ "nodeId": NODE_ID, "status": LOCK_TYPE })
}

async fn locks(_a: CompatAdmin) -> Json<Value> {
    Json(json!({ "nodes": [local_lock()], "unreachableNodeIds": [] }))
}

async fn lock_local(_a: CompatAdmin) -> Json<Value> {
    Json(local_lock())
}

async fn version_doc(_a: CompatAdmin) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, VERSION_CONTENT_TYPE)],
        Json(version_document()),
    )
        .into_response()
}

/// The product and service version document; `version` equals the one of
/// `GET /artifactory/api/system/version`.
pub fn version_document() -> Value {
    json!({
        "version": ARTIFACTORY_VERSION,
        "revision": crate::build_info::short_sha(),
        "addons": [],
        "license": "arsenal",
        "entitlements": {},
        "servicesVersions": {},
    })
}

async fn invalid_properties(_a: CompatAdmin) -> Json<Value> {
    Json(json!({ "properties": {} }))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_fields_parse() {
        let status = "Name:\tak\nThreads:\t17\nVmRSS:\t  2048 kB\n";
        assert_eq!(field(status, "Threads"), 17);
        assert_eq!(kb_field(status, "VmRSS"), 2048 * 1024);
        assert_eq!(field(status, "Missing"), 0);
        // `VmRSSx` must not match `VmRSS`.
        assert_eq!(field("VmRSSx:\t5 kB\n", "VmRSS"), 0);
        let limits = "Limit Soft Hard Units\nMax open files            1048576              1048576              files\n";
        assert_eq!(max_open_files(limits), 1_048_576);
        assert_eq!(max_open_files(""), 0);
    }

    #[test]
    fn info_doc_has_numbers_and_heap_within_max() {
        for f in [
            HostFacts::default(),
            HostFacts {
                rss_bytes: 10,
                threads: 4,
                mem_total: 5,
                load1: 99.0,
                ..Default::default()
            },
        ] {
            let d = info_doc(&f, 7);
            assert!(d["heapMemoryMax"].as_u64() >= d["heapMemoryUsage"].as_u64());
            assert!(d["threadCount"].as_u64().unwrap() > 0);
            assert!(d["numberOfCores"].as_u64().unwrap() > 0);
            assert!(d["processCpuLoad"].as_f64().unwrap() <= 1.0);
            assert_eq!(d["jvmUpTime"], 7);
            for k in [
                "totalPhysicalMemorySize",
                "freePhysicalMemorySize",
                "totalSwapSpaceSize",
                "freeSwapSpaceSize",
                "openFileDescriptorCount",
                "maxFileDescriptorCount",
                "systemCpuLoad",
            ] {
                assert!(d[k].is_number(), "{k}");
            }
        }
    }

    #[test]
    fn host_facts_read_does_not_panic() {
        let f = HostFacts::read();
        assert!(info_doc(&f, 0)["threadCount"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn mail_doc_never_names_a_password_and_defaults_port_25() {
        let mut c = Config {
            smtp_host: None,
            smtp_password: Some("hunter2".into()),
            ..Default::default()
        };
        let d = mail_doc(&c);
        assert_eq!(d["port"], 25);
        assert_eq!(d["enabled"], false);
        let keys: Vec<&String> = d.as_object().unwrap().keys().collect();
        assert!(keys
            .iter()
            .all(|k| !k.to_ascii_lowercase().contains("pass")));
        assert!(!d.to_string().contains("hunter2"));
        for k in ["from", "subject_prefix"] {
            assert!(d[k].is_string(), "{k}");
        }

        c.smtp_host = Some("mail.example".into());
        c.smtp_port = 465;
        c.smtp_tls_mode = "tls".into();
        let d = mail_doc(&c);
        assert_eq!(
            (d["enabled"].clone(), d["port"].clone()),
            (json!(true), json!(465))
        );
        assert_eq!(
            (d["ssl"].clone(), d["tls"].clone()),
            (json!(true), json!(false))
        );
        c.smtp_tls_mode = "starttls-opportunistic".into();
        assert_eq!(mail_doc(&c)["tls"], true);
    }

    #[test]
    fn identity_documents() {
        let s = service_doc("http://h:1");
        assert_eq!(s["id"], SERVICE_ID);
        assert_eq!(s["type"], "jfrt");
        assert_eq!(s["url"], "http://h:1/artifactory");
        assert!(s.get("utc_time_offset").is_some() && s.get("timezone_id").is_some());
        assert!(proxy_not_found("x").contains("not found"));
        let sec = security_doc(true);
        assert_eq!(sec["anonymous_access_enabled"], true);
        assert_eq!(sec["hide_unauthorized_resources"], false);
    }

    #[test]
    fn status_version_and_locks() {
        let st = status_doc();
        assert_eq!(st["nodes"][0]["state"], "RUNNING");
        assert_eq!(st["isHa"], false);
        let v = version_document();
        assert_eq!(v["version"], ARTIFACTORY_VERSION);
        for k in ["revision", "license", "entitlements", "servicesVersions"] {
            assert!(v.get(k).is_some(), "{k}");
        }
        assert!(v["addons"].is_array());
        assert_eq!(local_lock()["nodeId"], NODE_ID);
    }

    #[test]
    fn readouts_are_not_on_the_anonymous_table() {
        use axum::http::Method;
        for p in [
            "/artifactory/api/system/configuration/platform/baseUrl",
            "/artifactory/api/system/info",
            "/artifactory/api/system/serverTime",
            "/artifactory/api/system/service",
            "/artifactory/api/system/version/product",
        ] {
            assert!(!super::super::anonymous::may_reach(&Method::GET, p), "{p}");
        }
    }
}
