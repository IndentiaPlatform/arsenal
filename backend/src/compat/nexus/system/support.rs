//! `POST /v1/support/supportzip` and `/v1/support/supportzippath`
//! (REQ-NEXUS-SYSTEM-022).
//!
//! Each request flag selects a part of the archive, under Nexus's layout:
//! `systemInformation` → `support/info/sysinfo.json`, `threadDump` →
//! `support/info/threads.txt`, `metrics` → `support/info/metrics.json`,
//! `configuration` → `support/info/configuration.json`, `security` →
//! `support/info/security.json`. The log flags select nothing: Arsenal logs
//! to stdout and keeps no log files. Nothing secret goes in: no environment,
//! no credentials, no connection strings.
//!
//! The download variant streams the zip as an attachment; the path variant
//! writes it to `<data dir>/downloads/` (Nexus's `$data-dir/downloads`) and
//! answers `{file, name, size, truncated}`. Archives are always well below
//! the 30 MB `limitZipSize` cap, so `truncated` is always `false`.

use std::io::Write;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use axum::{
    body::Bytes,
    extract::State,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Router,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json;

pub const SUPPORT_ZIP: &str = "/service/rest/v1/support/supportzip";
pub const SUPPORT_ZIP_PATH: &str = "/service/rest/v1/support/supportzippath";

/// Sub-directory of the data dir the path variant writes to.
const DOWNLOADS: &str = "downloads";

/// Per-process sequence behind the `-N` suffix of the file name.
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// The request body; every flag defaults to `false`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SupportZipRequest {
    system_information: bool,
    thread_dump: bool,
    metrics: bool,
    configuration: bool,
    security: bool,
    log: bool,
    task_log: bool,
    audit_log: bool,
    jmx: bool,
    replication: bool,
    limit_file_sizes: bool,
    limit_zip_size: bool,
    archived_log: bool,
    hostname: Option<String>,
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(SUPPORT_ZIP, post(download))
        .route(SUPPORT_ZIP_PATH, post(to_path))
}

/// `support-YYYYMMDD-HHMMSS-N.zip`.
fn file_name(now: DateTime<Utc>, n: u64) -> String {
    format!("support-{}-{n}.zip", now.format("%Y%m%d-%H%M%S"))
}

fn next_name(now: DateTime<Utc>) -> String {
    file_name(now, SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1)
}

/// The Atlas system-information document (Nexus's `sysinfo.json` is the
/// same one `GET /atlas/system-information` serves).
fn sysinfo(now: DateTime<Utc>, hostname: &str, state: Option<&SharedState>) -> Value {
    super::info::document(&super::info::Context {
        now,
        hostname: hostname.to_string(),
        data_dir: state
            .map(|s| data_dir(&s.config.storage_path))
            .unwrap_or_else(std::env::temp_dir),
        storage_backend: state
            .map(|s| s.config.storage_backend.clone())
            .unwrap_or_default(),
    })
}

/// A Rust process cannot dump the stacks of its threads; report what the
/// runtime knows instead, in the plain-text spirit of a Java thread dump.
fn threads(now: DateTime<Utc>) -> String {
    let handle = tokio::runtime::Handle::try_current().ok();
    let workers = handle
        .as_ref()
        .map(|h| h.metrics().num_workers())
        .unwrap_or(0);
    format!(
        "Thread dump at {}\nprocess {} ({} {})\ntokio worker threads: {workers}\n\
         Stack traces are not available for native threads.\n",
        now.to_rfc3339_opts(SecondsFormat::Secs, true),
        std::process::id(),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

fn metrics(state: &SharedState) -> Value {
    json!({
        "db.pool.size": state.db.size(),
        "db.pool.idle": state.db.num_idle(),
    })
}

fn configuration(state: &SharedState) -> Value {
    json!({
        "storage.backend": state.config.storage_backend,
        "data-dir": data_dir(&state.config.storage_path).display().to_string(),
    })
}

fn security() -> Value {
    json!({ "note": "users, roles and secrets are not exported" })
}

/// The selected parts as `(path in the archive, bytes)`.
fn parts(
    req: &SupportZipRequest,
    now: DateTime<Utc>,
    state: Option<&SharedState>,
) -> Vec<(&'static str, Vec<u8>)> {
    let hostname = req
        .hostname
        .clone()
        .filter(|h| !h.trim().is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "localhost".into());
    let mut out = Vec::new();
    if req.system_information {
        out.push((
            "support/info/sysinfo.json",
            json::to_pretty_string(&sysinfo(now, &hostname, state)).into_bytes(),
        ));
    }
    if req.thread_dump {
        out.push(("support/info/threads.txt", threads(now).into_bytes()));
    }
    if let Some(state) = state {
        if req.metrics {
            out.push((
                "support/info/metrics.json",
                json::to_pretty_string(&metrics(state)).into_bytes(),
            ));
        }
        if req.configuration {
            out.push((
                "support/info/configuration.json",
                json::to_pretty_string(&configuration(state)).into_bytes(),
            ));
        }
    }
    if req.security {
        out.push((
            "support/info/security.json",
            json::to_pretty_string(&security()).into_bytes(),
        ));
    }
    out
}

fn build_zip(parts: &[(&str, Vec<u8>)]) -> std::io::Result<Vec<u8>> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (path, data) in parts {
        w.start_file(*path, opts).map_err(std::io::Error::other)?;
        w.write_all(data)?;
    }
    Ok(w.finish().map_err(std::io::Error::other)?.into_inner())
}

/// The data directory as an absolute path.
pub(super) fn data_dir(storage_path: &str) -> PathBuf {
    let p = FsPath::new(storage_path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(p)
    }
}

fn io_error(err: std::io::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

fn parse(raw: &[u8]) -> NexusResult<SupportZipRequest> {
    if raw.iter().all(u8::is_ascii_whitespace) {
        return Ok(SupportZipRequest::default());
    }
    json::parse(raw)
}

async fn download(State(state): State<SharedState>, raw: Bytes) -> NexusResult<Response> {
    let req = parse(&raw)?;
    let now = Utc::now();
    let zip = build_zip(&parts(&req, now, Some(&state))).map_err(io_error)?;
    let disposition = format!("attachment; filename=\"{}\"", next_name(now));
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        zip,
    )
        .into_response())
}

/// Writes `bytes` to a fresh file in `dir`, bumping `-N` past existing names.
fn store(dir: &FsPath, now: DateTime<Utc>, bytes: &[u8]) -> std::io::Result<(PathBuf, String)> {
    std::fs::create_dir_all(dir)?;
    loop {
        let name = next_name(now);
        let path = dir.join(&name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(bytes)?;
                return Ok((path, name));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

fn path_body(path: &FsPath, name: &str, size: usize) -> Value {
    json!({
        "file": path.display().to_string(),
        "name": name,
        "size": size,
        "truncated": false,
    })
}

async fn to_path(State(state): State<SharedState>, raw: Bytes) -> NexusResult<Response> {
    let req = parse(&raw)?;
    let now = Utc::now();
    let zip = build_zip(&parts(&req, now, Some(&state))).map_err(io_error)?;
    let dir = data_dir(&state.config.storage_path).join(DOWNLOADS);
    let size = zip.len();
    let (path, name) = tokio::task::spawn_blocking(move || store(&dir, now, &zip))
        .await
        .map_err(|e| NexusError::server_text(e.to_string()))?
        .map_err(io_error)?;
    Ok(json::pretty(&path_body(&path, &name, size)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::io::Read;

    fn names(zip: &[u8]) -> Vec<String> {
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
        (0..a.len())
            .map(|i| a.by_index(i).unwrap().name().unwrap().to_string())
            .collect()
    }

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 26, 7, 5, 9).unwrap()
    }

    #[test]
    fn file_name_pattern() {
        assert_eq!(file_name(at(), 3), "support-20261126-070509-3.zip");
    }

    #[test]
    fn each_flag_selects_its_part() {
        let req: SupportZipRequest =
            parse(br#"{"systemInformation":true,"limitZipSize":true}"#).unwrap();
        let zip = build_zip(&parts(&req, at(), None)).unwrap();
        assert_eq!(names(&zip), ["support/info/sysinfo.json"]);
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(&zip)).unwrap();
        let mut s = String::new();
        a.by_name("support/info/sysinfo.json")
            .unwrap()
            .read_to_string(&mut s)
            .unwrap();
        assert!(serde_json::from_str::<Value>(&s).unwrap().is_object());

        let req: SupportZipRequest = parse(br#"{"threadDump":true}"#).unwrap();
        let zip = build_zip(&parts(&req, at(), None)).unwrap();
        assert_eq!(names(&zip), ["support/info/threads.txt"]);
    }

    #[test]
    fn empty_body_selects_nothing() {
        let req = parse(b"").unwrap();
        assert!(parts(&req, at(), None).is_empty());
        assert!(!build_zip(&[]).unwrap().is_empty());
    }

    #[test]
    fn store_writes_unique_files_and_path_body_has_four_keys() {
        let dir = tempfile::tempdir().unwrap();
        let (p1, n1) = store(dir.path(), at(), b"abc").unwrap();
        let (p2, n2) = store(dir.path(), at(), b"abc").unwrap();
        assert_ne!(n1, n2);
        assert!(p1.ends_with(&n1) && p2.exists());
        let v = path_body(&p1, &n1, 3);
        assert_eq!(v.as_object().unwrap().len(), 4);
        assert_eq!(v["truncated"], false);
    }

    #[test]
    fn relative_data_dir_becomes_absolute() {
        assert!(data_dir("rel/x").is_absolute());
        assert_eq!(data_dir("/a/b"), PathBuf::from("/a/b"));
    }
}
