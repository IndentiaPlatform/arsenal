//! `/service/rest/metrics/{ping,threads,data,prometheus}` (REQ-NEXUS-SYSTEM-047)
//! and the legacy `/service/metrics/*` redirects (REQ-NEXUS-SYSTEM-048).
//!
//! Nexus serves the Dropwizard metrics servlets: they need an authenticated
//! caller (the anonymous user gets the `401` challenge, not a `403`) holding
//! `nexus:metrics:read`. The fork runs no JVM, so the `jvm.*` gauges are
//! derived from the process's own statistics: resident memory stands in for
//! the heap, the rest of the mapped memory for non-heap, and the OS threads
//! for the thread states. `prometheus` is those gauges in the exposition
//! format followed by the fork's own Prometheus registry.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Instant;

use axum::{
    extract::{Path, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get},
    Extension, Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::NexusError;

pub const PING: &str = "/service/rest/metrics/ping";
pub const THREADS: &str = "/service/rest/metrics/threads";
pub const DATA: &str = "/service/rest/metrics/data";
pub const PROMETHEUS: &str = "/service/rest/metrics/prometheus";

/// The legacy servlet prefix, redirected to the REST one.
pub const LEGACY_PREFIX: &str = "/service/metrics";
/// The legacy health check, now `/v1/status/check`.
const LEGACY_HEALTHCHECK: &str = "healthcheck";
const STATUS_CHECK: &str = "/service/rest/v1/status/check";
/// The servlets the legacy prefix redirects one-to-one.
const SERVLETS: &[&str] = &["ping", "threads", "data", "prometheus"];

/// The permission every metrics servlet requires.
pub const METRICS_READ: &str = "nexus:metrics:read";
/// The Dropwizard registry format version `data` reports.
const REGISTRY_VERSION: &str = "4.0.0";
/// The Dropwizard servlets' cache header.
const NO_CACHE: &str = "must-revalidate,no-cache,no-store";
const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// When the metrics were first wired (stands in for the JVM start).
static STARTED: OnceLock<Instant> = OnceLock::new();

/// The authenticated servlets (behind the Nexus auth layers).
pub fn routes() -> Router<SharedState> {
    STARTED.get_or_init(Instant::now);
    Router::new()
        .route(PING, get(ping))
        .route(THREADS, get(threads))
        .route(DATA, get(data))
        .route(PROMETHEUS, get(prometheus))
}

/// The legacy redirects, answered before (without) authentication.
pub fn legacy_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(LEGACY_PREFIX, any(legacy_not_found))
        .route(&format!("{LEGACY_PREFIX}/{{*rest}}"), any(legacy))
}

/// Whether `path` is under the legacy metrics prefix.
pub fn owns_path(path: &str) -> bool {
    path.strip_prefix(LEGACY_PREFIX)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Where a legacy servlet path moved, `None` for an unknown one.
pub fn legacy_target(rest: &str) -> Option<String> {
    if rest == LEGACY_HEALTHCHECK {
        Some(STATUS_CHECK.to_string())
    } else if SERVLETS.contains(&rest) {
        Some(format!("/service/rest/metrics/{rest}"))
    } else {
        None
    }
}

async fn legacy(Path(rest): Path<String>) -> Response {
    match legacy_target(&rest) {
        Some(location) => {
            let mut resp = NexusError::empty(StatusCode::MOVED_PERMANENTLY).into_response();
            if let Ok(v) = HeaderValue::from_str(&location) {
                resp.headers_mut().insert(header::LOCATION, v);
            }
            resp
        }
        None => legacy_not_found().await,
    }
}

async fn legacy_not_found() -> Response {
    NexusError::empty(StatusCode::NOT_FOUND).into_response()
}

/// `401` for anyone but an authenticated user (the extractor), `403`
/// without `nexus:metrics:read`.
async fn gate(user: &NexusUser, authz: &Authz, path: &str) -> Result<(), Response> {
    authz
        .require(&NexusPrincipal::User(user.0.clone()), METRICS_READ, path)
        .await
}

fn text(content_type: &'static str, body: String) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, NO_CACHE),
        ],
        body,
    )
        .into_response()
}

async fn ping(user: NexusUser, Extension(authz): Extension<Authz>) -> Response {
    if let Err(resp) = gate(&user, &authz, PING).await {
        return resp;
    }
    text("text/plain", "pong\n".to_string())
}

async fn threads(user: NexusUser, Extension(authz): Extension<Authz>) -> Response {
    if let Err(resp) = gate(&user, &authz, THREADS).await {
        return resp;
    }
    text("text/plain", thread_dump(&ProcessSample::take().threads))
}

async fn data(user: NexusUser, Extension(authz): Extension<Authz>) -> Response {
    if let Err(resp) = gate(&user, &authz, DATA).await {
        return resp;
    }
    text(
        "application/json",
        registry_json(&gauges(&ProcessSample::take())).to_string(),
    )
}

async fn prometheus(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
) -> Response {
    if let Err(resp) = gate(&user, &authz, PROMETHEUS).await {
        return resp;
    }
    let mut body = exposition(&gauges(&ProcessSample::take()));
    if let Some(handle) = state.metrics_handle.as_ref() {
        body.push_str(&handle.render());
    }
    text(PROMETHEUS_CONTENT_TYPE, body)
}

// ------------------------------------------------------------ process sample

/// A Java thread state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadState {
    Runnable,
    Waiting,
    TimedWaiting,
    Blocked,
}

impl ThreadState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Runnable => "RUNNABLE",
            Self::Waiting => "WAITING",
            Self::TimedWaiting => "TIMED_WAITING",
            Self::Blocked => "BLOCKED",
        }
    }

    /// The state of a Linux `/proc/<pid>/task/<tid>/stat` state letter.
    pub fn from_proc(c: char) -> Self {
        match c {
            'R' => Self::Runnable,
            'D' => Self::Blocked,
            _ => Self::Waiting,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadInfo {
    pub id: u64,
    pub name: String,
    pub state: ThreadState,
}

/// What the gauges are computed from.
#[derive(Debug, Clone, Default)]
pub struct ProcessSample {
    pub resident_bytes: u64,
    pub virtual_bytes: u64,
    pub physical_bytes: u64,
    pub threads: Vec<ThreadInfo>,
    pub uptime_ms: u64,
    pub cpus: u64,
}

impl ProcessSample {
    pub fn take() -> Self {
        let mut s = os::sample();
        if s.threads.is_empty() {
            s.threads.push(ThreadInfo {
                id: 1,
                name: "main".into(),
                state: ThreadState::Runnable,
            });
        }
        s.uptime_ms = STARTED
            .get_or_init(Instant::now)
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        s.cpus = std::thread::available_parallelism()
            .map(|n| n.get() as u64)
            .unwrap_or(1);
        s
    }
}

#[cfg(unix)]
fn page_size() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(n).unwrap_or(4096)
}

#[cfg(unix)]
fn physical_bytes() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    u64::try_from(pages).unwrap_or(0) * page_size()
}

#[cfg(target_os = "linux")]
mod os {
    use super::*;

    pub fn sample() -> ProcessSample {
        let mut s = ProcessSample {
            physical_bytes: physical_bytes(),
            ..Default::default()
        };
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
            let mut it = statm
                .split_whitespace()
                .map(|v| v.parse::<u64>().unwrap_or(0));
            let size = it.next().unwrap_or(0);
            let resident = it.next().unwrap_or(0);
            s.virtual_bytes = size * page_size();
            s.resident_bytes = resident * page_size();
        }
        if let Ok(dir) = std::fs::read_dir("/proc/self/task") {
            for entry in dir.flatten() {
                let Some(id) = entry.file_name().to_str().and_then(|t| t.parse().ok()) else {
                    continue;
                };
                let path = entry.path();
                let name = std::fs::read_to_string(path.join("comm"))
                    .map(|n| n.trim().to_string())
                    .unwrap_or_default();
                let state = std::fs::read_to_string(path.join("stat"))
                    .ok()
                    .and_then(|st| proc_state(&st))
                    .map(ThreadState::from_proc)
                    .unwrap_or(ThreadState::Waiting);
                s.threads.push(ThreadInfo { id, name, state });
            }
            s.threads.sort_by_key(|t| t.id);
        }
        s
    }

    /// The state letter after the `(comm)` field of a stat line.
    fn proc_state(stat: &str) -> Option<char> {
        stat.rsplit_once(')')?.1.trim_start().chars().next()
    }
}

#[cfg(target_os = "macos")]
mod os {
    use super::*;

    pub fn sample() -> ProcessSample {
        let mut s = ProcessSample {
            physical_bytes: physical_bytes(),
            ..Default::default()
        };
        // SAFETY: proc_taskinfo is plain data; proc_pidinfo writes at most
        // `size` bytes into it and returns the number written.
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let n = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDTASKINFO,
                0,
                (&mut info as *mut libc::proc_taskinfo).cast(),
                size,
            )
        };
        if n == size {
            s.resident_bytes = info.pti_resident_size;
            s.virtual_bytes = info.pti_virtual_size;
            // Thread names are not readable across threads here: report the
            // count, the first `running` of them runnable.
            let total = u64::try_from(info.pti_threadnum).unwrap_or(0).max(1);
            let running = u64::try_from(info.pti_numrunning).unwrap_or(0);
            s.threads = (1..=total)
                .map(|id| ThreadInfo {
                    id,
                    name: if id == 1 {
                        "main".into()
                    } else {
                        format!("worker-{id}")
                    },
                    state: if id <= running.max(1) {
                        ThreadState::Runnable
                    } else {
                        ThreadState::Waiting
                    },
                })
                .collect();
        }
        s
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod os {
    use super::*;

    pub fn sample() -> ProcessSample {
        ProcessSample::default()
    }
}

// ------------------------------------------------------------------ renderers

/// The Dropwizard `ThreadDump` text: one `"<name>" id=<n> state=<STATE>`
/// paragraph per thread.
pub fn thread_dump(threads: &[ThreadInfo]) -> String {
    let mut out = String::new();
    for t in threads {
        let name = t.name.replace('"', "'");
        out.push_str(&format!(
            "\"{name}\" id={} state={}\n\n",
            t.id,
            t.state.as_str()
        ));
    }
    out
}

/// The `jvm.*` gauges of a sample, by Dropwizard name.
pub fn gauges(s: &ProcessSample) -> BTreeMap<&'static str, f64> {
    let heap_used = s.resident_bytes as f64;
    let heap_max = (s.physical_bytes.max(s.resident_bytes)) as f64;
    let non_heap = s.virtual_bytes.saturating_sub(s.resident_bytes) as f64;
    let ratio = |a: f64, b: f64| if b > 0.0 { a / b } else { 0.0 };
    let count = |st: ThreadState| s.threads.iter().filter(|t| t.state == st).count() as f64;
    let threads = s.threads.len() as f64;
    BTreeMap::from([
        ("jvm.memory.heap.init", heap_used),
        ("jvm.memory.heap.used", heap_used),
        ("jvm.memory.heap.committed", heap_used),
        ("jvm.memory.heap.max", heap_max),
        ("jvm.memory.heap.usage", ratio(heap_used, heap_max)),
        ("jvm.memory.non-heap.init", 0.0),
        ("jvm.memory.non-heap.used", non_heap),
        ("jvm.memory.non-heap.committed", non_heap),
        ("jvm.memory.non-heap.max", -1.0),
        ("jvm.memory.non-heap.usage", ratio(non_heap, non_heap)),
        ("jvm.memory.total.init", heap_used),
        ("jvm.memory.total.used", heap_used + non_heap),
        ("jvm.memory.total.committed", heap_used + non_heap),
        ("jvm.memory.total.max", heap_max),
        ("jvm.thread-states.count", threads),
        ("jvm.thread-states.daemon.count", (threads - 1.0).max(0.0)),
        ("jvm.thread-states.deadlock.count", 0.0),
        ("jvm.thread-states.new.count", 0.0),
        (
            "jvm.thread-states.runnable.count",
            count(ThreadState::Runnable),
        ),
        (
            "jvm.thread-states.waiting.count",
            count(ThreadState::Waiting),
        ),
        (
            "jvm.thread-states.timed_waiting.count",
            count(ThreadState::TimedWaiting),
        ),
        (
            "jvm.thread-states.blocked.count",
            count(ThreadState::Blocked),
        ),
        ("jvm.thread-states.terminated.count", 0.0),
        ("jvm.runtime.uptime", s.uptime_ms as f64),
        ("jvm.os.availableProcessors", s.cpus as f64),
    ])
}

/// The Dropwizard `MetricsServlet` registry body.
pub fn registry_json(gauges: &BTreeMap<&'static str, f64>) -> Value {
    let g: Map<String, Value> = gauges
        .iter()
        .map(|(k, v)| ((*k).to_string(), json!({ "value": v })))
        .collect();
    json!({
        "version": REGISTRY_VERSION,
        "gauges": g,
        "counters": {},
        "histograms": {},
        "meters": {},
        "timers": {},
    })
}

/// A Dropwizard name as a Prometheus metric name.
pub fn prometheus_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == ':' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The gauges in the Prometheus text exposition format 0.0.4.
pub fn exposition(gauges: &BTreeMap<&'static str, f64>) -> String {
    let mut out = String::new();
    for (k, v) in gauges {
        let n = prometheus_name(k);
        out.push_str(&format!(
            "# HELP {n} Generated from Dropwizard metric import (metric={k}, type=gauge)\n\
             # TYPE {n} gauge\n{n} {v}\n"
        ));
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ProcessSample {
        ProcessSample {
            resident_bytes: 100,
            virtual_bytes: 300,
            physical_bytes: 1000,
            threads: vec![
                ThreadInfo {
                    id: 1,
                    name: "main".into(),
                    state: ThreadState::Runnable,
                },
                ThreadInfo {
                    id: 7,
                    name: "tokio \"w\"".into(),
                    state: ThreadState::Waiting,
                },
            ],
            uptime_ms: 5,
            cpus: 4,
        }
    }

    #[test]
    fn legacy_targets() {
        assert_eq!(
            legacy_target("healthcheck").as_deref(),
            Some("/service/rest/v1/status/check")
        );
        for p in SERVLETS {
            assert_eq!(legacy_target(p), Some(format!("/service/rest/metrics/{p}")));
        }
        assert_eq!(legacy_target("other"), None);
        assert_eq!(legacy_target("ping/x"), None);
    }

    #[test]
    fn owns_the_legacy_prefix_by_segment() {
        assert!(owns_path("/service/metrics"));
        assert!(owns_path("/service/metrics/ping"));
        assert!(!owns_path("/service/metricsx"));
        assert!(!owns_path("/service/rest/metrics/ping"));
    }

    #[test]
    fn thread_dump_lines() {
        let dump = thread_dump(&sample().threads);
        assert_eq!(
            dump,
            "\"main\" id=1 state=RUNNABLE\n\n\"tokio 'w'\" id=7 state=WAITING\n\n"
        );
        assert_eq!(ThreadState::from_proc('R'), ThreadState::Runnable);
        assert_eq!(ThreadState::from_proc('D'), ThreadState::Blocked);
        assert_eq!(ThreadState::from_proc('S'), ThreadState::Waiting);
    }

    #[test]
    fn registry_json_shape() {
        let v = registry_json(&gauges(&sample()));
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "counters",
                "gauges",
                "histograms",
                "meters",
                "timers",
                "version"
            ]
        );
        assert_eq!(v["version"], "4.0.0");
        assert_eq!(v["gauges"]["jvm.memory.heap.used"]["value"], 100.0);
        assert_eq!(v["gauges"]["jvm.memory.non-heap.used"]["value"], 200.0);
        assert_eq!(v["gauges"]["jvm.memory.heap.usage"]["value"], 0.1);
        assert_eq!(v["gauges"]["jvm.thread-states.count"]["value"], 2.0);
        assert_eq!(
            v["gauges"]["jvm.thread-states.runnable.count"]["value"],
            1.0
        );
        let jvm = v["gauges"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| k.starts_with("jvm."))
            .count();
        assert!(jvm > 10);
    }

    #[test]
    fn exposition_lines() {
        assert_eq!(
            prometheus_name("jvm.thread-states.count"),
            "jvm_thread_states_count"
        );
        let text = exposition(&gauges(&sample()));
        assert!(text.contains("# TYPE jvm_memory_heap_used gauge\njvm_memory_heap_used 100\n"));
        assert!(text.contains("# HELP jvm_memory_heap_used Generated"));
        assert!(text.contains("\njvm_memory_heap_usage 0.1\n"));
    }

    #[test]
    fn a_live_sample_has_a_thread() {
        let s = ProcessSample::take();
        assert!(!s.threads.is_empty());
        assert!(s.cpus >= 1);
    }
}
