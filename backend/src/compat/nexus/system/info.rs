//! `GET /service/rest/atlas/system-information` (REQ-NEXUS-SYSTEM-053).
//!
//! Nexus's Atlas system-information document: exactly eleven sections, each
//! an object. Monitoring scripts read `nexus-status` (`edition`, `version`,
//! `buildRevision`, `buildTimestamp`), and the support zip's
//! `sysinfo.json` is the same document. The fork runs no JVM, so the
//! `system-*` sections describe the process and host it actually runs on;
//! `system-environment` lists only variables that cannot hold a secret.
//! Authorization is the endpoint table's `nexus:atlas:read` (anonymous →
//! `401`).

use std::path::Path as FsPath;

use axum::{
    extract::State,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::nexus::SERVER_HEADER;

use super::metrics::ProcessSample;

pub const SYSTEM_INFORMATION: &str = "/service/rest/atlas/system-information";

/// The eleven sections, in Nexus's (alphabetical) order.
pub const SECTIONS: [&str; 11] = [
    "nexus-configuration",
    "nexus-license",
    "nexus-node",
    "nexus-properties",
    "nexus-status",
    "system-environment",
    "system-filestores",
    "system-network",
    "system-properties",
    "system-runtime",
    "system-time",
];

/// Environment variables safe to show (never credentials).
const SAFE_ENV: &[&str] = &[
    "HOME", "HOSTNAME", "LANG", "LC_ALL", "PATH", "PWD", "SHELL", "TERM", "TZ", "USER",
];

pub fn routes() -> Router<SharedState> {
    Router::new().route(SYSTEM_INFORMATION, get(system_information))
}

async fn system_information(State(state): State<SharedState>) -> Response {
    let ctx = Context {
        now: Utc::now(),
        hostname: hostname(),
        data_dir: super::support::data_dir(&state.config.storage_path),
        storage_backend: state.config.storage_backend.clone(),
    };
    let doc = tokio::task::spawn_blocking(move || document(&ctx))
        .await
        .unwrap_or_else(|_| Value::Object(Map::new()));
    Json(doc).into_response()
}

/// What the document is built from.
pub struct Context {
    pub now: DateTime<Utc>,
    pub hostname: String,
    pub data_dir: std::path::PathBuf,
    pub storage_backend: String,
}

/// This node's host name (`HOSTNAME`, else `localhost`).
pub fn hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| "localhost".into())
}

/// `3.97.2-02` from `Nexus/3.97.2-02 (COMMUNITY)`.
pub fn nexus_version() -> &'static str {
    SERVER_HEADER
        .split_once('/')
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap_or_default()
}

/// The edition named in the `Server` header (`COMMUNITY`).
pub fn edition() -> &'static str {
    SERVER_HEADER
        .rsplit_once('(')
        .map(|(_, e)| e.trim_end_matches(')'))
        .unwrap_or("COMMUNITY")
}

/// Nexus's `yyyy-MM-dd-HHmm-ssSS` build timestamp.
fn build_timestamp(epoch_secs: i64) -> String {
    Utc.timestamp_opt(epoch_secs, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d-%H%M-%S00").to_string())
        .unwrap_or_default()
}

fn nexus_status() -> Value {
    let epoch = env!("RELEASE_DATE_FLOOR_EPOCH").parse::<i64>().unwrap_or(0);
    json!({
        "buildRevision": env!("GIT_SHA"),
        "buildTimestamp": build_timestamp(epoch),
        "edition": edition(),
        "version": nexus_version(),
    })
}

/// The whole document.
pub fn document(ctx: &Context) -> Value {
    let process = ProcessSample::take();
    let data_dir = ctx.data_dir.display().to_string();
    let mut doc = Map::new();
    doc.insert(
        "nexus-configuration".into(),
        json!({
            "installDirectory": std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.display().to_string()))
                .unwrap_or_default(),
            "workingDirectory": data_dir,
            "temporaryDirectory": std::env::temp_dir().display().to_string(),
            "storageBackend": ctx.storage_backend,
        }),
    );
    doc.insert(
        "nexus-license".into(),
        json!({ "licenseInstalled": false, "edition": edition() }),
    );
    doc.insert(
        "nexus-node".into(),
        json!({ "node-id": node_id(&ctx.hostname), "hostname": ctx.hostname, "clustered": false }),
    );
    doc.insert(
        "nexus-properties".into(),
        json!({
            "nexus-edition": edition(),
            "nexus-context-path": "/",
            "karaf.data": data_dir,
            "implementation": "arsenal",
            "implementationVersion": env!("CARGO_PKG_VERSION"),
        }),
    );
    doc.insert("nexus-status".into(), nexus_status());
    doc.insert(
        "system-environment".into(),
        environment(|k| std::env::var(k).ok()),
    );
    doc.insert("system-filestores".into(), filestores(&ctx.data_dir));
    doc.insert(
        "system-network".into(),
        json!({ ctx.hostname.clone(): { "hostname": ctx.hostname, "up": true } }),
    );
    doc.insert(
        "system-properties".into(),
        json!({
            "os.name": std::env::consts::OS,
            "os.arch": std::env::consts::ARCH,
            "file.separator": std::path::MAIN_SEPARATOR.to_string(),
            "user.dir": std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default(),
            "java.io.tmpdir": std::env::temp_dir().display().to_string(),
        }),
    );
    doc.insert(
        "system-runtime".into(),
        json!({
            "availableProcessors": process.cpus,
            "totalMemory": process.virtual_bytes,
            "freeMemory": process.virtual_bytes.saturating_sub(process.resident_bytes),
            "maxMemory": process.physical_bytes,
            "threads": process.threads.len(),
            "uptime": process.uptime_ms,
            "pid": std::process::id(),
        }),
    );
    doc.insert(
        "system-time".into(),
        json!({
            "timestamp": ctx.now.timestamp_millis(),
            "timezone": "UTC",
            "current": ctx.now.to_rfc3339_opts(SecondsFormat::Millis, true),
        }),
    );
    Value::Object(doc)
}

/// A stable node id derived from the host name (Nexus's is a UUID).
fn node_id(hostname: &str) -> String {
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_DNS, hostname.as_bytes())
        .to_string()
        .to_uppercase()
}

/// The [`SAFE_ENV`] variables that are set.
fn environment(get: impl Fn(&str) -> Option<String>) -> Value {
    let mut m = Map::new();
    for k in SAFE_ENV {
        if let Some(v) = get(k) {
            m.insert((*k).into(), Value::String(v));
        }
    }
    Value::Object(m)
}

/// The file store holding the data directory.
fn filestores(data_dir: &FsPath) -> Value {
    let usable = crate::compat::nexus::repos::blobstores::available_space(data_dir);
    json!({
        data_dir.display().to_string(): {
            "path": data_dir.display().to_string(),
            "usableSpace": usable,
        }
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Context {
        Context {
            now: Utc.with_ymd_and_hms(2026, 11, 26, 7, 5, 9).unwrap(),
            hostname: "node-a".into(),
            data_dir: std::env::temp_dir(),
            storage_backend: "filesystem".into(),
        }
    }

    #[test]
    fn exactly_the_eleven_object_sections() {
        let doc = document(&ctx());
        let obj = doc.as_object().unwrap();
        let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, SECTIONS);
        assert!(obj.values().all(Value::is_object));
    }

    #[test]
    fn nexus_status_names_edition_and_version() {
        let doc = document(&ctx());
        let status = doc["nexus-status"].as_object().unwrap();
        let mut keys: Vec<&str> = status.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["buildRevision", "buildTimestamp", "edition", "version"]
        );
        assert_eq!(status["edition"], "COMMUNITY");
        assert_eq!(status["version"], "3.97.2-02");
        assert!(SERVER_HEADER.starts_with(&format!("Arsenal/{} ", nexus_version())));
    }

    #[test]
    fn build_timestamp_format() {
        assert_eq!(build_timestamp(0), "1970-01-01-0000-0000");
        assert_eq!(build_timestamp(1_764_140_709), "2025-11-26-0705-0900");
    }

    #[test]
    fn environment_lists_only_safe_variables() {
        let env = environment(|k| match k {
            "HOME" => Some("/home/n".into()),
            "INDENTIADB_URL" | "JWT_SECRET" => Some("secret".into()),
            _ => None,
        });
        assert_eq!(env, json!({ "HOME": "/home/n" }));
    }

    #[test]
    fn node_id_is_stable() {
        assert_eq!(node_id("a"), node_id("a"));
        assert_ne!(node_id("a"), node_id("b"));
    }
}
