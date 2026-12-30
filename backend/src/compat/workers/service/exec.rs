//! Running a worker: building the job, recording the run, the backoff after
//! repeated failures (REQ-WORKERS-043) and the change feed of the runtime
//! worker-events stream (REQ-WORKERS-036).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use tokio::sync::broadcast;

use super::model;
use super::runtime::{self, Job, Outcome};
use super::store::{self, Worker};
use crate::api::SharedState;
use crate::compat::later::settings;

/// Setting: extra `host[:port]` entries worker code may reach (JSON array).
pub const ALLOWED_HOSTS: &str = "workers.allowed_hosts";

/// Id and removal condition of the backoff alert.
pub const BACKOFF_ALERT: &str = "BACKOFF_WORKER";
pub const ON_WORKER_UPDATE: &str = "ON_WORKER_UPDATE";

/// Consecutive failures that start a backoff episode.
pub const FAILURES_BEFORE_BACKOFF: u32 = 3;
/// Backoff episodes after which the alert is raised.
pub const EPISODES_BEFORE_ALERT: u32 = 2;

/// Who or what triggered a run.
#[derive(Debug, Clone)]
pub struct Trigger {
    /// `triggeredBy` of the record (user name, or `worker` for the scheduler).
    pub by: String,
    pub test_run: bool,
    /// Record even a successful run (debug off).
    pub force_record: bool,
    /// Extra fields of the record (e.g. `triggerID`).
    pub extra: Map<String, Value>,
    /// Bearer token platformHttp calls carry.
    pub token: Option<String>,
}

impl Trigger {
    pub fn user(name: &str, token: Option<String>) -> Self {
        Self {
            by: name.to_string(),
            test_run: false,
            force_record: false,
            extra: Map::new(),
            token,
        }
    }
}

/// `http://<bind address>` with an unspecified host replaced by loopback.
pub fn platform_url(bind: &str) -> String {
    let (host, port) = bind.rsplit_once(':').unwrap_or((bind, "8080"));
    let host = match host {
        "0.0.0.0" | "" | "[::]" | "::" => "127.0.0.1",
        h => h,
    };
    format!("http://{host}:{port}")
}

async fn allowed_hosts(state: &SharedState) -> Vec<String> {
    settings::get(&state.db, ALLOWED_HOSTS)
        .await
        .ok()
        .flatten()
        .and_then(|v| v.as_array().cloned())
        .map(|a| {
            a.iter()
                .filter_map(|h| h.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Run `code` with `data`, the worker's secrets/properties/state when given.
pub async fn run_code(
    state: &SharedState,
    code: &str,
    data: Value,
    worker: Option<&Worker>,
    with_secrets: bool,
    token: Option<String>,
) -> Outcome {
    let job = Job {
        code: code.to_string(),
        data,
        secrets: match worker {
            Some(w) if with_secrets => w.secrets(),
            _ => Map::new(),
        },
        properties: worker
            .map(|w| model::properties_map(&w.stored))
            .unwrap_or_default(),
        state: worker.map(|w| w.state.clone()).unwrap_or_else(|| json!({})),
        platform_url: platform_url(&state.config.bind_address),
        platform_token: token,
        allowed_hosts: allowed_hosts(state).await,
    };
    runtime::run(&job).await
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The history record of one run.
pub fn record_of(
    w: &Worker,
    data: &Value,
    out: &Outcome,
    start_ms: i64,
    end_ms: i64,
    t: &Trigger,
) -> Value {
    let mut rec = json!({
        "historyEntryId": uuid::Uuid::new_v4().to_string(),
        "workerKey": w.key,
        "workerType": w.action,
        "workerProjectKey": w.project_key,
        "executionStatus": out.status(),
        "startTimeMillis": start_ms,
        "endTimeMillis": end_ms.max(start_ms),
        "triggeredBy": t.by,
        "testRun": t.test_run,
        "executedVersion": w.version.to_string(),
        "traceId": uuid::Uuid::new_v4().simple().to_string(),
        "entries": out.logs,
        "executionRequest": data,
        "result": out.data,
    });
    if let Some(code) = out.error_code {
        rec["errorCode"] = json!(code);
    }
    for (k, v) in &t.extra {
        rec[k] = v.clone();
    }
    rec
}

/// Execute stored worker `w` once: run, persist state on success, record
/// (failures always; successes with debug or `force_record`), and feed the
/// backoff.
pub async fn execute(
    state: &SharedState,
    w: &Worker,
    data: Value,
    t: &Trigger,
) -> (Outcome, Value) {
    let start = now_ms();
    let code = w.stored["sourceCode"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let out = run_code(state, &code, data.clone(), Some(w), true, t.token.clone()).await;
    let end = now_ms();
    if let (true, Some(st)) = (out.success, out.state.as_ref()) {
        if let Err(e) = store::save_state(&state.db, &w.key, st).await {
            tracing::warn!("worker {}: state not saved: {e}", w.key);
        }
    }
    let rec = record_of(w, &data, &out, start, end, t);
    let debug = w.stored["debug"].as_bool() == Some(true);
    if !out.success || debug || t.force_record {
        if let Err(e) = store::record(&state.db, &w.key, start, &rec).await {
            tracing::warn!("worker {}: execution not recorded: {e}", w.key);
        }
    }
    // A run refused for want of a runtime slot says nothing about the
    // worker, so it does not count towards its backoff.
    if !t.test_run && out.error_code != Some(runtime::RUNTIME_BUSY) {
        if let Some(episode) = backoff_after(&w.key, out.success, Instant::now()) {
            if episode >= EPISODES_BEFORE_ALERT {
                let alert = json!({
                    "id": BACKOFF_ALERT,
                    "message": format!(
                        "Worker {} failed {} times in a row and is backing off (episode {episode})",
                        w.key, FAILURES_BEFORE_BACKOFF
                    ),
                    "removalCondition": ON_WORKER_UPDATE,
                    "conditionData": null,
                    "createdAt": chrono::Utc::now().to_rfc3339(),
                });
                let _ = store::put_alert(&state.db, &w.key, BACKOFF_ALERT, &alert).await;
            }
        }
    }
    (out, rec)
}

#[derive(Debug, Default, Clone)]
struct Backoff {
    failures: u32,
    episodes: u32,
    until: Option<Instant>,
}

fn backoffs() -> &'static Mutex<HashMap<String, Backoff>> {
    static MAP: OnceLock<Mutex<HashMap<String, Backoff>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

/// Length of backoff episode `n` (1-based): 2 s, doubling, at most 60 s.
pub fn episode_length(n: u32) -> Duration {
    Duration::from_secs((2u64 << n.saturating_sub(1).min(5)).min(60))
}

/// Whether worker `key` is backing off at `now`.
pub fn in_backoff(key: &str, now: Instant) -> bool {
    backoffs()
        .lock()
        .ok()
        .and_then(|m| m.get(key).and_then(|b| b.until))
        .is_some_and(|until| now < until)
}

/// Feed one run's result; `Some(episode)` when it starts a backoff episode.
pub fn backoff_after(key: &str, success: bool, now: Instant) -> Option<u32> {
    let mut map = backoffs().lock().ok()?;
    if success {
        map.remove(key);
        return None;
    }
    let b = map.entry(key.to_string()).or_default();
    b.failures += 1;
    if b.failures < FAILURES_BEFORE_BACKOFF {
        return None;
    }
    b.episodes += 1;
    b.until = Some(now + episode_length(b.episodes));
    Some(b.episodes)
}

/// Forget the backoff of `key` (worker updated or deleted).
pub fn reset_backoff(key: &str) {
    if let Ok(mut map) = backoffs().lock() {
        map.remove(key);
    }
}

/// The change feed of worker definitions.
pub fn changes() -> &'static broadcast::Sender<Value> {
    static TX: OnceLock<broadcast::Sender<Value>> = OnceLock::new();
    TX.get_or_init(|| broadcast::channel(256).0)
}

/// Publish a worker change (`CREATED`, `UPDATED`, `DELETED`).
pub fn publish(kind: &str, key: &str, action: &str) {
    let _ = changes().send(json!({
        "type": kind,
        "workerKey": key,
        "action": action,
        "timestamp": now_ms(),
    }));
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_url_uses_loopback_for_unspecified_hosts() {
        assert_eq!(platform_url("0.0.0.0:8880"), "http://127.0.0.1:8880");
        assert_eq!(platform_url("10.0.0.1:80"), "http://10.0.0.1:80");
    }

    #[test]
    fn backoff_starts_after_three_failures_and_doubles() {
        let k = format!("bk-{}", uuid::Uuid::new_v4());
        let t0 = Instant::now();
        assert_eq!(backoff_after(&k, false, t0), None);
        assert_eq!(backoff_after(&k, false, t0), None);
        assert_eq!(backoff_after(&k, false, t0), Some(1));
        assert!(in_backoff(&k, t0));
        assert!(!in_backoff(&k, t0 + Duration::from_secs(3)));
        assert_eq!(
            backoff_after(&k, false, t0 + Duration::from_secs(3)),
            Some(2)
        );
        assert_eq!(backoff_after(&k, true, t0), None);
        assert!(!in_backoff(&k, t0));
        assert_eq!(episode_length(1), Duration::from_secs(2));
        assert_eq!(episode_length(2), Duration::from_secs(4));
        assert_eq!(episode_length(10), Duration::from_secs(60));
        backoff_after(&k, false, t0);
        reset_backoff(&k);
        assert!(!in_backoff(&k, t0));
    }

    #[test]
    fn records_carry_the_named_fields() {
        let w = Worker::for_tests("k", "GENERIC_EVENT");
        let out = Outcome {
            success: false,
            data: json!({"message": "boom"}),
            state: None,
            logs: vec!["[log] x".into()],
            error_code: Some(runtime::CPU_LIMIT),
            duration_ms: 3,
        };
        let mut t = Trigger::user("admin", None);
        t.extra.insert("triggerID".into(), json!("2026"));
        let r = record_of(&w, &json!({"p": 1}), &out, 10, 5, &t);
        assert_eq!(r["workerKey"], "k");
        assert_eq!(r["executionStatus"], "STATUS_FAIL");
        assert_eq!(r["endTimeMillis"], 10);
        assert_eq!(r["testRun"], false);
        assert_eq!(r["executionRequest"], json!({"p": 1}));
        assert_eq!(r["errorCode"], "CPU_LIMIT");
        assert_eq!(r["triggerID"], "2026");
        assert!(!r["traceId"].as_str().unwrap().is_empty());
    }
}
