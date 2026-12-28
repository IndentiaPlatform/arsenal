//! Background sync worker.
//!
//! Processes the `sync_tasks` queue by transferring artifacts to remote peer
//! instances.  Runs on a 10-second tick, respects per-peer concurrency limits,
//! sync windows, and configurable backoff on failures.
//!
//! For artifacts larger than `SYNC_CHUNKED_THRESHOLD_BYTES`, the worker creates
//! a resumable upload session on the remote peer instead of sending the full
//! file in a single HTTP request. This prevents timeouts and memory exhaustion
//! when syncing large ML models, etc. Image layers are streamed from storage
//! (see [`super::peer_transfer`]), and a layer the peer already holds is not
//! sent again.

use crate::services::cluster_work::{Claimed, WorkerIdentity};
use crate::services::peer_transfer::{
    object_body, pacer_for, send_watched, sole_sender, Progress, BLOB_CACHE_HEADER,
    BLOB_RECEIVED_HEADER, PACKAGE_CACHE_HEADER,
};
use crate::services::transfer_board::{self, Direction, Subject, Watch, TRANSFER_HEADER};
use crate::services::upstream_pause::{self, UpstreamPauseGate};
use crate::storage::{StorageLocation, StorageRegistry};
use arsenal_store::StorePool;
use chrono::{NaiveTime, Timelike, Utc};
use std::sync::Arc;
use tokio::sync::Notify;
use tokio::time::{interval, Duration};
use uuid::Uuid;

pub(super) mod oci_mirror;

/// Default stale peer threshold in minutes (peers with no heartbeat for this
/// long are marked offline).  Matches the admin settings default.
///
/// Override with `PEER_STALE_THRESHOLD_MINUTES` (positive integer).  In e2e
/// mesh tests this is typically lowered to 1 minute so failover fits within
/// a 90s test budget; production should keep the conservative default to
/// avoid flapping under transient heartbeat loss.
const STALE_PEER_THRESHOLD_MINUTES: i32 = 5;

/// Default interval between active peer liveness probes.
const PEER_HEARTBEAT_INTERVAL_SECS: u64 = 60;

/// Default timeout for one peer liveness probe request.
const PEER_HEARTBEAT_TIMEOUT_SECS: u64 = 10;

/// How many ticks (10s each) between stale peer detection runs.
/// 6 ticks = 60 seconds.
///
/// Override with `PEER_STALE_CHECK_INTERVAL_TICKS` (positive integer).  Each
/// tick is `TICK_INTERVAL_SECS` (10s); the failover detection latency is
/// `(stale_check_interval_ticks * 10s) + (stale_threshold_minutes * 60s)`.
const STALE_CHECK_INTERVAL_TICKS: u64 = 6;

/// Consecutive failed probes or transfers before an online or syncing peer
/// is marked `degraded`. Override with `PEER_DEGRADED_FAILURE_THRESHOLD`
const PEER_DEGRADED_FAILURE_THRESHOLD: i32 = 3;

pub(crate) fn peer_degraded_failure_threshold() -> i32 {
    env_i32_min(
        "PEER_DEGRADED_FAILURE_THRESHOLD",
        PEER_DEGRADED_FAILURE_THRESHOLD,
        1,
    )
}

/// Mark an online or syncing peer `degraded` once it has failed `threshold`
/// consecutive probes or transfers; `offline` stays with the stale-heartbeat
/// sweep, and a good probe brings any of them back. Returns whether the peer
/// was demoted.
///
/// One conditional UPDATE, so the failure count and status it acts on are
/// the ones current when the row is written: a probe on another replica that
/// has just reset the peer to online with 0 failures leaves it online, where
/// a read followed by a status-matched write would still demote it.
async fn demote_failing_peer(
    db: &StorePool,
    peer_id: Uuid,
    threshold: i32,
) -> Result<bool, arsenal_store::Error> {
    let result = arsenal_store::query(
        "UPDATE peer_instances SET status = 'degraded', updated_at = NOW() \
         WHERE id = $1 AND status IN ('online', 'syncing') \
           AND consecutive_failures >= $2",
    )
    .bind(peer_id)
    .bind(threshold)
    .execute(db)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Read the configured stale-peer threshold (minutes) from
/// `PEER_STALE_THRESHOLD_MINUTES`, falling back to
/// `STALE_PEER_THRESHOLD_MINUTES`.  Non-positive values are rejected so we
/// never disable detection by accident.
#[cfg(test)]
pub(crate) fn stale_peer_threshold_minutes() -> i32 {
    stale_threshold_from_env().unwrap_or(STALE_PEER_THRESHOLD_MINUTES)
}

/// The `system_settings` key of the admin-settable stale-peer threshold
/// (`POST /api/v1/admin/settings`, `edge_stale_threshold_minutes`).
pub(crate) const STALE_THRESHOLD_SETTING: &str = "edge_stale_threshold_minutes";

/// A positive `PEER_STALE_THRESHOLD_MINUTES`, which pins the threshold.
pub(crate) fn stale_threshold_from_env() -> Option<i32> {
    std::env::var("PEER_STALE_THRESHOLD_MINUTES")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|&n| n > 0)
}

/// The stale-peer threshold in force (#5652): `PEER_STALE_THRESHOLD_MINUTES`
/// when set, else a positive stored `edge_stale_threshold_minutes`, else the
/// default. The background detector and `POST /api/v1/admin/cleanup` both use
/// it, so the admin setting is the one value an operator sees and changes.
pub(crate) fn resolve_stale_threshold(env: Option<i32>, stored: Option<&serde_json::Value>) -> i32 {
    env.or_else(|| {
        stored
            .and_then(serde_json::Value::as_i64)
            .filter(|n| *n > 0)
            .map(|n| i32::try_from(n).unwrap_or(i32::MAX))
    })
    .unwrap_or(STALE_PEER_THRESHOLD_MINUTES)
}

/// [`resolve_stale_threshold`] against the database. A read error keeps the
/// env/default value rather than skipping detection.
pub(crate) async fn effective_stale_threshold_minutes(db: &StorePool) -> i32 {
    let env = stale_threshold_from_env();
    if env.is_some() {
        return resolve_stale_threshold(env, None);
    }
    let stored: Option<serde_json::Value> = arsenal_store::query_scalar(
        "SELECT value FROM system_settings WHERE key = $1",
    )
    .bind(STALE_THRESHOLD_SETTING)
    .fetch_optional(db)
    .await
    .unwrap_or_else(|e| {
        tracing::warn!(error = %e, "could not read {STALE_THRESHOLD_SETTING}; using the default");
        None
    });
    resolve_stale_threshold(None, stored.as_ref())
}

/// Read the configured stale-check tick interval from
/// `PEER_STALE_CHECK_INTERVAL_TICKS`, falling back to
/// `STALE_CHECK_INTERVAL_TICKS`.  Non-positive values are rejected.
pub(crate) fn stale_check_interval_ticks() -> u64 {
    std::env::var("PEER_STALE_CHECK_INTERVAL_TICKS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(STALE_CHECK_INTERVAL_TICKS)
}

/// Compute the worst-case failover-detection deadline (in seconds) for a
/// given configuration. The deadline is the sum of the polling cadence and
/// the heartbeat threshold: that is the latest point at which a healthy
/// peer can be expected to discover an offline originating peer.
pub(crate) fn failover_detection_deadline_secs(
    stale_check_interval_ticks: u64,
    stale_threshold_minutes: i32,
    tick_interval_secs: u64,
) -> u64 {
    let poll_secs = stale_check_interval_ticks.saturating_mul(tick_interval_secs);
    let threshold_secs = (stale_threshold_minutes.max(0) as u64).saturating_mul(60);
    poll_secs.saturating_add(threshold_secs)
}

/// Duration of each worker tick in seconds.
const TICK_INTERVAL_SECS: u64 = 10;

/// Default per-peer TCP connect timeout (seconds) for sync transfers.
///
/// Bounds how long a single transfer waits to establish a connection to a
/// peer. Without this, a peer whose endpoint black-holes connections (firewall
/// DROP, dead host) would hold a transfer slot for the full request timeout
/// (300s). In a fan-out to multiple peers, that unreachable peer would then
/// occupy one of its own concurrency slots for minutes. Capping the connect
/// phase lets the worker fail the broken leg quickly and retry under backoff,
/// while healthy peers (separate tasks) are unaffected.
///
/// Override with `SYNC_PEER_CONNECT_TIMEOUT_SECS` (positive integer).
const DEFAULT_PEER_CONNECT_TIMEOUT_SECS: u64 = 10;

/// Read the configured per-peer connect timeout from
/// `SYNC_PEER_CONNECT_TIMEOUT_SECS`, falling back to
/// `DEFAULT_PEER_CONNECT_TIMEOUT_SECS`. Non-positive values are rejected.
pub(crate) fn peer_connect_timeout_secs() -> u64 {
    std::env::var("SYNC_PEER_CONNECT_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_PEER_CONNECT_TIMEOUT_SECS)
}

/// Default threshold (in bytes) above which chunked transfer is used instead
/// of a single-request upload.  100 MB.
/// Override with the `SYNC_CHUNKED_THRESHOLD_BYTES` env var.
const DEFAULT_CHUNKED_THRESHOLD_BYTES: i64 = 100 * 1024 * 1024;

/// Default chunk size (in bytes) for chunked transfers.  50 MB.
/// Override with the `SYNC_CHUNK_SIZE_BYTES` env var.
const DEFAULT_SYNC_CHUNK_SIZE_BYTES: i32 = 50 * 1024 * 1024;

const REPLICATION_REQUEST_HEADER: &str = "X-Artifact-Keeper-Replication";
const REPLICATION_REQUEST_VALUE: &str = "true";
const CHECKSUM_SHA256_HEADER: &str = "x-checksum-sha256";

/// Default retry backoff cap for sync tasks.
///
/// The default base backoff is the same value, so retries happen every five
/// minutes unless operators explicitly opt back into exponential backoff.
pub(crate) const DEFAULT_SYNC_TASK_RETRY_BACKOFF_MAX_SECS: u64 = 300;

/// Default maximum retries for sync tasks (matches migration default).
#[allow(dead_code)]
pub(crate) const DEFAULT_MAX_RETRIES: i32 = 3;

/// Second key (lock *class*) for the per-peer claim advisory lock, keeping it in
/// a distinct namespace from other two-key `registry_tx_lease` users such as
/// the scan-result preparer (`scan_result_service`). The first key is the peer
/// id folded to an `i32` (`fold_uuid_to_lock_key`), so the lock is granular
/// per peer: different peers' claim ticks never serialize against each other.
const SYNC_TASK_CLAIM_LOCK_CLASS: i32 = 0x5317;

/// Default TTL for a sync-task claim (`sync_tasks.claim_expires_at`).
///
/// A claim proves one replica owns a task's side effects. If the owner dies
/// mid-transfer, the task stays invisible to other replicas until the claim
/// expires, so the TTL bounds crash-recovery latency. Chunked transfers
/// extend the claim after every uploaded chunk, so the TTL only has to cover
/// the longest single chunk (50 MB default) plus the request timeout, not the
/// whole artifact.
///
/// Override with `SYNC_TASK_CLAIM_TTL_SECS` (positive integer).
const DEFAULT_SYNC_TASK_CLAIM_TTL_SECS: u64 = 1800;

/// Read the configured sync-task claim TTL from `SYNC_TASK_CLAIM_TTL_SECS`,
/// falling back to [`DEFAULT_SYNC_TASK_CLAIM_TTL_SECS`]. Non-positive values
/// are rejected so claims can never be born expired.
pub(crate) fn sync_task_claim_ttl_secs() -> u64 {
    std::env::var("SYNC_TASK_CLAIM_TTL_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_SYNC_TASK_CLAIM_TTL_SECS)
}

/// Check whether the current tick should trigger a stale peer detection run.
///
/// Returns `true` every `interval_ticks` ticks (e.g. every 6th tick = 60s
/// when each tick is 10s).
pub(crate) fn should_run_stale_check(tick_count: u64, interval_ticks: u64) -> bool {
    interval_ticks > 0 && tick_count.is_multiple_of(interval_ticks)
}

/// What one sync-worker tick does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PeerTickPlan {
    pub heartbeat: bool,
    pub stale_check: bool,
    /// Dispatch pending peer transfers (push / mirror sync tasks).
    pub dispatch: bool,
    /// Run the scheduled `mirror` passes that are due (#5342).
    pub mirror_schedule: bool,
}

impl PeerTickPlan {
    /// The pass a finished transfer asks for between two ticks: hand the freed
    /// slot to the next task, if the last tick was allowed to dispatch.
    pub(crate) fn for_freed_slot(dispatch: bool) -> Self {
        Self {
            heartbeat: false,
            stale_check: false,
            dispatch,
            mirror_schedule: false,
        }
    }

    /// `heartbeat_interval_ticks` is `None` when probes are disabled. While
    /// scheduled upstream jobs are paused (#5288) no transfer is dispatched:
    /// pending tasks stay queued and resume on the first tick after the
    /// switch is turned off. Heartbeat probes and stale-peer detection are
    /// liveness, unaffected (`PEER_HEARTBEAT_ENABLED=false` stops probes).
    /// The scheduled `mirror` passes (#5342) are peer replication too: they
    /// do not run while paused, so a due schedule neither queues work nor
    /// advances `last_replicated_at`, and fires on the first check after the
    /// switch is turned off.
    pub(crate) fn for_tick(
        tick_count: u64,
        heartbeat_interval_ticks: Option<u64>,
        stale_interval_ticks: u64,
        upstream_jobs_paused: bool,
    ) -> Self {
        Self {
            heartbeat: heartbeat_interval_ticks
                .is_some_and(|every| should_run_peer_heartbeat_probe(tick_count, every)),
            stale_check: should_run_stale_check(tick_count, stale_interval_ticks),
            dispatch: !upstream_jobs_paused,
            mirror_schedule: !upstream_jobs_paused && should_run_mirror_schedule(tick_count),
        }
    }
}

/// How long a dispatch between ticks waits after a transfer finished, so
/// transfers that finish together share one claim query.
const FREED_SLOT_DEBOUNCE: Duration = Duration::from_millis(500);

/// Ticks between checks of the `mirror` replication schedules (#5342): one
/// minute, the resolution of a 5-field cron expression.
const MIRROR_SCHEDULE_INTERVAL_TICKS: u64 = 6;

/// Whether this tick checks the `mirror` schedules: the first tick after
/// startup and every [`MIRROR_SCHEDULE_INTERVAL_TICKS`] after that.
pub(crate) fn should_run_mirror_schedule(tick_count: u64) -> bool {
    tick_count == 1 || (tick_count > 0 && tick_count.is_multiple_of(MIRROR_SCHEDULE_INTERVAL_TICKS))
}

/// The scheduled `mirror` step of one worker tick (#5342): when the plan says
/// so, queue a whole-repository pass for every `mirror` subscription whose
/// `replication_schedule` is due at `now`. Returns `None` when the step did
/// not run (not a schedule tick, or upstream jobs paused).
pub(crate) async fn run_mirror_schedule(
    db: &StorePool,
    plan: PeerTickPlan,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<crate::services::peer_instance_service::MirrorPassSummary> {
    if !plan.mirror_schedule {
        return None;
    }
    let service = crate::services::peer_instance_service::PeerInstanceService::new(db.clone());
    match service.run_due_mirror_passes(now).await {
        Ok(summary) => {
            if summary.passes > 0 || summary.failed > 0 {
                tracing::info!(
                    passes = summary.passes,
                    tasks_queued = summary.tasks_queued,
                    failed = summary.failed,
                    "Scheduled mirror replication"
                );
            }
            Some(summary)
        }
        Err(e) => {
            tracing::error!("Scheduled mirror replication failed: {e}");
            None
        }
    }
}

/// Check whether the current tick should trigger an active peer heartbeat probe.
pub(crate) fn should_run_peer_heartbeat_probe(tick_count: u64, interval_ticks: u64) -> bool {
    tick_count > 0
        && interval_ticks > 0
        && (tick_count == 1 || tick_count.is_multiple_of(interval_ticks))
}

/// Compute the effective stale check period in seconds.
///
/// Useful for operators to understand the actual detection delay.
#[allow(dead_code)]
pub(crate) fn stale_check_period_secs() -> u64 {
    TICK_INTERVAL_SECS * STALE_CHECK_INTERVAL_TICKS
}

/// Build a log message for a stale peer detection result.
///
/// Returns `Some(message)` when peers were marked offline, `None` when
/// no peers were stale.
pub(crate) fn format_stale_detection_log(
    marked_count: u64,
    threshold_minutes: i32,
) -> Option<String> {
    if marked_count > 0 {
        Some(format!(
            "Marked {} stale peer(s) as offline (no heartbeat for {}+ minutes)",
            marked_count, threshold_minutes
        ))
    } else {
        None
    }
}

/// Spawn the background sync worker.
///
/// The worker runs in an infinite loop on a 10-second interval, picking up
/// pending sync tasks and dispatching transfers to remote peers.  Every 60
/// seconds it also checks for stale peers and marks them offline.
pub async fn spawn_sync_worker(db: StorePool, storage_registry: Arc<StorageRegistry>) {
    tokio::spawn(async move {
        // Small startup delay so the server can finish initializing.
        tokio::time::sleep(Duration::from_secs(5)).await;
        let mut tick = interval(Duration::from_secs(TICK_INTERVAL_SECS));
        let connect_timeout = peer_connect_timeout_secs();
        let client = crate::services::http_client::base_client_builder()
            .timeout(Duration::from_secs(300))
            // Bound the connect phase so an unreachable peer in a fan-out
            // fails fast instead of holding a transfer slot for the full
            // request timeout.
            .connect_timeout(Duration::from_secs(connect_timeout))
            .build()
            .expect("Failed to build HTTP client for sync worker");

        let mut tick_count: u64 = 0;
        let stale_interval_ticks = stale_check_interval_ticks();
        let stale_threshold_min = effective_stale_threshold_minutes(&db).await;
        let peer_heartbeat_enabled = env_bool("PEER_HEARTBEAT_ENABLED", true);
        let peer_heartbeat_interval_secs = env_u64_min(
            "PEER_HEARTBEAT_INTERVAL_SECS",
            PEER_HEARTBEAT_INTERVAL_SECS,
            TICK_INTERVAL_SECS,
        );
        let peer_heartbeat_interval_ticks =
            interval_ticks_for_secs(peer_heartbeat_interval_secs, TICK_INTERVAL_SECS);
        let peer_heartbeat_timeout_secs = env_u64_min(
            "PEER_HEARTBEAT_TIMEOUT_SECS",
            PEER_HEARTBEAT_TIMEOUT_SECS,
            1,
        );
        let retry_policy = SyncRetryPolicy::from_env();
        tracing::info!(
            "Sync worker started: stale-check every {}s, threshold {}m, failover deadline ~{}s",
            stale_interval_ticks * TICK_INTERVAL_SECS,
            stale_threshold_min,
            failover_detection_deadline_secs(
                stale_interval_ticks,
                stale_threshold_min,
                TICK_INTERVAL_SECS,
            )
        );
        tracing::info!(
            "Peer heartbeat probes are {} (interval={}s, timeout={}s)",
            if peer_heartbeat_enabled {
                "enabled"
            } else {
                "disabled"
            },
            peer_heartbeat_interval_secs,
            peer_heartbeat_timeout_secs,
        );
        tracing::info!(
            "Sync task retry policy: max_retries={}, backoff_base={}s, backoff_max={}s",
            retry_policy.max_retries,
            retry_policy.backoff_base_secs,
            retry_policy.backoff_max_secs,
        );

        let mut pause = UpstreamPauseGate::new(upstream_pause::PEER_SYNC_JOB);
        // Signalled by every finished transfer. Dispatching only on the tick
        // would hold a peer to one batch per ten seconds, however small the
        // artifacts are.
        let slot_freed = Arc::new(Notify::new());
        let mut may_dispatch = false;

        loop {
            let on_tick = tokio::select! {
                biased;
                _ = tick.tick() => true,
                _ = slot_freed.notified() => false,
            };
            let plan = if on_tick {
                tick_count += 1;
                let plan = PeerTickPlan::for_tick(
                    tick_count,
                    peer_heartbeat_enabled.then_some(peer_heartbeat_interval_ticks),
                    stale_interval_ticks,
                    pause.skip_tick(&db).await,
                );
                may_dispatch = plan.dispatch;
                plan
            } else {
                tokio::time::sleep(FREED_SLOT_DEBOUNCE).await;
                PeerTickPlan::for_freed_slot(may_dispatch)
            };

            if plan.heartbeat {
                run_peer_heartbeat_probes(
                    &db,
                    &client,
                    Duration::from_secs(peer_heartbeat_timeout_secs),
                )
                .await;
            }

            // Periodically check for stale peers and mark them offline.
            if plan.stale_check {
                // Re-read each check, so an admin change applies without a
                // restart (#5652).
                let threshold = effective_stale_threshold_minutes(&db).await;
                run_stale_peer_detection(&db, threshold).await;
                match sweep_orphaned_sync_tasks(&db).await {
                    Ok(0) => {}
                    Ok(n) => tracing::debug!("Swept {n} sync task(s) of removed artifacts"),
                    Err(e) => tracing::warn!("{e}"),
                }
                publish_sync_backlog(&db).await;
            }

            // Queue due `mirror` passes before dispatch so their tasks go
            // out on this same tick (#5342).
            if !db.under_pressure() {
                run_mirror_schedule(&db, plan, Utc::now()).await;
            }

            // A slot can be freed between ticks, after a registry freeze.
            // The tick path already consulted the upstream pause gate.
            if plan.dispatch
                && !db.under_pressure()
                && (on_tick || !db.registry_read_only().await.unwrap_or(true))
            {
                if let Err(e) = process_pending_tasks(
                    &db,
                    &client,
                    storage_registry.clone(),
                    retry_policy,
                    &slot_freed,
                    on_tick,
                )
                .await
                {
                    tracing::error!("Sync worker error: {e}");
                }
            }
        }
    });
}

/// Export each peer's backlog as `ak_peer_sync_tasks{peer, status}`. `failed`
/// counts the tasks that are out of retries: nothing sends those again until
/// their artifact changes or a whole-repository pass runs. Best-effort.
async fn publish_sync_backlog(db: &StorePool) {
    let rows: Vec<(String, i64, i64, i64)> = match arsenal_store::query_as(
        r#"
        SELECT p.name,
               COUNT(CASE WHEN st.status = 'pending' THEN 1 END)::BIGINT,
               COUNT(CASE WHEN st.status = 'in_progress' THEN 1 END)::BIGINT,
               COUNT(CASE WHEN st.status = 'failed'
                           AND st.retry_count >= st.max_retries THEN 1 END)::BIGINT
        FROM peer_instances p
        LEFT JOIN sync_tasks st
          ON st.peer_instance_id = p.id
         AND st.status IN ('pending', 'in_progress', 'failed')
        WHERE p.is_local = false
        GROUP BY p.name
        "#,
    )
    .fetch_all(db)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!("Failed to read the peer sync backlog: {e}");
            return;
        }
    };
    for (peer, pending, in_progress, failed) in rows {
        for (status, count) in [
            ("pending", pending),
            ("in_progress", in_progress),
            ("failed", failed),
        ] {
            metrics::gauge!("ak_peer_sync_tasks", "peer" => peer.clone(), "status" => status)
                .set(count as f64);
        }
    }
}

/// Rows one [`sweep_orphaned_sync_tasks`] pass removes at most.
const ORPHAN_SWEEP_BATCH: i64 = 1000;

/// Remove sync tasks whose artifact row is gone and that have nothing left to
/// deliver (#5624). `artifact_id` is `ON DELETE SET NULL` so a delete task
/// outlives a purged artifact; the cascade used to remove the push tasks with
/// it, and this does now: a push of a removed artifact is never claimed, and a
/// delete that finished, was cancelled or carries no peer address is done.
/// Bounded per pass; the rest go on the next stale-check tick.
async fn sweep_orphaned_sync_tasks(db: &StorePool) -> Result<u64, String> {
    arsenal_store::query(
        r#"
        DELETE FROM sync_tasks
        WHERE id IN (
            SELECT id
            FROM sync_tasks
            WHERE artifact_id IS NULL
              AND (
                  task_type <> 'delete'
                  OR status IN ('completed', 'cancelled')
                  OR target_path IS NULL
                  OR target_repository_key IS NULL
              )
            LIMIT $1
        )
        "#,
    )
    .bind(ORPHAN_SWEEP_BATCH)
    .execute(db)
    .await
    .map(|r| r.rows_affected())
    .map_err(|e| format!("Failed to sweep orphaned sync tasks: {e}"))
}

/// Detect peers that have not sent a heartbeat within the threshold and
/// mark them offline.
async fn run_stale_peer_detection(db: &StorePool, threshold_minutes: i32) {
    let peer_service = crate::services::peer_instance_service::PeerInstanceService::new(db.clone());
    match peer_service.mark_stale_offline(threshold_minutes).await {
        Ok(count) => {
            if let Some(msg) = format_stale_detection_log(count, threshold_minutes) {
                tracing::info!("{}", msg);
            }
        }
        Err(e) => {
            tracing::error!("Failed to run stale peer detection: {e}");
        }
    }
}

async fn run_peer_heartbeat_probes(
    db: &StorePool,
    client: &reqwest::Client,
    request_timeout: Duration,
) {
    let peers: Vec<PeerHeartbeatRow> = match arsenal_store::query_as(
        r#"
        SELECT id, name, endpoint_url, api_key
        FROM peer_instances
        WHERE is_local = false
        "#,
    )
    .fetch_all(db)
    .await
    {
        Ok(peers) => peers,
        Err(e) => {
            tracing::warn!("Failed to load peers for heartbeat probe: {e}");
            return;
        }
    };

    for peer in peers {
        match probe_peer(client, &peer, request_timeout).await {
            Ok(()) => {
                if let Err(e) = mark_peer_online(db, peer.id).await {
                    tracing::warn!(
                        "Peer heartbeat probe succeeded for '{}', but status update failed: {e}",
                        peer.name
                    );
                }
            }
            Err(e) => {
                tracing::warn!("Peer heartbeat probe failed for '{}': {e}", peer.name);
                if let Err(update_err) = mark_peer_probe_failed(db, peer.id).await {
                    tracing::warn!(
                        "Failed to record heartbeat probe failure for '{}': {update_err}",
                        peer.name
                    );
                }
            }
        }
    }
}

async fn probe_peer(
    client: &reqwest::Client,
    peer: &PeerHeartbeatRow,
    request_timeout: Duration,
) -> Result<(), String> {
    let url = format!("{}/api/v1/peers", peer.endpoint_url.trim_end_matches('/'));
    let response = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", peer.api_key))
        .timeout(request_timeout)
        .send()
        .await
        .map_err(|e| format!("request to {url} failed: {e}"))?;

    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!(
            "request to {url} returned HTTP {}",
            response.status()
        ))
    }
}

async fn mark_peer_online(db: &StorePool, peer_id: Uuid) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        r#"
        UPDATE peer_instances
        SET status = 'online',
            last_heartbeat_at = NOW(),
            consecutive_failures = 0,
            updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(peer_id)
    .execute(db)
    .await?;

    Ok(())
}

async fn mark_peer_probe_failed(db: &StorePool, peer_id: Uuid) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        r#"
        UPDATE peer_instances
        SET consecutive_failures = CASE
                WHEN consecutive_failures < 2147483647 THEN consecutive_failures + 1
                ELSE consecutive_failures
            END,
            updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(peer_id)
    .execute(db)
    .await?;

    demote_failing_peer(db, peer_id, peer_degraded_failure_threshold()).await?;
    Ok(())
}

fn env_bool(key: &str, default: bool) -> bool {
    match std::env::var(key) {
        Ok(value) => match value.to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => true,
            "0" | "false" | "no" | "off" => false,
            _ => default,
        },
        Err(_) => default,
    }
}

fn env_u64_min(key: &str, default: u64, min: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(default)
        .max(min)
}

fn env_i32_min(key: &str, default: i32, min: i32) -> i32 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .unwrap_or(default)
        .max(min)
}

#[derive(Debug, Clone, Copy)]
struct SyncRetryPolicy {
    max_retries: i32,
    backoff_base_secs: u64,
    backoff_max_secs: u64,
}

impl SyncRetryPolicy {
    fn from_env() -> Self {
        let backoff_max_secs = env_u64_min(
            "SYNC_TASK_RETRY_BACKOFF_MAX_SECS",
            DEFAULT_SYNC_TASK_RETRY_BACKOFF_MAX_SECS,
            1,
        );
        let backoff_base_secs =
            env_u64_min("SYNC_TASK_RETRY_BACKOFF_BASE_SECS", backoff_max_secs, 1);
        let max_retries = env_i32_min("SYNC_TASK_MAX_RETRIES", DEFAULT_MAX_RETRIES, 1);

        Self {
            max_retries,
            backoff_base_secs,
            backoff_max_secs,
        }
    }

    fn calculate_backoff(self, consecutive_failures: i32) -> Duration {
        calculate_configured_backoff(
            consecutive_failures,
            self.backoff_base_secs,
            self.backoff_max_secs,
        )
    }
}

fn interval_ticks_for_secs(interval_secs: u64, tick_secs: u64) -> u64 {
    interval_secs.div_ceil(tick_secs).max(1)
}

// ── Internal row types ──────────────────────────────────────────────────────

/// Lightweight projection of `peer_instances` used by the worker.
#[derive(Debug, arsenal_store::FromRow)]
struct PeerRow {
    id: Uuid,
    name: String,
    endpoint_url: String,
    api_key: String,
    sync_window_start: Option<NaiveTime>,
    sync_window_end: Option<NaiveTime>,
    sync_window_timezone: Option<String>,
    concurrent_transfers_limit: Option<i32>,
    active_transfers: i32,
    max_bandwidth_bps: Option<i64>,
}

/// Lightweight projection used by active peer heartbeat probes.
#[derive(Debug, arsenal_store::FromRow)]
struct PeerHeartbeatRow {
    id: Uuid,
    name: String,
    endpoint_url: String,
    api_key: String,
}

/// Lightweight projection of a pending sync task joined with the artifact.
#[derive(Debug, Clone, arsenal_store::FromRow)]
#[allow(dead_code)]
struct TaskRow {
    id: Uuid,
    peer_instance_id: Uuid,
    /// `None` for a delete whose artifact row is gone (#5624).
    artifact_id: Option<Uuid>,
    priority: i32,
    storage_key: String,
    artifact_size: i64,
    artifact_name: String,
    artifact_version: Option<String>,
    artifact_path: String,
    artifact_metadata_format: Option<String>,
    artifact_metadata: Option<serde_json::Value>,
    artifact_metadata_properties: Option<serde_json::Value>,
    package_description: Option<String>,
    package_metadata: Option<serde_json::Value>,
    repository_key: String,
    /// `None` only for a delete whose artifact row is gone and that carries no
    /// repository id (#5624).
    repository_id: Option<Uuid>,
    repository_storage_backend: String,
    repository_storage_path: String,
    content_type: String,
    checksum_sha256: String,
    task_type: String,
    replication_filter: Option<serde_json::Value>,
    retry_count: i32,
    max_retries: i32,
}

// ── Cluster-wide task claims (RowClaimedQueue) ──────────────────────────────

/// Atomically claim up to `available_slots` due pending tasks for one peer.
///
/// This is the reference `RowClaimedQueue` implementation described in
/// [`crate::services::cluster_work`]: candidates are selected with
/// `FOR UPDATE SKIP LOCKED` and flipped `pending -> in_progress` with a fresh
/// `claim_token` in the same statement, so two replicas ticking concurrently
/// drain disjoint rows instead of double-executing the same peer push/delete.
///
/// The effective batch size is additionally capped, inside the statement, by
/// `concurrent_limit` minus the number of live (unexpired) `in_progress`
/// claims for the peer. That derives per-peer concurrency from claimed rows
/// rather than trusting the racy `peer_instances.active_transfers` counter
/// alone, which each replica reads before the others increment it. To make that
/// cap hold even when two replicas' claim statements overlap exactly (where the
/// in-statement count alone is racy under READ COMMITTED), the whole claim runs
/// under a per-peer transaction-scoped advisory lock (see the body).
async fn claim_pending_sync_tasks(
    db: &StorePool,
    peer_id: Uuid,
    available_slots: i64,
    concurrent_limit: i64,
    max_retries: i32,
    claimed_by: &str,
    claim_ttl_secs: f64,
) -> Result<Vec<Claimed<TaskRow>>, String> {
    use crate::services::scan_result_service::fold_uuid_to_lock_key;
    use arsenal_store::{FromRow, Row};

    // Serialize the *claim step* per peer with a transaction-scoped advisory
    // lock. The in-statement live-claim count below caps a single claimer, but
    // under READ COMMITTED it is racy across replicas: two claim statements that
    // truly overlap each read a live count that excludes the other's not-yet-
    // committed claim, so each grabs up to `concurrent_limit` rows on disjoint
    // (SKIP LOCKED) candidates — collectively oversubscribing the peer by
    // replica count. Holding a per-peer lock across the claim forces the second
    // claimer to observe the first's committed claims before counting, making
    // the cap hard. The lock is released on commit/rollback; different peers use
    // different keys and never block one another.
    let mut tx = db
        .begin()
        .await
        .map_err(|e| format!("Failed to open claim transaction for peer {peer_id}: {e}"))?;
    arsenal_store::query("SELECT registry_tx_lease($1, $2)")
        .bind(fold_uuid_to_lock_key(peer_id))
        .bind(SYNC_TASK_CLAIM_LOCK_CLASS)
        .execute(&mut *tx)
        .await
        .map_err(|e| format!("Failed to take claim lock for peer {peer_id}: {e}"))?;

    // #5624/#5699: a delete whose artifact row is gone (purged, or its
    // repository deleted) is addressed by the repository key and path it
    // carries, and it is never superseded by a push of a later artifact at
    // that path: the peer still holds the removed bytes there and refuses a
    // push onto a live path with `409` (immutable), so the push cannot replace
    // them. The push waits for the delete instead (the candidate filter
    // below), and the peer ends with the new artifact.
    let rows = arsenal_store::query(
        r#"
        WITH candidate AS (
            SELECT st.id
            FROM sync_tasks st
            LEFT JOIN artifacts a ON a.id = st.artifact_id
            LEFT JOIN repositories ar ON ar.id = a.repository_id
            WHERE st.peer_instance_id = $1
              AND st.status = 'pending'
              AND (st.claim_expires_at IS NULL OR st.claim_expires_at <= NOW())
              AND (
                  (st.task_type = 'delete' AND (
                      a.id IS NOT NULL
                      OR (st.target_repository_key IS NOT NULL AND st.target_path IS NOT NULL)
                  ))
                  OR (st.task_type <> 'delete' AND a.is_deleted = false)
              )
              AND (
                  st.task_type = 'delete'
                  OR NOT EXISTS (
                      SELECT 1
                      FROM sync_tasks d
                      WHERE d.peer_instance_id = st.peer_instance_id
                        AND d.artifact_id = st.artifact_id
                        AND d.task_type = 'delete'
                        AND (
                            d.status IN ('pending', 'in_progress')
                            OR (d.status = 'failed' AND d.retry_count < GREATEST(d.max_retries, $4))
                        )
                  )
              )
              -- A push waits for an undelivered delete of another artifact
              -- that held its path (trashed, or purged so its row is gone), so
              -- the peer applies them in order: the delete frees the path, and
              -- the push lands instead of meeting the old copy's 409 (#5699).
              AND (
                  st.task_type = 'delete'
                  OR NOT EXISTS (
                      SELECT 1
                      FROM sync_tasks d
                      WHERE d.peer_instance_id = st.peer_instance_id
                        AND d.artifact_id IS DISTINCT FROM st.artifact_id
                        AND d.task_type = 'delete'
                        AND d.target_repository_key = ar.key
                        AND d.target_path = a.path
                        AND (
                            d.status IN ('pending', 'in_progress')
                            OR (d.status = 'failed' AND d.retry_count < GREATEST(d.max_retries, $4))
                        )
                  )
              )
            ORDER BY st.priority DESC, st.created_at ASC
            LIMIT LEAST(
                $2,
                GREATEST(
                    $3 - (
                        SELECT COUNT(*)
                        FROM sync_tasks
                        WHERE peer_instance_id = $1
                          AND status = 'in_progress'
                          AND claim_token IS NOT NULL
                          AND claim_expires_at > NOW()
                    ),
                    0
                )
            )
            FOR UPDATE OF st SKIP LOCKED
        ),
        claimed AS (
            UPDATE sync_tasks st
            SET status = 'in_progress',
                started_at = NOW(),
                claimed_by = $5,
                claim_token = gen_random_uuid(),
                claim_expires_at = NOW() + make_interval(secs => $6)
            FROM candidate
            WHERE st.id = candidate.id
            RETURNING st.*
        )
        SELECT
            c.id,
            c.peer_instance_id,
            c.artifact_id,
            c.priority,
            -- #5624: a delete whose artifact row is gone is addressed by the
            -- repository key and path it carries; nothing else is read.
            COALESCE(a.storage_key, '') AS storage_key,
            COALESCE(a.size_bytes, 0) AS artifact_size,
            COALESCE(a.name, '') AS artifact_name,
            a.version AS artifact_version,
            COALESCE(c.target_path, a.path) AS artifact_path,
            am.format AS artifact_metadata_format,
            am.metadata AS artifact_metadata,
            -- #4424: a pacman file list lives in pacman_file_lists; the
            -- payload carries it inside the document, where a peer of any
            -- version finds it (a current one moves it back out).
            fl.files AS pacman_files,
            am.properties AS artifact_metadata_properties,
            CASE
                WHEN p.version = a.version THEN p.description
                ELSE NULL
            END AS package_description,
            CASE
                WHEN p.version = a.version THEN p.metadata
                ELSE NULL
            END AS package_metadata,
            COALESCE(c.target_repository_key, r.key) AS repository_key,
            COALESCE(r.id, c.target_repository_id) AS repository_id,
            COALESCE(r.storage_backend, '') AS repository_storage_backend,
            COALESCE(r.storage_path, '') AS repository_storage_path,
            COALESCE(a.content_type, '') AS content_type,
            COALESCE(a.checksum_sha256, '') AS checksum_sha256,
            c.task_type,
            prs.replication_filter,
            c.retry_count,
            GREATEST(c.max_retries, $4)::INT AS max_retries,
            c.claim_token,
            c.claimed_by,
            c.claim_expires_at
        FROM claimed c
        LEFT JOIN artifacts a ON a.id = c.artifact_id
        LEFT JOIN repositories r ON r.id = a.repository_id
        LEFT JOIN artifact_metadata am ON am.artifact_id = a.id
        LEFT JOIN pacman_file_lists fl ON fl.artifact_id = a.id
        LEFT JOIN packages p
            ON p.repository_id = r.id
           AND p.name = a.name
        LEFT JOIN peer_repo_subscriptions prs
            ON prs.peer_instance_id = c.peer_instance_id
           AND prs.repository_id = r.id
        ORDER BY c.priority DESC, c.created_at ASC
        "#,
    )
    .bind(peer_id)
    .bind(available_slots)
    .bind(concurrent_limit)
    .bind(max_retries)
    .bind(claimed_by)
    .bind(claim_ttl_secs)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| format!("Failed to claim tasks for peer {peer_id}: {e}"))?;

    tx.commit()
        .await
        .map_err(|e| format!("Failed to commit claim for peer {peer_id}: {e}"))?;

    rows.into_iter()
        .map(|row| {
            let mut task =
                TaskRow::from_row(&row).map_err(|e| format!("Failed to decode task row: {e}"))?;
            let pacman_files: Option<Vec<String>> = row
                .try_get("pacman_files")
                .map_err(|e| format!("Failed to decode pacman_files: {e}"))?;
            if let (Some("pacman"), Some(files), Some(serde_json::Value::Object(metadata))) = (
                task.artifact_metadata_format.as_deref(),
                pacman_files,
                task.artifact_metadata.as_mut(),
            ) {
                metadata.insert("files".to_string(), files.into());
            }
            let claim_token: Uuid = row
                .try_get("claim_token")
                .map_err(|e| format!("Failed to decode claim_token: {e}"))?;
            let claimed_by: String = row
                .try_get("claimed_by")
                .map_err(|e| format!("Failed to decode claimed_by: {e}"))?;
            let claim_expires_at: chrono::DateTime<Utc> = row
                .try_get("claim_expires_at")
                .map_err(|e| format!("Failed to decode claim_expires_at: {e}"))?;
            Ok(Claimed::from_claim_row(
                task,
                claim_token,
                claimed_by,
                claim_expires_at,
            ))
        })
        .collect()
}

/// Reset expired `in_progress` claims to `pending` so tasks abandoned by a
/// crashed replica become retryable, and walk back the per-peer
/// `active_transfers` counter the dead owner never decremented.
///
/// The counter compensation is best-effort bookkeeping (an owner that died
/// between claiming and incrementing walks the counter toward zero, which the
/// `GREATEST(..., 0)` clamp absorbs); correctness against double execution
/// rests on the claim token, not the counter.
async fn recover_expired_sync_task_claims(db: &StorePool) -> Result<u64, String> {
    let result = arsenal_store::query(
        r#"
        WITH recovered AS (
            UPDATE sync_tasks
            SET status = 'pending',
                started_at = NULL,
                claimed_by = NULL,
                claim_token = NULL,
                claim_expires_at = NULL
            WHERE status = 'in_progress'
              AND (
                  claim_token IS NULL
                  OR claimed_by IS NULL
                  OR claim_expires_at IS NULL
                  OR claim_expires_at <= NOW()
              )
            RETURNING peer_instance_id
        ),
        counts AS (
            SELECT peer_instance_id, COUNT(*)::INT AS n
            FROM recovered
            GROUP BY peer_instance_id
        )
        UPDATE peer_instances p
        SET active_transfers = GREATEST(p.active_transfers - counts.n, 0),
            updated_at = NOW()
        FROM counts
        WHERE p.id = counts.peer_instance_id
        RETURNING (SELECT n FROM counts WHERE peer_instance_id = peer_instances.id)
        "#,
    )
    .fetch_all(db)
    .await
    .map_err(|e| format!("Failed to recover expired sync task claims: {e}"))?;

    use arsenal_store::Row;
    let recovered: i64 = result
        .iter()
        .map(|row| row.try_get::<i32, _>("n").unwrap_or(0) as i64)
        .sum();
    Ok(recovered.max(0) as u64)
}

/// Extend the caller's claim on a task. Chunked transfers call this after
/// every uploaded chunk so a healthy long transfer keeps its lease while a
/// crashed one lapses within one TTL. Best-effort: a lost claim surfaces at
/// the token-guarded finalize, not here.
async fn extend_sync_task_claim(db: &StorePool, task: &Claimed<TaskRow>, claim_ttl_secs: f64) {
    let _ = arsenal_store::query(
        r#"
        UPDATE sync_tasks
        SET claim_expires_at = NOW() + make_interval(secs => $2)
        WHERE id = $1
          AND status = 'in_progress'
          AND claim_token = $3
        "#,
    )
    .bind(task.id)
    .bind(claim_ttl_secs)
    .bind(task.claim_token())
    .execute(db)
    .await;
}

// ── Core logic ──────────────────────────────────────────────────────────────

// Reserve capacity before claiming a row. A claimed task must be able to
// start immediately, otherwise its lease may expire while it waits on us.
fn transfer_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: std::sync::LazyLock<tokio::sync::Semaphore> = std::sync::LazyLock::new(|| {
        let limit = std::env::var("ARSENAL_PEER_TRANSFER_CONCURRENCY")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|n| (1..=128).contains(n))
            .unwrap_or(4);
        tokio::sync::Semaphore::new(limit)
    });
    &SLOTS
}

/// Process all eligible peers and their pending sync tasks.
///
/// `on_tick` is false for the passes a finished transfer triggers (it signals
/// `slot_freed`). Those only claim new work: recovering lapsed claims and
/// retrying failed tasks wait for the tick, which also spaces the retries.
async fn process_pending_tasks(
    db: &StorePool,
    client: &reqwest::Client,
    storage_registry: Arc<StorageRegistry>,
    retry_policy: SyncRetryPolicy,
    slot_freed: &Arc<Notify>,
    on_tick: bool,
) -> Result<(), String> {
    if on_tick {
        recover_and_retry_tasks(db, retry_policy).await?;
    }

    // Fetch non-local peers that are online or syncing and not in backoff.
    let mut peers: Vec<PeerRow> = arsenal_store::query_as(
        r#"
        SELECT
            id, name, endpoint_url, api_key,
            sync_window_start, sync_window_end, sync_window_timezone,
            concurrent_transfers_limit, active_transfers, max_bandwidth_bps
        FROM peer_instances
        WHERE is_local = false
          AND status IN ('online', 'syncing')
          AND (backoff_until IS NULL OR backoff_until <= NOW())
        "#,
    )
    .fetch_all(db)
    .await
    .map_err(|e| format!("Failed to fetch peers: {e}"))?;

    if peers.is_empty() {
        return Ok(());
    }

    // Round-robin the first opportunity so one busy site cannot take all
    // newly freed slots when the per-process budget is below the peer count.
    static FIRST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    peers.sort_unstable_by_key(|peer| peer.id);
    let offset = FIRST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % peers.len();
    peers.rotate_left(offset);
    let now = Utc::now();

    for peer in &peers {
        pacer_for(peer.id).set_limit(peer.max_bandwidth_bps);

        // ── Sync window check ───────────────────────────────────────────
        if let (Some(start), Some(end)) = (peer.sync_window_start, peer.sync_window_end) {
            let tz_name = peer.sync_window_timezone.as_deref().unwrap_or("UTC");
            let utc_offset_secs = parse_utc_offset_secs(tz_name);
            let peer_now_secs =
                (now.num_seconds_from_midnight() as i64 + utc_offset_secs).rem_euclid(86400);
            let peer_time = NaiveTime::from_num_seconds_from_midnight_opt(peer_now_secs as u32, 0)
                .unwrap_or(NaiveTime::from_hms_opt(0, 0, 0).unwrap());

            if !is_within_sync_window(start, end, peer_time) {
                tracing::debug!(
                    "Peer '{}' outside sync window ({} - {}), skipping",
                    peer.name,
                    start,
                    end
                );
                continue;
            }
        }

        if db.under_pressure() {
            break;
        }
        // ── Concurrency check ───────────────────────────────────────────
        let available_slots =
            compute_available_slots(peer.concurrent_transfers_limit, peer.active_transfers);
        if available_slots <= 0 {
            tracing::debug!(
                "Peer '{}' at concurrency limit ({}/{}), skipping",
                peer.name,
                peer.active_transfers,
                peer.concurrent_transfers_limit.unwrap_or(5)
            );
            continue;
        }

        // ── Claim pending tasks (RowClaimedQueue) ───────────────────────
        // Claiming (not just selecting) is what stops a second replica from
        // executing the same task in this window; the in-statement live-claim
        // count additionally stops N replicas from collectively oversubscribing
        // the peer through the stale `active_transfers` snapshot above.
        let slots: Vec<_> = (0..available_slots)
            .map_while(|_| transfer_slots().try_acquire().ok())
            .collect();
        if slots.is_empty() {
            break;
        }
        let tasks = claim_pending_sync_tasks(
            db,
            peer.id,
            slots.len() as i64,
            peer.concurrent_transfers_limit.unwrap_or(5) as i64,
            retry_policy.max_retries,
            WorkerIdentity::for_process().as_str(),
            sync_task_claim_ttl_secs() as f64,
        )
        .await
        .map_err(|e| format!("Failed to claim tasks for peer '{}': {e}", peer.name))?;

        if tasks.is_empty() {
            continue;
        }

        tracing::info!(
            "Dispatching {} sync task(s) to peer '{}'",
            tasks.len(),
            peer.name
        );

        // Spawn each transfer concurrently, skipping filtered artifacts.
        for (task, slot) in tasks.into_iter().zip(slots) {
            // Build an identifier combining name + version for filter matching.
            let identifier = match &task.artifact_version {
                Some(v) if !v.is_empty() => format!("{}:{}", task.artifact_name, v),
                _ => task.artifact_name.clone(),
            };
            if !matches_replication_filter(&identifier, task.replication_filter.as_ref()) {
                tracing::debug!(
                    "Artifact '{}' filtered out by replication filter for peer '{}', marking completed",
                    identifier,
                    peer.name
                );
                let _ = arsenal_store::query(
                    "UPDATE sync_tasks \
                     SET status = 'completed', completed_at = NOW(), \
                         claimed_by = NULL, claim_token = NULL, claim_expires_at = NULL \
                     WHERE id = $1 AND status = 'in_progress' AND claim_token = $2",
                )
                .bind(task.id)
                .bind(task.claim_token())
                .execute(db)
                .await;
                continue;
            }

            // The bytes go to the peer the task names, never to a "better" one:
            // the task records that THIS peer holds the artifact.
            let peer_endpoint = peer.endpoint_url.clone();
            let peer_api_key = peer.api_key.clone();
            let slot_freed = slot_freed.clone();
            let db = db.clone();
            let client = client.clone();
            let peer_name = peer.name.clone();
            let storage_registry = storage_registry.clone();

            tokio::spawn(async move {
                if let Err(e) = execute_transfer(
                    &db,
                    &client,
                    storage_registry,
                    &task,
                    &peer_endpoint,
                    &peer_api_key,
                    retry_policy,
                )
                .await
                {
                    tracing::error!(
                        "Transfer failed for task {} to peer '{}': {e}",
                        task.id,
                        peer_name
                    );
                }
                drop(slot);
                slot_freed.notify_one();
            });
        }
    }

    Ok(())
}

/// Make tasks claimable again: those whose claim lapsed, and those that failed
/// on a peer that has since recovered.
async fn recover_and_retry_tasks(
    db: &StorePool,
    retry_policy: SyncRetryPolicy,
) -> Result<(), String> {
    // Reset in_progress tasks whose claim lapsed (owner crashed or lost its
    // DB connection mid-transfer) so they become claimable again.
    match recover_expired_sync_task_claims(db).await {
        Ok(0) => {}
        Ok(n) => tracing::info!("Recovered {} sync task(s) with expired claims", n),
        Err(e) => tracing::warn!("{e}"),
    }

    // Reset retriable failed tasks for peers that have recovered (backoff expired).
    // This runs once per tick for all recovered peers in a single query.
    let retried = arsenal_store::query(
        r#"
        UPDATE sync_tasks
        SET status = 'pending', error_message = NULL, started_at = NULL, completed_at = NULL,
            claimed_by = NULL, claim_token = NULL, claim_expires_at = NULL
        WHERE status = 'failed'
          AND retry_count < GREATEST(max_retries, $1)
          AND (
              EXISTS (
                  SELECT 1
                  FROM artifacts a
                  WHERE a.id = sync_tasks.artifact_id
                    AND (sync_tasks.task_type = 'delete' OR a.is_deleted = false)
              )
              -- #5624: a delete that outlived its artifact row.
              OR (
                  sync_tasks.task_type = 'delete'
                  AND sync_tasks.artifact_id IS NULL
                  AND sync_tasks.target_path IS NOT NULL
              )
          )
          AND peer_instance_id = ANY(
              SELECT id FROM peer_instances
              WHERE is_local = false
                AND status IN ('online', 'syncing')
                AND (backoff_until IS NULL OR backoff_until <= NOW())
          )
        "#,
    )
    .bind(retry_policy.max_retries)
    .execute(db)
    .await
    .map_err(|e| format!("Failed to reset retriable tasks: {e}"))?;

    if retried.rows_affected() > 0 {
        tracing::info!(
            "Reset {} failed sync task(s) for retry after peer recovery",
            retried.rows_affected()
        );
    }

    Ok(())
}

/// Execute a single claimed sync task (push or delete) to a remote peer.
///
/// Takes [`Claimed<TaskRow>`], not a bare row: the caller must have won the
/// atomic claim (which already flipped the task `in_progress`), and every
/// finalizer below re-asserts the claim token before writing.
async fn execute_transfer(
    db: &StorePool,
    client: &reqwest::Client,
    storage_registry: Arc<StorageRegistry>,
    task: &Claimed<TaskRow>,
    peer_endpoint: &str,
    peer_api_key: &str,
    retry_policy: SyncRetryPolicy,
) -> Result<(), String> {
    // 1. Increment active_transfers (the claim already marked the task
    //    in_progress and stamped the claim columns).
    arsenal_store::query(
        r#"
        UPDATE peer_instances
        SET active_transfers = active_transfers + 1, updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(task.peer_instance_id)
    .execute(db)
    .await
    .map_err(|e| format!("Failed to increment active_transfers: {e}"))?;

    if task.task_type == "delete" {
        return execute_delete(db, client, task, peer_endpoint, peer_api_key, retry_policy).await;
    }

    // #4790: an OCI/Docker manifest task cannot be replicated as a single
    // artifact PUT — the manifest's config and layer blobs live in `oci_blobs`,
    // not `artifacts`, so a peer that received only the manifest bytes would
    // serve an image whose blobs 404. Transfer the manifest together with its
    // blob closure (config + layers, and child manifests for an index) through
    // the blob-aware receive path, blobs first and the manifest last.
    if is_oci_manifest_task(task) {
        return execute_oci_transfer(
            db,
            client,
            &storage_registry,
            task,
            peer_endpoint,
            peer_api_key,
            retry_policy,
        )
        .await;
    }

    // #4916: a protobuf `_labels` row written before #4889 is an empty pointer
    // with no stored document. Rebuild it from the label map in its metadata
    // before deciding how to transfer it, otherwise the peer receives zero
    // bytes (or nothing) and the initial sync fails.
    let mut repaired_task: Option<Claimed<TaskRow>> = None;
    if let Some(repaired) = repair_legacy_protobuf_label_index(db, &storage_registry, task).await {
        repaired_task = Some(Claimed::from_claim_row(
            repaired,
            task.claim_token(),
            task.claimed_by().to_string(),
            task.claim_expires_at(),
        ));
    }
    // #4921: a protobuf commit row written before the fix carries the commit
    // digest in `checksum_sha256`, which the peer would reject as a checksum
    // mismatch. Repair it from the stored bytes and push the real sha256.
    if repaired_task.is_none() {
        if let Some(checksum) =
            repair_legacy_protobuf_commit_checksum(db, &storage_registry, task).await
        {
            repaired_task = Some(Claimed::from_claim_row(
                TaskRow {
                    checksum_sha256: checksum,
                    ..(**task).clone()
                },
                task.claim_token(),
                task.claimed_by().to_string(),
                task.claim_expires_at(),
            ));
        }
    }
    let task = repaired_task.as_ref().unwrap_or(task);

    // Push flow: decide between single-request upload and chunked transfer
    // based on the artifact size or the need to preserve metadata.
    let threshold = chunked_threshold_bytes();
    if should_use_chunked_transfer_for_task(task, threshold) {
        return execute_chunked_transfer(
            db,
            client,
            &storage_registry,
            task,
            peer_endpoint,
            peer_api_key,
            retry_policy,
        )
        .await;
    }

    // The Maven plugin-prefix document has its own PUT and storage layout.
    if !is_maven_plugin_prefix_metadata_task(task)
        && task.artifact_size > 0
        && task.checksum_sha256.len() == 64
    {
        let url = format!(
            "{}/api/v1/uploads/from-cache/{}",
            peer_endpoint.trim_end_matches('/'),
            encode_artifact_path(&task.repository_key)
        );
        let request = replication_put_headers(task, peer_api_key)
            .into_iter()
            .fold(client.post(url), |req, (k, v)| req.header(k, v))
            .header(PACKAGE_CACHE_HEADER, task.artifact_size.to_string());
        if let Ok(reply) = request.send().await {
            if reply.status() == reqwest::StatusCode::CREATED && cache_confirmed(&reply, task) {
                handle_transfer_success(db, task, 0).await;
                return Ok(());
            }
        }
    }

    // Fast path for small artifacts: read entire file and PUT it to the same
    // artifact path on the remote peer. POST /artifacts is the multipart upload
    // endpoint.

    // 2. Read the artifact bytes from local storage.
    let file_bytes = match read_artifact_from_storage(&storage_registry, task).await {
        Ok(bytes) => bytes,
        Err(e) => {
            let msg = format!("Storage read error: {e}");
            handle_transfer_failure_scoped(db, task, &msg, retry_policy, FailureScope::Source)
                .await;
            return Err(msg);
        }
    };

    let bytes_len = file_bytes.len() as i64;

    // 3. PUT the artifact to the remote peer.
    let subject = file_subject(task);
    let describes = transfer_board::describe(&subject);
    let watch = watch_sending(subject, bytes_len as u64);
    pacer_for(task.peer_instance_id)
        .admit(bytes_len as u64)
        .await;
    let url = build_transfer_url_for_task(peer_endpoint, task);

    let request = replication_put_headers(task, peer_api_key)
        .into_iter()
        .fold(client.put(&url), |req, (name, value)| {
            req.header(name, value)
        });
    let result = request
        .header(TRANSFER_HEADER, describes)
        .body(file_bytes)
        .send()
        .await;

    match result {
        Ok(response) if response.status().is_success() => {
            // 4a. Success path.
            watch.moved(bytes_len as u64);
            handle_transfer_success(db, task, bytes_len).await;
            tracing::info!(
                "Synced artifact '{}' ({} bytes) to peer (task {})",
                task.artifact_name,
                bytes_len,
                task.id
            );
            Ok(())
        }
        Ok(response) => {
            let status = response.status();
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| unreadable_response_body());
            if peer_already_holds_pushed_bytes(
                client,
                peer_endpoint,
                peer_api_key,
                task,
                status.as_u16(),
                &body,
            )
            .await
            {
                handle_transfer_success(db, task, 0).await;
                return Ok(());
            }
            let msg = format_peer_response_failure("Remote peer returned", status.as_u16(), &body);
            let scope = failure_scope_for_peer_response(status.as_u16(), &body);
            handle_transfer_failure_scoped(db, task, &msg, retry_policy, scope).await;
            Err(msg)
        }
        Err(e) => {
            let msg = format!("HTTP request failed: {e}");
            handle_transfer_failure(db, task, &msg, retry_policy).await;
            Err(msg)
        }
    }
}

/// True when a 409 "already exists and is immutable" answer to a push means
/// the push is already applied: the peer holds the artifact at this path
/// with exactly the bytes being pushed (#5627).
///
/// That is what a re-armed push looks like when a restore cancelled a queued
/// delete the peer never applied (#5505): the peer still has the artifact,
/// refuses the overwrite of its immutable version, and the push would end a
/// permanently failed task for content the peer already serves correctly.
/// The 409 does not say what the peer stores, so this asks it for the
/// artifact's metadata (`GET /api/v1/repositories/{key}/artifacts/{path}`,
/// which every peer version serves) and compares its `checksum_sha256` with
/// the pushed one. Anything else — another status or body, a lookup that
/// fails, a different digest, a task with no checksum — is not applied, and
/// the caller keeps the failure.
async fn peer_already_holds_pushed_bytes(
    client: &reqwest::Client,
    peer_endpoint: &str,
    peer_api_key: &str,
    task: &TaskRow,
    status: u16,
    body: &str,
) -> bool {
    if status != 409
        || !body
            .to_ascii_lowercase()
            .contains("already exists and is immutable")
        || task.checksum_sha256.trim().is_empty()
    {
        return false;
    }
    let url = build_transfer_url(peer_endpoint, &task.repository_key, &task.artifact_path);
    let response = match client
        .get(&url)
        .header("Authorization", format!("Bearer {}", peer_api_key))
        .header(REPLICATION_REQUEST_HEADER, REPLICATION_REQUEST_VALUE)
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => response,
        _ => return false,
    };
    let held = match response.json::<serde_json::Value>().await {
        Ok(metadata) => metadata
            .get("checksum_sha256")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        Err(_) => None,
    };
    let applied = held.is_some_and(|held| {
        held.trim()
            .eq_ignore_ascii_case(task.checksum_sha256.trim())
    });
    if applied {
        tracing::info!(
            "Peer already holds artifact '{}' with the pushed sha256; sync task {} is \
             already applied",
            task.artifact_path,
            task.id
        );
    }
    applied
}

// ---------------------------------------------------------------------------
// OCI/Docker manifest replication (#4790)
// ---------------------------------------------------------------------------

/// Prefix of every final, content-addressed OCI blob key (mirrors
/// `oci_v2::OCI_BLOB_KEY_PREFIX`).
const OCI_BLOB_KEY_PREFIX: &str = "oci-blobs/";
/// Prefix of every OCI manifest storage key (mirrors
/// `oci_v2::manifest_storage_key`).
const OCI_MANIFEST_KEY_PREFIX: &str = "oci-manifests/";

/// True when a claimed push task is an OCI/Docker manifest rather than a plain
/// artifact. The OCI push path writes `artifacts.path =
/// v2/<image>/manifests/<reference>` (see `upsert_manifest_artifact`), which is
/// the marker the artifact-driven worker keys on.
fn is_oci_manifest_task(task: &TaskRow) -> bool {
    task.task_type != "delete" && parse_oci_manifest_path(&task.artifact_path).is_some()
}

/// Parse `v2/<image>/manifests/<reference>` into `(image, reference)`.
fn parse_oci_manifest_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix("v2/")?;
    let (image, reference) = rest.split_once("/manifests/")?;
    if image.is_empty() || reference.is_empty() {
        return None;
    }
    Some((image, reference))
}

/// One content object to transfer for an OCI manifest task: a blob, or a
/// manifest (the image's own, a child of an index, or the index itself).
#[derive(Clone)]
pub(crate) struct OciTransferItem {
    /// `true` for a manifest (sent to the manifest route), `false` for a blob.
    pub(crate) is_manifest: bool,
    /// Canonical `sha256:<hex>` digest the receiver verifies bytes against.
    pub(crate) digest: String,
    /// Local storage key the bytes are read from.
    pub(crate) storage_key: String,
    /// Media type; only meaningful for a manifest.
    pub(crate) content_type: String,
    /// Size of a blob as `oci_blobs` records it; `None` for a manifest, or for
    /// a blob this repository has no row for.
    pub(crate) size: Option<i64>,
}

/// Build the ordered transfer plan for a manifest: every blob BEFORE the
/// manifest that references it, a child manifest before its index, and the
/// top-level manifest LAST.
///
/// The closure is read from the OCI tables (`manifest_blob_refs` for an image's
/// config/layers, `oci_manifest_refs` for an index's children), so the plan is
/// exactly what a native push recorded. Bounded by `MAX_DEPTH` against a
/// pathological self-referential index; a cycle is impossible on the
/// content-addressed write path but the guard keeps the walk cheap and total.
pub(crate) async fn build_oci_transfer_plan(
    db: &StorePool,
    repo_id: Uuid,
    top: &OciTransferItem,
) -> Result<Vec<OciTransferItem>, String> {
    const MAX_DEPTH: usize = 8;
    let mut plan: Vec<OciTransferItem> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    // Walk a manifest: enqueue its blobs, then each index child's closure and
    // bytes (child manifest committed after its own blobs), then the child.
    // The top-level manifest is pushed by the caller AFTER the walk.
    fn walk<'a>(
        db: &'a StorePool,
        repo_id: Uuid,
        item: OciTransferItem,
        depth: usize,
        plan: &'a mut Vec<OciTransferItem>,
        seen: &'a mut std::collections::HashSet<String>,
    ) -> futures::future::BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if depth > MAX_DEPTH || !seen.insert(item.digest.clone()) {
                return Ok(());
            }
            let mut blob_digests: Vec<String> = arsenal_store::query_scalar(
                "SELECT blob_digest FROM manifest_blob_refs \
                 WHERE repository_id = $1 AND manifest_digest = $2",
            )
            .bind(repo_id)
            .bind(&item.digest)
            .fetch_all(db)
            .await
            .map_err(|e| format!("Failed to read manifest blob refs: {e}"))?;
            blob_digests.sort();
            blob_digests.dedup();
            let held: Vec<(String, i64, String)> = arsenal_store::query_as(
                "SELECT digest, size_bytes, storage_key FROM oci_blobs \
                 WHERE repository_id = $1 AND digest = ANY($2)",
            )
            .bind(repo_id)
            .bind(&blob_digests)
            .fetch_all(db)
            .await
            .map_err(|e| format!("Failed to read blob rows: {e}"))?;
            let mut held: std::collections::HashMap<String, (i64, String)> = held
                .into_iter()
                .map(|(digest, size, key)| (digest, (size, key)))
                .collect();
            for blob_digest in blob_digests {
                if seen.insert(blob_digest.clone()) {
                    let (size, storage_key) = match held.remove(&blob_digest) {
                        Some((size, key)) => (Some(size), key),
                        None => (None, format!("{OCI_BLOB_KEY_PREFIX}{blob_digest}")),
                    };
                    plan.push(OciTransferItem {
                        is_manifest: false,
                        storage_key,
                        digest: blob_digest,
                        content_type: "application/octet-stream".to_string(),
                        size,
                    });
                }
            }

            let mut children: Vec<String> = arsenal_store::query_scalar(
                "SELECT child_digest FROM oci_manifest_refs \
                 WHERE repository_id = $1 AND parent_digest = $2",
            )
            .bind(repo_id)
            .bind(&item.digest)
            .fetch_all(db)
            .await
            .map_err(|e| format!("Failed to read index child refs: {e}"))?;
            children.sort();
            children.dedup();
            for child_digest in children {
                if seen.contains(&child_digest) {
                    continue;
                }
                let child_item = OciTransferItem {
                    is_manifest: true,
                    storage_key: format!("{OCI_MANIFEST_KEY_PREFIX}{child_digest}"),
                    digest: child_digest.clone(),
                    content_type: child_manifest_content_type(db, repo_id, &child_digest)
                        .await
                        .unwrap_or_else(|| {
                            "application/vnd.oci.image.manifest.v1+json".to_string()
                        }),
                    size: None,
                };
                walk(db, repo_id, child_item.clone(), depth + 1, plan, seen).await?;
                // The child manifest is committed only after its own blobs.
                plan.push(child_item);
            }
            Ok(())
        })
    }

    walk(db, repo_id, top.clone(), 0, &mut plan, &mut seen).await?;
    // The top-level manifest LAST, so the peer never has a pullable manifest
    // whose referenced content is absent.
    plan.push(OciTransferItem {
        is_manifest: true,
        digest: top.digest.clone(),
        storage_key: top.storage_key.clone(),
        content_type: top.content_type.clone(),
        size: None,
    });
    Ok(plan)
}

/// The content type recorded for a by-digest child manifest, if any.
async fn child_manifest_content_type(
    db: &StorePool,
    repo_id: Uuid,
    digest: &str,
) -> Option<String> {
    arsenal_store::query_scalar(
        "SELECT manifest_content_type FROM oci_tags \
         WHERE repository_id = $1 AND manifest_digest = $2 LIMIT 1",
    )
    .bind(repo_id)
    .bind(digest)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// Execute a blob-aware OCI manifest transfer to a remote peer (#4790).
///
/// The manifest's blob closure and any index children go through the peer's
/// replication content routes first; the top-level manifest is committed LAST
/// by the peer, so a partially transferred image never becomes pullable.
async fn execute_oci_transfer(
    db: &StorePool,
    client: &reqwest::Client,
    storage_registry: &StorageRegistry,
    task: &Claimed<TaskRow>,
    peer_endpoint: &str,
    peer_api_key: &str,
    retry_policy: SyncRetryPolicy,
) -> Result<(), String> {
    let (image, reference) = match parse_oci_manifest_path(&task.artifact_path) {
        Some(parts) => parts,
        None => {
            let msg = format!(
                "OCI manifest task has an unparseable path: {}",
                task.artifact_path
            );
            handle_transfer_failure_scoped(db, task, &msg, retry_policy, FailureScope::Source)
                .await;
            return Err(msg);
        }
    };
    let manifest_digest = format!(
        "sha256:{}",
        task.checksum_sha256.trim_start_matches("sha256:")
    );
    let storage = match storage_for_task(storage_registry, task) {
        Ok(s) => s,
        Err(e) => {
            handle_transfer_failure_scoped(db, task, &e, retry_policy, FailureScope::Source).await;
            return Err(e);
        }
    };
    let top = OciTransferItem {
        is_manifest: true,
        digest: manifest_digest,
        storage_key: task.storage_key.clone(),
        content_type: task.content_type.clone(),
        size: None,
    };
    // A push is only claimed while its artifact row exists, so it always
    // carries the repository id; only an orphaned delete may lack one.
    let repository_id = task.repository_id.unwrap_or_default();
    let plan = match build_oci_transfer_plan(db, repository_id, &top).await {
        Ok(plan) => plan,
        Err(e) => {
            handle_transfer_failure_scoped(db, task, &e, retry_policy, FailureScope::Source).await;
            return Err(e);
        }
    };

    let route = OciPeerRoute {
        client,
        storage,
        task,
        peer_endpoint,
        peer_api_key,
        image,
        reference,
        top_digest: &top.digest,
    };
    let mut total_bytes: i64 = 0;
    let mut already_held = 0usize;
    let layers = plan.iter().filter(|item| !item.is_manifest).count();
    let mut layer = 0usize;
    for item in &plan {
        let sent = if item.is_manifest {
            route.send_manifest(item).await
        } else {
            layer += 1;
            route.send_blob(db, item, (layer, layers)).await
        };
        match sent {
            Ok(Some(bytes)) => total_bytes = total_bytes.saturating_add(bytes),
            Ok(None) => already_held += 1,
            Err((msg, scope)) => {
                handle_transfer_failure_scoped(db, task, &msg, retry_policy, scope).await;
                return Err(msg);
            }
        }
    }

    handle_transfer_success(db, task, total_bytes).await;
    tracing::info!(
        "Replicated OCI image '{}:{}' ({} objects, {} already on the peer, {} bytes) to peer (task {})",
        image,
        reference,
        plan.len(),
        already_held,
        total_bytes,
        task.id
    );
    Ok(())
}

/// `image:tag`, or `image@sha256:…` for an image without a tag.
fn image_name(image: &str, reference: &str) -> String {
    let separator = if reference.contains(':') { '@' } else { ':' };
    format!("{image}{separator}{reference}")
}

/// A file as the transfer board lists it.
fn file_subject(task: &TaskRow) -> Subject {
    Subject {
        peer_id: Some(task.peer_instance_id),
        repository: task.repository_key.clone(),
        name: task.artifact_path.clone(),
        ..Subject::default()
    }
}

/// List a transfer to a peer on the board of this process.
fn watch_sending(subject: Subject, size: u64) -> Watch {
    transfer_board::board().begin(Direction::Sending, subject, Some(size), 0)
}

/// Where the objects of one image go: the peer's replication routes, and the
/// image and reference its manifest is committed under.
struct OciPeerRoute<'a> {
    client: &'a reqwest::Client,
    storage: Arc<dyn crate::storage::StorageBackend>,
    task: &'a Claimed<TaskRow>,
    peer_endpoint: &'a str,
    peer_api_key: &'a str,
    image: &'a str,
    reference: &'a str,
    top_digest: &'a str,
}

/// Bytes sent for one object (`None`: the peer already holds it), or why it
/// failed and who that is charged to.
type OciSendResult = Result<Option<i64>, (String, FailureScope)>;

/// What the peer has of one blob.
enum PeerBlob {
    Held,
    /// A mirror audit must not turn a failed probe into a large upload.
    Unavailable,
    /// Bytes an interrupted transfer left there, mostly none.
    Received(u64),
}

/// Wait between two tries of one layer or chunk after the connection dropped.
const RESUME_PAUSE: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(2)
};

/// Drive the same claim, transfer plan, HTTP requests and accounting as the
/// background worker, after a test client has finished its early pull.
#[cfg(test)]
#[allow(dead_code)] // Only the handler shard calls this shared test helper.
pub(crate) async fn deliver_test_artifact(db: &StorePool, peer_id: Uuid, endpoint: &str) -> i64 {
    let claimed = claim_pending_sync_tasks(db, peer_id, 1, 1, 3, "peer-test", 60.0)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    let registry = Arc::new(StorageRegistry::new(
        std::collections::HashMap::new(),
        "filesystem".to_string(),
    ));
    execute_transfer(
        db,
        &reqwest::Client::new(),
        registry,
        &claimed[0],
        endpoint,
        "peer-test",
        SyncRetryPolicy::from_env(),
    )
    .await
    .unwrap();
    arsenal_store::query_scalar(
        "SELECT bytes_transferred FROM sync_tasks WHERE id=$1 AND status='completed'",
    )
    .bind(claimed[0].id)
    .fetch_one(db)
    .await
    .unwrap()
}

impl OciPeerRoute<'_> {
    fn request(
        &self,
        method: reqwest::Method,
        url: &str,
        headers: Vec<(&'static str, String)>,
    ) -> reqwest::RequestBuilder {
        headers
            .into_iter()
            .fold(self.client.request(method, url), |req, (name, value)| {
                req.header(name, value)
            })
    }

    /// Send one blob, unless the peer says it holds it. The body is streamed
    /// from storage, so a layer of any size costs a few megabytes of memory.
    ///
    /// When the connection drops, the peer keeps what arrived. As long as each
    /// try gets further, the next one goes on from there at once, so a link
    /// that drops every few minutes still gets a large layer across.
    /// `layer` is its place among the blobs of the image.
    async fn send_blob(
        &self,
        db: &StorePool,
        item: &OciTransferItem,
        layer: (usize, usize),
    ) -> OciSendResult {
        let url = build_oci_blob_replication_url(
            self.peer_endpoint,
            &self.task.repository_key,
            &item.digest,
        );
        let ttl = sync_task_claim_ttl_secs();
        let keep_alive_every = Duration::from_secs((ttl / 3).clamp(1, 60));
        let keep_alive = || extend_sync_task_claim(db, self.task, ttl as f64);
        // The key names the peer, the repository and the layer.
        let object = format!("{}/{url}", self.task.peer_instance_id);
        let _sole = sole_sender(object, keep_alive_every, keep_alive).await;
        let mut sent = None;
        let subject = Subject {
            peer_id: Some(self.task.peer_instance_id),
            repository: self.task.repository_key.clone(),
            name: image_name(self.image, self.reference),
            digest: Some(item.digest.clone()),
            layer: Some(layer),
            ..Subject::default()
        };
        let describes = transfer_board::describe(&subject);
        let mut watch: Option<Arc<Watch>> = None;
        // Where the try that broke off began, and why it did.
        let mut broken: Option<(u64, String)> = None;
        loop {
            let received = match self.peer_blob(db, &url, item).await {
                PeerBlob::Held => return Ok(sent),
                PeerBlob::Unavailable => {
                    return Err(("OCI blob check unavailable".to_string(), FailureScope::Peer));
                }
                PeerBlob::Received(bytes) => bytes,
            };
            let size = self.stored_blob_size(item).await?;
            // The peer stores the layer once a request ends, so one that has
            // every byte is still sent the last.
            let from = received.min(size.saturating_sub(1));
            if let Some((began, error)) = broken.take() {
                if from <= began {
                    return Err((error, FailureScope::Peer));
                }
                tracing::info!(
                    "Continuing blob {} at byte {from} of {size} (task {}): {error}",
                    item.digest,
                    self.task.id
                );
            }
            sent.get_or_insert((size - from) as i64);
            let watch = watch.get_or_insert_with(|| Arc::new(watch_sending(subject.clone(), size)));
            watch.resumed_at(from);
            let progress = Progress::new(Some(watch.clone()));
            let request = self
                .blob_request(&url, item, from, size, progress.clone())
                .header(TRANSFER_HEADER, &describes);
            let response = send_watched(request, &progress, keep_alive_every, keep_alive).await;
            if let Some(error) = progress.read_failure() {
                return Err(self.unreadable(item, error));
            }
            match response {
                Ok(response) => {
                    accept_oci_response(response).await?;
                    return Ok(sent);
                }
                Err(e) => broken = Some((from, format!("{e} (blob {})", item.digest))),
            }
            // The peer has to notice too before it can say what it has.
            tokio::time::sleep(RESUME_PAUSE).await;
        }
    }

    /// The upload of a blob from byte `from` on.
    fn blob_request(
        &self,
        url: &str,
        item: &OciTransferItem,
        from: u64,
        size: u64,
        progress: Arc<Progress>,
    ) -> reqwest::RequestBuilder {
        let body = object_body(
            self.storage.clone(),
            item.storage_key.clone(),
            from,
            size,
            pacer_for(self.task.peer_instance_id),
            progress,
        );
        let mut headers = oci_blob_replication_headers(self.peer_api_key);
        if from > 0 {
            headers.push(("Content-Range", format!("bytes {from}-{}/{size}", size - 1)));
        }
        self.request(reqwest::Method::PUT, url, headers)
            .header(reqwest::header::CONTENT_LENGTH, size - from)
            .body(reqwest::Body::wrap_stream(body))
    }

    /// Whether the peer reports holding this blob, with the size recorded
    /// here, or else how much of it. An old peer may answer `405`; a replay
    /// is harmless. A scheduled check backs off on transport or server errors.
    async fn peer_blob(&self, db: &StorePool, url: &str, item: &OciTransferItem) -> PeerBlob {
        let checking = self.task.priority == oci_mirror::CHECK_PRIORITY;
        let size = item.size.and_then(|size| u64::try_from(size).ok());
        let request = |method| {
            self.request(method, url, oci_blob_replication_headers(self.peer_api_key))
                .header("x-oci-image", self.image)
        };
        let response = request(reqwest::Method::HEAD).send().await;
        let Ok(response) = response else {
            return if checking {
                PeerBlob::Unavailable
            } else {
                PeerBlob::Received(0)
            };
        };
        let number = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
        };
        match response.status() {
            reqwest::StatusCode::OK if size.is_some() && number("content-length") == size => {
                PeerBlob::Held
            }
            reqwest::StatusCode::NOT_FOUND => {
                // A missing hosted blob may already be in the local peer cache.
                // Only an explicit commit with the right digest counts as held.
                if let Some(bytes) = number(BLOB_CACHE_HEADER).filter(|n| Some(*n) == size) {
                    let commit = request(reqwest::Method::PUT)
                        .header(BLOB_CACHE_HEADER, bytes)
                        .header(reqwest::header::CONTENT_LENGTH, 0);
                    // Hashing and storing a large local copy can take as long
                    // as finishing an upload. Renew the task claim meanwhile.
                    let ttl = sync_task_claim_ttl_secs();
                    let result = send_watched(
                        commit,
                        &Progress::waiting_for_peer(),
                        Duration::from_secs((ttl / 3).clamp(1, 60)),
                        || extend_sync_task_claim(db, self.task, ttl as f64),
                    )
                    .await;
                    match result {
                        Ok(r)
                            if r.status() == reqwest::StatusCode::CREATED
                                && r.headers()
                                    .get("docker-content-digest")
                                    .and_then(|v| v.to_str().ok())
                                    == Some(item.digest.as_str()) =>
                        {
                            return PeerBlob::Held
                        }
                        // The entry changed or failed verification. Resume the
                        // original upload at the offset returned by HEAD.
                        Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => {}
                        _ => return PeerBlob::Unavailable,
                    }
                }
                PeerBlob::Received(number(BLOB_RECEIVED_HEADER).unwrap_or(0))
            }
            reqwest::StatusCode::OK | reqwest::StatusCode::METHOD_NOT_ALLOWED => {
                PeerBlob::Received(0)
            }
            _ if checking => PeerBlob::Unavailable,
            _ => PeerBlob::Received(0),
        }
    }

    /// The size of the object to send, from storage where the backend can say,
    /// else from the blob's row.
    async fn stored_blob_size(
        &self,
        item: &OciTransferItem,
    ) -> Result<u64, (String, FailureScope)> {
        match self.storage.stored_size(&item.storage_key).await {
            Ok(Some(size)) => Ok(size),
            Ok(None) => item
                .size
                .and_then(|size| u64::try_from(size).ok())
                .ok_or_else(|| {
                    let msg = format!("No size is recorded for blob {}", item.digest);
                    (msg, FailureScope::Source)
                }),
            Err(e) => Err(self.unreadable(item, e)),
        }
    }

    fn unreadable(
        &self,
        item: &OciTransferItem,
        error: impl std::fmt::Display,
    ) -> (String, FailureScope) {
        (
            format!(
                "Storage read error for {} ({}): {error}",
                item.digest, item.storage_key
            ),
            FailureScope::Source,
        )
    }

    /// Send one manifest. Only the top-level manifest carries the client's
    /// tag; a child manifest transferred by digest is sent with its digest as
    /// the reference, mirroring a native by-digest push (which records a
    /// digest-shaped tag) and never letting a child claim the top tag.
    async fn send_manifest(&self, item: &OciTransferItem) -> OciSendResult {
        let reference = if item.digest == self.top_digest {
            self.reference
        } else {
            item.digest.as_str()
        };
        let url = build_oci_manifest_replication_url(
            self.peer_endpoint,
            &self.task.repository_key,
            &item.digest,
        );
        let headers = oci_manifest_replication_headers(
            self.task,
            self.peer_api_key,
            self.image,
            reference,
            &item.content_type,
        );
        if self.task.priority == oci_mirror::CHECK_PRIORITY {
            // The plan has already checked every config, layer and child.
            // A healthy tag must not trigger a write or another scan.
            let probe = self.request(reqwest::Method::HEAD, &url, headers.clone());
            if oci_mirror::manifest_held(probe, &item.digest).await? {
                return Ok(None);
            }
        }
        let bytes = self
            .storage
            .get(&item.storage_key)
            .await
            .map_err(|e| self.unreadable(item, e))?;
        let sent = bytes.len() as i64;
        let response = self
            .request(reqwest::Method::PUT, &url, headers)
            .body(bytes)
            .send()
            .await
            .map_err(|e| (format!("HTTP request failed: {e}"), FailureScope::Peer))?;
        accept_oci_response(response).await?;
        Ok(Some(sent))
    }
}

/// `Ok` for a success answer, else the failure and its scope.
async fn accept_oci_response(response: reqwest::Response) -> Result<(), (String, FailureScope)> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = response
        .text()
        .await
        .unwrap_or_else(|_| unreadable_response_body());
    Err((
        format_peer_response_failure("Remote peer returned", status.as_u16(), &body),
        failure_scope_for_peer_response(status.as_u16(), &body),
    ))
}

/// Build the URL to replicate one blob to a peer.
pub(crate) fn build_oci_blob_replication_url(
    peer_endpoint: &str,
    repository_key: &str,
    digest: &str,
) -> String {
    format!(
        "{}/api/v1/repositories/{}/oci/blobs/{}",
        peer_endpoint.trim_end_matches('/'),
        encode_artifact_path(repository_key),
        encode_artifact_path(digest)
    )
}

/// Build the URL to replicate one manifest to a peer.
pub(crate) fn build_oci_manifest_replication_url(
    peer_endpoint: &str,
    repository_key: &str,
    digest: &str,
) -> String {
    format!(
        "{}/api/v1/repositories/{}/oci/manifests/{}",
        peer_endpoint.trim_end_matches('/'),
        encode_artifact_path(repository_key),
        encode_artifact_path(digest)
    )
}

fn oci_blob_replication_headers(peer_api_key: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Authorization", format!("Bearer {peer_api_key}")),
        (
            REPLICATION_REQUEST_HEADER,
            REPLICATION_REQUEST_VALUE.to_string(),
        ),
        ("Content-Type", "application/octet-stream".to_string()),
    ]
}

fn oci_manifest_replication_headers(
    task: &TaskRow,
    peer_api_key: &str,
    image: &str,
    reference: &str,
    content_type: &str,
) -> Vec<(&'static str, String)> {
    vec![
        ("Authorization", format!("Bearer {peer_api_key}")),
        (
            REPLICATION_REQUEST_HEADER,
            REPLICATION_REQUEST_VALUE.to_string(),
        ),
        ("Content-Type", content_type.to_string()),
        ("x-oci-image", image.to_string()),
        ("x-oci-reference", reference.to_string()),
        (CHECKSUM_SHA256_HEADER, task.checksum_sha256.clone()),
    ]
}

fn cache_confirmed(response: &reqwest::Response, task: &TaskRow) -> bool {
    task.checksum_sha256.len() == 64
        && response
            .headers()
            .get(PACKAGE_CACHE_HEADER)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|s| s.eq_ignore_ascii_case(&task.checksum_sha256))
}

/// Execute a chunked upload for a large replicated artifact.
///
/// Instead of reading the entire artifact into memory and sending it in one
/// request, this creates a regular upload session on the remote peer, sends
/// each byte range as one PATCH request, then asks the peer to finalize the
/// upload into its repository storage. This is intentionally the same API used
/// by direct large uploads: it works when the target peer has never seen the
/// artifact before, verifies the final checksum, and materializes the target
/// artifact row + storage object on completion.
async fn execute_chunked_transfer(
    db: &StorePool,
    client: &reqwest::Client,
    storage_registry: &StorageRegistry,
    task: &Claimed<TaskRow>,
    peer_endpoint: &str,
    peer_api_key: &str,
    retry_policy: SyncRetryPolicy,
) -> Result<(), String> {
    let chunk_size = sync_chunk_size_bytes();

    tracing::info!(
        "Using chunked transfer for artifact '{}' ({} bytes, chunk_size={}) to peer (task {})",
        task.artifact_name,
        task.artifact_size,
        chunk_size,
        task.id
    );

    // 1. Initialize a resumable upload session on the remote peer.
    let init_url = build_chunked_upload_session_url(peer_endpoint);
    let init_body = build_chunked_upload_session_body(task, chunk_size);

    let init_request = client
        .post(&init_url)
        .header(PACKAGE_CACHE_HEADER, "try")
        .header("Authorization", format!("Bearer {}", peer_api_key))
        .header(REPLICATION_REQUEST_HEADER, REPLICATION_REQUEST_VALUE)
        .header("Content-Type", "application/json")
        .json(&init_body);
    let ttl = sync_task_claim_ttl_secs();
    let init_response = match send_watched(
        init_request,
        &Progress::waiting_for_peer(),
        Duration::from_secs((ttl / 3).clamp(1, 60)),
        || extend_sync_task_claim(db, task, ttl as f64),
    )
    .await
    {
        Ok(response) => response,
        Err(e) => {
            let msg = format!("Failed to init chunked upload: {e}");
            handle_transfer_failure(db, task, &msg, retry_policy).await;
            return Err(msg);
        }
    };

    if !init_response.status().is_success() {
        let status = init_response.status();
        let body = init_response
            .text()
            .await
            .unwrap_or_else(|_| unreadable_response_body());
        let msg =
            format_peer_response_failure("Chunked upload init returned", status.as_u16(), &body);
        let scope = failure_scope_for_peer_response(status.as_u16(), &body);
        handle_transfer_failure_scoped(db, task, &msg, retry_policy, scope).await;
        return Err(msg);
    }

    let filled = cache_confirmed(&init_response, task);
    let session: serde_json::Value = match init_response.json().await {
        Ok(session) => session,
        Err(e) => {
            let msg = format!("Failed to parse upload session response: {e}");
            handle_transfer_failure(db, task, &msg, retry_policy).await;
            return Err(msg);
        }
    };

    let session_id = match parse_chunked_session_id(&session) {
        Some(session_id) => session_id,
        None => {
            let msg = "Missing session_id in chunked upload init response".to_string();
            handle_transfer_failure(db, task, &msg, retry_policy).await;
            return Err(msg);
        }
    };

    // 2. Upload chunks one at a time. Each chunk is read through the
    // repository's storage backend using `get_range`; for S3 this is a
    // true HTTP Range GET rather than a full-object re-download.
    let chunk_ranges = if filled {
        Vec::new()
    } else {
        compute_chunk_ranges(task.artifact_size, chunk_size)
    };
    let mut bytes_transferred: i64 = 0;
    let subject = file_subject(task);
    let describes = transfer_board::describe(&subject);
    let watch = watch_sending(subject, task.artifact_size.max(0) as u64);

    for (chunk_index, byte_offset, byte_length) in &chunk_ranges {
        // Read just this chunk from storage.
        let chunk_data = match read_artifact_chunk_from_storage(
            storage_registry,
            task,
            *byte_offset as u64,
            *byte_length as usize,
        )
        .await
        {
            Ok(data) => data,
            Err(e) => {
                let msg = format!(
                    "Failed to read chunk {} (offset={}, len={}): {e}",
                    chunk_index, byte_offset, byte_length
                );
                cancel_chunked_upload_session(client, peer_endpoint, peer_api_key, &session_id)
                    .await;
                handle_transfer_failure_scoped(db, task, &msg, retry_policy, FailureScope::Source)
                    .await;
                return Err(msg);
            }
        };
        pacer_for(task.peer_instance_id)
            .admit(chunk_data.len() as u64)
            .await;

        // Upload the chunk to the peer's resumable upload session. The
        // Content-Range header lets the receiver write it at the correct
        // offset in its temp file before final checksum verification.
        let chunk_upload_url = build_chunked_upload_chunk_url(peer_endpoint, &session_id);
        let content_range = build_content_range(*byte_offset, *byte_length, task.artifact_size);

        let request = client
            .patch(&chunk_upload_url)
            .header("Authorization", format!("Bearer {}", peer_api_key))
            .header(REPLICATION_REQUEST_HEADER, REPLICATION_REQUEST_VALUE)
            .header("Content-Type", "application/octet-stream")
            .header("Content-Range", content_range)
            .header(TRANSFER_HEADER, &describes)
            .body(chunk_data);
        let upload_result = send_chunk(db, task, request).await;

        match upload_result {
            Ok(resp) if resp.status().is_success() => {
                bytes_transferred += *byte_length as i64;
                watch.moved(*byte_length as u64);
                // Keep the claim alive: a healthy multi-chunk transfer must
                // not lapse mid-flight, while a crashed one expires within
                // one TTL of its last completed chunk.
                extend_sync_task_claim(db, task, sync_task_claim_ttl_secs() as f64).await;
                tracing::debug!(
                    "Chunk {}/{} uploaded for task {} ({} bytes)",
                    chunk_index + 1,
                    chunk_ranges.len(),
                    task.id,
                    byte_length
                );
            }
            Ok(resp) => {
                let status = resp.status();
                let body = resp
                    .text()
                    .await
                    .unwrap_or_else(|_| unreadable_response_body());
                let msg = format!("Chunk {} upload returned {status}: {body}", chunk_index);
                cancel_chunked_upload_session(client, peer_endpoint, peer_api_key, &session_id)
                    .await;
                handle_transfer_failure(db, task, &msg, retry_policy).await;
                return Err(msg);
            }
            Err(e) => {
                let msg = format!("Chunk {} upload failed: {e}", chunk_index);
                cancel_chunked_upload_session(client, peer_endpoint, peer_api_key, &session_id)
                    .await;
                handle_transfer_failure(db, task, &msg, retry_policy).await;
                return Err(msg);
            }
        }
    }

    // 3. Finalize the upload session. The remote peer verifies the complete
    // file SHA-256, writes to the repository's configured storage backend, and
    // creates/updates the target artifact row.
    let session_complete_url = build_chunked_upload_complete_url(peer_endpoint, &session_id);

    let complete_result = client
        .put(&session_complete_url)
        .header("Authorization", format!("Bearer {}", peer_api_key))
        .header(REPLICATION_REQUEST_HEADER, REPLICATION_REQUEST_VALUE)
        .send()
        .await;

    match complete_result {
        Ok(resp) if resp.status().is_success() => {
            handle_transfer_success(db, task, bytes_transferred).await;
            tracing::info!(
                "Chunked transfer complete for artifact '{}' ({} bytes in {} chunks) to peer (task {})",
                task.artifact_name,
                bytes_transferred,
                chunk_ranges.len(),
                task.id
            );
            Ok(())
        }
        Ok(resp) => {
            let status = resp.status();
            let body = resp
                .text()
                .await
                .unwrap_or_else(|_| unreadable_response_body());
            cancel_chunked_upload_session(client, peer_endpoint, peer_api_key, &session_id).await;
            if peer_already_holds_pushed_bytes(
                client,
                peer_endpoint,
                peer_api_key,
                task,
                status.as_u16(),
                &body,
            )
            .await
            {
                handle_transfer_success(db, task, 0).await;
                return Ok(());
            }
            let msg = format!("Chunked upload session complete returned {status}: {body}");
            let scope = failure_scope_for_peer_response(status.as_u16(), &body);
            handle_transfer_failure_scoped(db, task, &msg, retry_policy, scope).await;
            Err(msg)
        }
        Err(e) => {
            let msg = format!("Chunked upload session complete failed: {e}");
            cancel_chunked_upload_session(client, peer_endpoint, peer_api_key, &session_id).await;
            handle_transfer_failure(db, task, &msg, retry_policy).await;
            Err(msg)
        }
    }
}

/// Tries per chunk before the upload session is given up.
const CHUNK_ATTEMPTS: u32 = 5;

/// Send one chunk, again when the connection drops or the peer is briefly out
/// of order: giving up costs every chunk before it. The session confirms a
/// chunk it already has, so sending one twice is harmless.
async fn send_chunk(
    db: &StorePool,
    task: &Claimed<TaskRow>,
    request: reqwest::RequestBuilder,
) -> Result<reqwest::Response, reqwest::Error> {
    let mut attempt = 1;
    loop {
        let Some(this_try) = request.try_clone() else {
            return request.send().await;
        };
        let result = this_try.send().await;
        let passing = match &result {
            Ok(response) => chunk_failure_may_pass(response.status()),
            Err(_) => true,
        };
        if !passing || attempt >= CHUNK_ATTEMPTS {
            return result;
        }
        tracing::debug!("Sending a chunk of task {} again ({attempt})", task.id);
        extend_sync_task_claim(db, task, sync_task_claim_ttl_secs() as f64).await;
        tokio::time::sleep(RESUME_PAUSE * 2u32.pow(attempt - 1)).await;
        attempt += 1;
    }
}

/// `409` is a chunk whose earlier request still runs on the peer.
fn chunk_failure_may_pass(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 409 | 429 | 502 | 503 | 504)
}

/// Execute a delete task: tell the remote peer to remove an artifact.
async fn execute_delete(
    db: &StorePool,
    client: &reqwest::Client,
    task: &Claimed<TaskRow>,
    peer_endpoint: &str,
    peer_api_key: &str,
    retry_policy: SyncRetryPolicy,
) -> Result<(), String> {
    let url = build_delete_url(peer_endpoint, &task.repository_key, &task.artifact_path);

    let result = client
        .delete(&url)
        .header("Authorization", format!("Bearer {}", peer_api_key))
        .header(REPLICATION_REQUEST_HEADER, REPLICATION_REQUEST_VALUE)
        .send()
        .await;

    match result {
        Ok(response) if delete_response_is_success(response.status().as_u16()) => {
            // 404 is acceptable: the artifact may already be gone.
            handle_transfer_success(db, task, 0).await;
            tracing::info!(
                "Deleted artifact '{}' from peer (task {})",
                task.artifact_path,
                task.id
            );
            Ok(())
        }
        Ok(response) => {
            let status = response.status();
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| unreadable_response_body());
            let msg = format!("Remote peer returned {status} for delete: {body}");
            let scope = failure_scope_for_peer_response(status.as_u16(), &body);
            handle_transfer_failure_scoped(db, task, &msg, retry_policy, scope).await;
            Err(msg)
        }
        Err(e) => {
            let msg = format!("HTTP delete request failed: {e}");
            handle_transfer_failure(db, task, &msg, retry_policy).await;
            Err(msg)
        }
    }
}

fn storage_location_for_task(task: &TaskRow) -> StorageLocation {
    StorageLocation {
        backend: task.repository_storage_backend.clone(),
        path: task.repository_storage_path.clone(),
    }
}

fn storage_for_task(
    storage_registry: &StorageRegistry,
    task: &TaskRow,
) -> Result<Arc<dyn crate::storage::StorageBackend>, String> {
    let location = storage_location_for_task(task);
    storage_registry.backend_for(&location).map_err(|e| {
        format!(
            "Failed to resolve storage backend '{}': {e}",
            location.backend
        )
    })
}

/// Read artifact bytes through the repository's configured storage backend.
async fn read_artifact_from_storage(
    storage_registry: &StorageRegistry,
    task: &TaskRow,
) -> Result<Vec<u8>, String> {
    let storage = storage_for_task(storage_registry, task)?;

    storage
        .get(&task.storage_key)
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|e| {
            let location = storage_location_for_task(task);
            format!(
                "Failed to read '{}' from storage backend '{}': {e}",
                task.storage_key, location.backend
            )
        })
}

/// Read a specific byte range through the repository's configured storage backend.
async fn read_artifact_chunk_from_storage(
    storage_registry: &StorageRegistry,
    task: &TaskRow,
    offset: u64,
    length: usize,
) -> Result<Vec<u8>, String> {
    if length == 0 {
        return Ok(Vec::new());
    }

    let storage = storage_for_task(storage_registry, task)?;
    let bytes = storage
        .get_range(&task.storage_key, offset, length)
        .await
        .map_err(|e| {
            let location = storage_location_for_task(task);
            format!(
                "Failed to read range for '{}' from storage backend '{}' (offset={}, length={}): {e}",
                task.storage_key, location.backend, offset, length
            )
        })?;

    if bytes.len() == length {
        Ok(bytes.to_vec())
    } else {
        let location = storage_location_for_task(task);
        Err(format!(
            "Failed to read complete chunk for '{}' from storage backend '{}' (offset={}, length={}, got={})",
            task.storage_key,
            location.backend,
            offset,
            length,
            bytes.len()
        ))
    }
}

/// Handle a successful transfer: mark task completed, update peer counters.
///
/// The completion is token-guarded: if this worker's claim expired and the
/// task was recovered (and possibly re-claimed) elsewhere, the UPDATE matches
/// zero rows and the peer counters are left for the current owner to settle.
async fn handle_transfer_success(db: &StorePool, task: &Claimed<TaskRow>, bytes_transferred: i64) {
    // Mark task completed (owner only).
    let finalized = arsenal_store::query(
        r#"
        UPDATE sync_tasks
        SET status = 'completed', completed_at = NOW(), bytes_transferred = $2,
            claimed_by = NULL, claim_token = NULL, claim_expires_at = NULL
        WHERE id = $1
          AND status = 'in_progress'
          AND claim_token = $3
        "#,
    )
    .bind(task.id)
    .bind(bytes_transferred)
    .bind(task.claim_token())
    .execute(db)
    .await;

    match finalized {
        Ok(result) if result.rows_affected() == 1 => {}
        Ok(_) => {
            tracing::warn!(
                "Sync task {} finished but its claim was lost (expired and recovered); \
                 leaving task/peer state to the current owner",
                task.id
            );
            return;
        }
        Err(e) => {
            tracing::warn!("Failed to mark sync task {} completed: {e}", task.id);
            return;
        }
    }

    // Update peer instance counters.
    let _ = arsenal_store::query(
        r#"
        UPDATE peer_instances
        SET
            active_transfers = GREATEST(active_transfers - 1, 0),
            consecutive_failures = 0,
            bytes_transferred_total = bytes_transferred_total + $2,
            last_sync_at = NOW(),
            updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(task.peer_instance_id)
    .bind(bytes_transferred)
    .execute(db)
    .await;

    // A scheduled mirror uses this stamp as its cron cursor. An ordinary
    // transfer immediately after a cron boundary must not hide a due pass.
    let _ = arsenal_store::query(
        r#"
        UPDATE peer_repo_subscriptions
        SET last_replicated_at = NOW()
        WHERE peer_instance_id = $1 AND repository_id = $2
          AND (replication_mode::text <> 'mirror' OR replication_schedule IS NULL)
        "#,
    )
    .bind(task.peer_instance_id)
    .bind(task.repository_id)
    .execute(db)
    .await;

    rearm_if_superseded(db, task).await;
}

async fn rearm_if_superseded(db: &StorePool, task: &Claimed<TaskRow>) {
    if task.task_type != "push" {
        return;
    }
    let rearmed = crate::services::peer_instance_service::PeerInstanceService::new(db.clone())
        .rearm_superseded_push(
            task.id,
            Some(&task.checksum_sha256),
            // #4792: what the push carried, so a signature or attestation
            // attached while it was in flight is delivered again.
            Some(
                task.artifact_metadata
                    .as_ref()
                    .unwrap_or(&serde_json::Value::Null),
            ),
        )
        .await;
    if matches!(rearmed, Ok(true)) {
        tracing::info!(
            "Artifact {:?} changed while sync task {} was in flight; queued it again",
            task.artifact_id,
            task.id
        );
    }
}

/// Outcome of evaluating a sync task failure.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RetryDecision {
    /// Task will be retried once the peer recovers.
    WillRetry { attempt: i32, max_retries: i32 },
    /// Task has exhausted all retry attempts and is permanently failed.
    PermanentlyFailed { total_attempts: i32 },
}

impl RetryDecision {
    /// The updated retry count to persist after this failure.
    pub(crate) fn new_retry_count(&self) -> i32 {
        match self {
            RetryDecision::WillRetry { attempt, .. } => *attempt,
            RetryDecision::PermanentlyFailed { total_attempts } => *total_attempts,
        }
    }

    /// Whether the task can still be retried.
    pub(crate) fn is_retriable(&self) -> bool {
        matches!(self, RetryDecision::WillRetry { .. })
    }
}

/// Evaluate the outcome of a sync task failure.
///
/// Increments the retry counter and decides whether the task should be
/// retried or permanently marked as failed.
pub(crate) fn evaluate_task_failure(retry_count: i32, max_retries: i32) -> RetryDecision {
    let new_count = retry_count + 1;
    if new_count < max_retries {
        RetryDecision::WillRetry {
            attempt: new_count,
            max_retries,
        }
    } else {
        RetryDecision::PermanentlyFailed {
            total_attempts: new_count,
        }
    }
}

/// Build a human-readable log message describing the retry outcome.
pub(crate) fn format_retry_log(
    task_id: Uuid,
    decision: &RetryDecision,
    error_message: &str,
) -> String {
    match decision {
        RetryDecision::WillRetry {
            attempt,
            max_retries,
        } => {
            format!(
                "Sync task {} failed (attempt {}/{}), will retry after peer recovery",
                task_id, attempt, max_retries
            )
        }
        RetryDecision::PermanentlyFailed { total_attempts } => {
            format!(
                "Sync task {} permanently failed after {} attempts: {}",
                task_id, total_attempts, error_message
            )
        }
    }
}

/// Who a failed transfer is charged to (#4921).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureScope {
    /// The peer could not take the transfer (5xx, connection error, timeout,
    /// auth): count it against the peer and back the peer off.
    Peer,
    /// The peer is healthy but refuses this one artifact for a reason that a
    /// retry of the same row cannot change (checksum mismatch, immutable path
    /// already occupied). Fail the task without spending the peer's backoff.
    Item,
    /// This instance could not deliver what the task names: its own storage
    /// did not return the bytes, or the peer lost a blob it was relied on to
    /// hold. Another attempt may succeed, and the peer is not to blame: one
    /// unreadable layer must not stop every other delivery to it.
    Source,
}

/// Classify a non-success peer response (#4921).
///
/// Only a 400 or 409 whose body names a checksum mismatch, an occupied
/// immutable path or a refused delete of a released artifact, and a 403, 413
/// or 507 whose body names a storage-quota refusal (a receiver answers 403
/// since 1.12, older ones 413 or 507), are item rejections. Every
/// other status, including a 409 for a chunk still in progress, stays a peer
/// failure so it backs off and retries as before.
///
/// The released-delete and quota refusals are what a receiver answers when
/// the peer key is not an administrator's token (#5455): it then replicates
/// as an ordinary writer. Counting them against the peer would back off
/// every other delivery to it.
pub(crate) fn failure_scope_for_peer_response(status: u16, body: &str) -> FailureScope {
    let body = body.to_ascii_lowercase();
    if status == 400 && body.contains("manifest_blob_unknown") {
        return FailureScope::Source;
    }
    let item = match status {
        400 | 409 => {
            body.contains("checksum mismatch")
                || body.contains("already exists and is immutable")
                || body.contains("cannot delete an immutable/released artifact")
        }
        403 | 413 | 507 => {
            body.contains("storage quota exceeded")
                || body.contains("\"code\":\"quota_exceeded\"")
                || body.contains("\"code\":\"storage_quota_exceeded\"")
        }
        _ => false,
    };
    if item {
        FailureScope::Item
    } else {
        FailureScope::Peer
    }
}

/// True for a protobuf `_labels` row written before #4889: it has no stored
/// document, only an inline label map in `artifact_metadata`.
fn is_legacy_protobuf_label_index(task: &TaskRow) -> bool {
    task.task_type == "push"
        && task.artifact_metadata_format.as_deref() == Some("protobuf")
        && task
            .artifact_path
            .trim_end_matches('/')
            .ends_with("/_labels")
        && (task.artifact_size == 0
            || task.checksum_sha256.trim() == "none"
            || task.storage_key == task.artifact_path)
}

/// Rebuild and persist the label document for a pre-#4889 `_labels` row.
///
/// The old row stored only `{"labels": {...}}` in `artifact_metadata`. Render
/// it into content-addressed storage, stamp the #4916 revision if absent, and
/// point the row at the bytes so the normal transfer can send them. Returns
/// the repaired projection, or `None` when the row needs no repair or cannot
/// be reconstructed (the transfer then runs unchanged).
async fn repair_legacy_protobuf_label_index(
    db: &StorePool,
    storage_registry: &StorageRegistry,
    task: &TaskRow,
) -> Option<TaskRow> {
    use sha2::{Digest, Sha256};

    if !is_legacy_protobuf_label_index(task) {
        return None;
    }
    let mut metadata = task.artifact_metadata.clone()?;
    if metadata
        .get("labels")
        .and_then(serde_json::Value::as_object)
        .is_none()
    {
        tracing::warn!(
            "Cannot rebuild the label document of '{}' (task {}): metadata has no labels map",
            task.artifact_path,
            task.id
        );
        return None;
    }
    if metadata
        .get("revision")
        .and_then(serde_json::Value::as_i64)
        .is_none()
    {
        if let Some(object) = metadata.as_object_mut() {
            object.insert("revision".to_string(), serde_json::json!(1));
        }
    }
    let bytes = match serde_json::to_vec(&metadata) {
        Ok(bytes) => bytes,
        Err(e) => {
            tracing::warn!(
                "Cannot serialize the label document of '{}' (task {}): {e}",
                task.artifact_path,
                task.id
            );
            return None;
        }
    };
    let size_bytes = bytes.len() as i64;
    let checksum_sha256 = format!("{:x}", Sha256::digest(&bytes));
    let storage_key = crate::services::artifact_service::ArtifactService::storage_key_from_checksum(
        &checksum_sha256,
    );
    let storage = match storage_for_task(storage_registry, task) {
        Ok(storage) => storage,
        Err(e) => {
            tracing::warn!(
                "Cannot resolve storage for the label document of '{}' (task {}): {e}",
                task.artifact_path,
                task.id
            );
            return None;
        }
    };
    if let Err(e) = storage.put(&storage_key, bytes::Bytes::from(bytes)).await {
        tracing::warn!(
            "Cannot store the rebuilt label document of '{}' (task {}): {e}",
            task.artifact_path,
            task.id
        );
        return None;
    }

    let mut tx = match db.begin().await {
        Ok(tx) => tx,
        Err(e) => {
            tracing::warn!(
                "Cannot start the label repair transaction for '{}' (task {}): {e}",
                task.artifact_path,
                task.id
            );
            return None;
        }
    };
    let row_repaired = match arsenal_store::query(
        "UPDATE artifacts \
         SET size_bytes = $2, checksum_sha256 = $3, storage_key = $4, \
             content_type = 'application/json' \
         WHERE id = $1 \
           AND (size_bytes = 0 OR checksum_sha256 = 'none' OR storage_key = path)",
    )
    .bind(task.artifact_id)
    .bind(size_bytes)
    .bind(&checksum_sha256)
    .bind(&storage_key)
    .execute(&mut *tx)
    .await
    {
        Ok(result) => result.rows_affected() == 1,
        Err(e) => {
            tracing::warn!(
                "Cannot point the label row '{}' at its rebuilt document (task {}): {e}",
                task.artifact_path,
                task.id
            );
            return None;
        }
    };
    if !row_repaired {
        // Another worker repaired or rewrote the row first; do not clobber its
        // metadata with this projection. The next pass re-reads the row. The
        // object is content-addressed and may already be the winner's, so it
        // is not deleted here.
        tracing::info!(
            "Label row '{}' changed before its repair committed; leaving it to the next pass",
            task.artifact_path
        );
        return None;
    }
    if let Err(e) = arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'protobuf', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET \
             format = EXCLUDED.format, metadata = EXCLUDED.metadata",
    )
    .bind(task.artifact_id)
    .bind(&metadata)
    .execute(&mut *tx)
    .await
    {
        tracing::warn!(
            "Cannot store the rebuilt label metadata for '{}' (task {}): {e}",
            task.artifact_path,
            task.id
        );
        return None;
    }
    if let Err(e) = tx.commit().await {
        tracing::warn!(
            "Cannot commit the label repair for '{}' (task {}): {e}",
            task.artifact_path,
            task.id
        );
        return None;
    }
    tracing::info!(
        "Rebuilt the empty protobuf label index '{}' before push",
        task.artifact_path
    );
    Some(TaskRow {
        storage_key,
        artifact_size: size_bytes,
        checksum_sha256,
        content_type: "application/json".to_string(),
        artifact_metadata: Some(metadata),
        ..task.clone()
    })
}

/// True for a protobuf commit row written before #4921: its `checksum_sha256`
/// holds the commit digest (also the row's `version`) instead of the sha256
/// of the stored bundle.
fn is_legacy_protobuf_commit_checksum(task: &TaskRow) -> bool {
    task.task_type == "push"
        && task.artifact_metadata_format.as_deref() == Some("protobuf")
        && task.artifact_path.contains("/commits/")
        && task
            .artifact_version
            .as_deref()
            .is_some_and(|v| !v.is_empty() && v == task.checksum_sha256.trim())
}

/// Recompute and persist the real sha256 of a pre-#4921 protobuf commit row.
///
/// Returns the sha256 of the stored bytes when the row was repaired (or a
/// concurrent worker already repaired it to the same value), `None` when the
/// row needs no repair or the bytes cannot be read (the transfer then fails
/// through its normal path). The UPDATE is guarded on the old value, so it is
/// idempotent and never overwrites a newer write.
async fn repair_legacy_protobuf_commit_checksum(
    db: &StorePool,
    storage_registry: &StorageRegistry,
    task: &TaskRow,
) -> Option<String> {
    use sha2::{Digest, Sha256};

    if !is_legacy_protobuf_commit_checksum(task) {
        return None;
    }
    let bytes = match read_artifact_from_storage(storage_registry, task).await {
        Ok(bytes) => bytes,
        Err(e) => {
            tracing::warn!(
                "Cannot repair the checksum of protobuf commit '{}' (task {}): {e}",
                task.artifact_path,
                task.id
            );
            return None;
        }
    };
    let checksum = format!("{:x}", Sha256::digest(&bytes));
    if let Err(e) = arsenal_store::query(
        "UPDATE artifacts SET checksum_sha256 = $2 \
         WHERE id = $1 AND checksum_sha256 = $3",
    )
    .bind(task.artifact_id)
    .bind(&checksum)
    .bind(task.checksum_sha256.trim())
    .execute(db)
    .await
    {
        tracing::warn!(
            "Failed to store the repaired checksum of protobuf commit '{}': {e}",
            task.artifact_path
        );
    } else {
        tracing::info!(
            "Repaired the checksum of protobuf commit '{}' from its stored bytes before push",
            task.artifact_path
        );
    }
    Some(checksum)
}

/// Handle a failed transfer: mark task, apply backoff, update peer counters.
///
/// If the task has remaining retries (`retry_count < max_retries`), it is
/// marked `failed` with an incremented `retry_count`. The peer-recovery
/// reset at the top of `process_pending_tasks` will flip it back to
/// `pending` once the peer's backoff expires.
async fn handle_transfer_failure(
    db: &StorePool,
    task: &Claimed<TaskRow>,
    error_message: &str,
    retry_policy: SyncRetryPolicy,
) {
    handle_transfer_failure_scoped(db, task, error_message, retry_policy, FailureScope::Peer).await
}

/// [`handle_transfer_failure`] with an explicit [`FailureScope`].
///
/// A [`FailureScope::Source`] failure is retried on the next ticks and leaves
/// the peer alone. An [`FailureScope::Item`] failure marks the task permanently failed (the
/// peer-recovery reset skips it; a later change to the artifact row re-arms
/// it through `rearm_if_superseded` or a fresh queue) and leaves the peer's
/// `consecutive_failures` and `backoff_until` alone, so the peer's other
/// deliveries continue on the next tick.
async fn handle_transfer_failure_scoped(
    db: &StorePool,
    task: &Claimed<TaskRow>,
    error_message: &str,
    retry_policy: SyncRetryPolicy,
    scope: FailureScope,
) {
    let decision = match scope {
        FailureScope::Peer | FailureScope::Source => {
            evaluate_task_failure(task.retry_count, task.max_retries)
        }
        FailureScope::Item => RetryDecision::PermanentlyFailed {
            total_attempts: (task.retry_count + 1).max(task.max_retries),
        },
    };

    // Mark task as failed with updated retry count (owner only). If the claim
    // was lost, the current owner drives the task's fate; skip the peer
    // backoff/counter updates too so this stale worker cannot double-penalize
    // the peer for one logical attempt.
    let failed = arsenal_store::query(
        r#"
        UPDATE sync_tasks
        SET status = 'failed',
            completed_at = NOW(),
            error_message = $2,
            retry_count = $3,
            claimed_by = NULL,
            claim_token = NULL,
            claim_expires_at = NULL
        WHERE id = $1
          AND status = 'in_progress'
          AND claim_token = $4
        "#,
    )
    .bind(task.id)
    .bind(error_message)
    .bind(decision.new_retry_count())
    .bind(task.claim_token())
    .execute(db)
    .await;

    match failed {
        Ok(result) if result.rows_affected() == 1 => {}
        Ok(_) => {
            tracing::warn!(
                "Sync task {} failed here but its claim was lost (expired and recovered); \
                 skipping task/peer failure bookkeeping",
                task.id
            );
            return;
        }
        Err(e) => {
            tracing::warn!("Failed to mark sync task {} failed: {e}", task.id);
            return;
        }
    }

    if scope != FailureScope::Peer {
        tracing::warn!(
            "Sync task {} for artifact '{}' {}; not backing off the peer: {}",
            task.id,
            task.artifact_path,
            match (scope, decision.is_retriable()) {
                (FailureScope::Item, _) => "was rejected by the peer and is not retried",
                (_, true) => "could not be delivered from here and is retried",
                (_, false) => "could not be delivered from here and is out of retries",
            },
            error_message
        );
        let _ = arsenal_store::query(
            r#"
            UPDATE peer_instances
            SET
                active_transfers = GREATEST(active_transfers - 1, 0),
                transfer_failures_total = transfer_failures_total + 1,
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(task.peer_instance_id)
        .execute(db)
        .await;
        rearm_if_superseded(db, task).await;
        return;
    }

    let log_msg = format_retry_log(task.id, &decision, error_message);
    if decision.is_retriable() {
        tracing::info!("{}", log_msg);
    } else {
        tracing::warn!("{}", log_msg);
    }

    // Fetch current consecutive_failures to compute backoff.
    let consecutive: i32 = arsenal_store::query_scalar(
        "SELECT consecutive_failures FROM peer_instances WHERE id = $1",
    )
    .bind(task.peer_instance_id)
    .fetch_one(db)
    .await
    .unwrap_or(0);

    let backoff = retry_policy.calculate_backoff(consecutive);

    // Update peer instance: decrement active_transfers, bump failure counters, set backoff.
    let backed_off = arsenal_store::query(
        r#"
        UPDATE peer_instances
        SET
            active_transfers = GREATEST(active_transfers - 1, 0),
            consecutive_failures = consecutive_failures + 1,
            transfer_failures_total = transfer_failures_total + 1,
            backoff_until = $2,
            updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(task.peer_instance_id)
    .bind(Utc::now() + backoff)
    .execute(db)
    .await;
    // Unrecorded, the peer keeps the slot and gets no pause: say so.
    if let Err(e) = backed_off {
        tracing::warn!("Failed to back off peer {}: {e}", task.peer_instance_id);
    }

    // Without probes a demoted peer waits for its own heartbeat to come back
    if env_bool("PEER_HEARTBEAT_ENABLED", true) {
        if let Err(e) =
            demote_failing_peer(db, task.peer_instance_id, peer_degraded_failure_threshold()).await
        {
            tracing::warn!("Failed to demote peer {}: {e}", task.peer_instance_id);
        }
    }

    rearm_if_superseded(db, task).await;
}

/// Build the full URL for uploading an artifact to a remote peer.
pub(crate) fn build_transfer_url(
    peer_endpoint: &str,
    repository_key: &str,
    artifact_path: &str,
) -> String {
    format!(
        "{}/api/v1/repositories/{}/artifacts/{}",
        peer_endpoint.trim_end_matches('/'),
        repository_key,
        encode_artifact_path(artifact_path)
    )
}

/// Transfer URL for one task (#4916). A Maven plugin-prefix mapping must go
/// through the Maven upload route, not the generic artifact route: only the
/// Maven route recognises the `<plugins>` document and stores it at the
/// path-based key the Maven download handler reads.
fn build_transfer_url_for_task(peer_endpoint: &str, task: &TaskRow) -> String {
    if is_maven_plugin_prefix_metadata_task(task) {
        format!(
            "{}/maven/{}/{}",
            peer_endpoint.trim_end_matches('/'),
            task.repository_key,
            encode_artifact_path(&task.artifact_path)
        )
    } else {
        build_transfer_url(peer_endpoint, &task.repository_key, &task.artifact_path)
    }
}

/// Build the full URL for deleting an artifact from a remote peer.
pub(crate) fn build_delete_url(
    peer_endpoint: &str,
    repository_key: &str,
    artifact_path: &str,
) -> String {
    format!(
        "{}/api/v1/repositories/{}/artifacts/{}",
        peer_endpoint.trim_end_matches('/'),
        repository_key,
        encode_artifact_path(artifact_path)
    )
}

fn encode_artifact_path(path: &str) -> String {
    path.split('/')
        .map(percent_encode_path_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn percent_encode_path_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());

    for byte in segment.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(*byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }

    encoded
}

/// Build the URL to initialize a resumable upload session on a peer.
pub(crate) fn build_chunked_upload_session_url(peer_endpoint: &str) -> String {
    format!("{}/api/v1/uploads", peer_endpoint.trim_end_matches('/'))
}

fn build_chunked_upload_session_body(task: &TaskRow, chunk_size: i32) -> serde_json::Value {
    serde_json::json!({
        "repository_key": task.repository_key,
        "artifact_path": task.artifact_path,
        "artifact_name": task.artifact_name,
        "artifact_version": task.artifact_version,
        "artifact_metadata_format": task.artifact_metadata_format,
        "artifact_metadata": task.artifact_metadata,
        "artifact_metadata_properties": task.artifact_metadata_properties,
        "package_description": task.package_description,
        "package_metadata": task.package_metadata,
        "total_size": task.artifact_size,
        "checksum_sha256": task.checksum_sha256,
        "chunk_size": chunk_size,
        "content_type": task.content_type,
    })
}

/// Build the ordered header set for a single-request replication PUT.
///
/// Returns `(name, value)` pairs in the exact order the receiving peer's upload
/// handler expects: bearer auth, the replication marker, content type, the
/// artifact name/version/path metadata, and finally the source SHA-256 the peer
/// re-verifies against the streamed bytes. A missing artifact version is sent as
/// an empty string, matching the direct-upload contract.
fn replication_put_headers(task: &TaskRow, peer_api_key: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Authorization", format!("Bearer {}", peer_api_key)),
        (
            REPLICATION_REQUEST_HEADER,
            REPLICATION_REQUEST_VALUE.to_string(),
        ),
        ("Content-Type", task.content_type.clone()),
        ("X-Artifact-Name", task.artifact_name.clone()),
        (
            "X-Artifact-Version",
            task.artifact_version.clone().unwrap_or_default(),
        ),
        ("X-Artifact-Path", task.artifact_path.clone()),
        (CHECKSUM_SHA256_HEADER, task.checksum_sha256.clone()),
    ]
}

/// Extract the resumable upload session id from a peer's init response body.
///
/// The peer returns a JSON object containing a `session_id` string field. This
/// returns `None` when the field is absent, not a string, or not a valid UUID —
/// in every one of those cases the caller treats the init as failed.
pub(crate) fn parse_chunked_session_id(session: &serde_json::Value) -> Option<Uuid> {
    session["session_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
}

/// Decide whether a peer's response to a replicated delete counts as success.
///
/// Any 2xx status is success. `404 Not Found` is also treated as success because
/// the artifact may already be absent on the peer (idempotent delete); retrying
/// would never make it "more deleted".
pub(crate) fn delete_response_is_success(status: u16) -> bool {
    (200..300).contains(&status) || status == 404
}

/// Placeholder used when a peer's HTTP error response body cannot be read.
///
/// Shared by every transfer path so a network error while reading the body of
/// an already-failed response never masks the original status code.
pub(crate) fn unreadable_response_body() -> String {
    "<unreadable>".to_string()
}

/// Build the error message for a peer that returned a non-success status during
/// replication, in the form `"<action> <status>: <body>"`.
///
/// `action` describes the replication step that failed (e.g.
/// `"Remote peer returned"` or `"Chunked upload init returned"`).
pub(crate) fn format_peer_response_failure(action: &str, status: u16, body: &str) -> String {
    format!("{action} {status}: {body}")
}

/// Build the URL to upload one chunk to a resumable upload session.
pub(crate) fn build_chunked_upload_chunk_url(peer_endpoint: &str, session_id: &Uuid) -> String {
    format!(
        "{}/api/v1/uploads/{}",
        peer_endpoint.trim_end_matches('/'),
        session_id
    )
}

/// Build the URL to finalize a resumable upload session.
pub(crate) fn build_chunked_upload_complete_url(peer_endpoint: &str, session_id: &Uuid) -> String {
    format!(
        "{}/api/v1/uploads/{}/complete",
        peer_endpoint.trim_end_matches('/'),
        session_id
    )
}

/// Build the RFC 9110 byte range header for one chunk.
pub(crate) fn build_content_range(byte_offset: i64, byte_length: i32, total_size: i64) -> String {
    let end = byte_offset + byte_length as i64 - 1;
    format!("bytes {}-{}/{}", byte_offset, end, total_size)
}

async fn cancel_chunked_upload_session(
    client: &reqwest::Client,
    peer_endpoint: &str,
    peer_api_key: &str,
    session_id: &Uuid,
) {
    let url = build_chunked_upload_chunk_url(peer_endpoint, session_id);
    if let Err(e) = client
        .delete(&url)
        .header("Authorization", format!("Bearer {}", peer_api_key))
        .header(REPLICATION_REQUEST_HEADER, REPLICATION_REQUEST_VALUE)
        .send()
        .await
    {
        tracing::warn!(
            session_id = %session_id,
            error = %e,
            "Failed to cancel remote chunked upload session after transfer error"
        );
    }
}

/// Read the configured chunked transfer threshold from `SYNC_CHUNKED_THRESHOLD_BYTES`,
/// falling back to `DEFAULT_CHUNKED_THRESHOLD_BYTES` (100 MB).
pub(crate) fn chunked_threshold_bytes() -> i64 {
    std::env::var("SYNC_CHUNKED_THRESHOLD_BYTES")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(DEFAULT_CHUNKED_THRESHOLD_BYTES)
}

/// Read the configured chunk size from `SYNC_CHUNK_SIZE_BYTES`,
/// falling back to `DEFAULT_SYNC_CHUNK_SIZE_BYTES` (50 MB).
pub(crate) fn sync_chunk_size_bytes() -> i32 {
    std::env::var("SYNC_CHUNK_SIZE_BYTES")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(DEFAULT_SYNC_CHUNK_SIZE_BYTES)
}

/// Decide whether a given artifact size should use chunked transfer.
pub(crate) fn should_use_chunked_transfer(artifact_size: i64, threshold: i64) -> bool {
    artifact_size >= threshold
}

fn task_has_replication_metadata(task: &TaskRow) -> bool {
    (task.artifact_metadata_format.is_some() && task.artifact_metadata.is_some())
        || task.package_description.is_some()
        || task.package_metadata.is_some()
}

/// True for a Maven group-level plugin-prefix document (#4916). Unlike other
/// metadata-carrying tasks it must travel through the receiver's Maven upload
/// route as a single PUT: that route recognises the `<plugins>` document and
/// stores it at the path-based key with a row, which the generic chunked
/// completion cannot do.
fn is_maven_plugin_prefix_metadata_task(task: &TaskRow) -> bool {
    task.artifact_metadata_format.as_deref() == Some("maven")
        && task
            .artifact_metadata
            .as_ref()
            .and_then(|metadata| metadata.get("pluginPrefixMetadata"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

fn should_use_chunked_transfer_for_task(task: &TaskRow, threshold: i64) -> bool {
    if is_maven_plugin_prefix_metadata_task(task) {
        return false;
    }
    should_use_chunked_transfer(task.artifact_size, threshold)
        || task_has_replication_metadata(task)
}

/// Compute the list of (chunk_index, byte_offset, byte_length) for a given
/// total size and chunk size.
pub(crate) fn compute_chunk_ranges(total_size: i64, chunk_size: i32) -> Vec<(i32, i64, i32)> {
    if total_size <= 0 || chunk_size <= 0 {
        return vec![];
    }
    let total_chunks = ((total_size as f64) / (chunk_size as f64)).ceil() as i32;
    (0..total_chunks)
        .map(|i| {
            let byte_offset = (i as i64) * (chunk_size as i64);
            let byte_length = if i == total_chunks - 1 {
                (total_size - byte_offset) as i32
            } else {
                chunk_size
            };
            (i, byte_offset, byte_length)
        })
        .collect()
}

/// Compute the number of available transfer slots for a peer.
/// Returns 0 or negative if the peer is at or over capacity.
pub(crate) fn compute_available_slots(
    concurrent_transfers_limit: Option<i32>,
    active_transfers: i32,
) -> i32 {
    let max_concurrent = concurrent_transfers_limit.unwrap_or(5);
    max_concurrent - active_transfers
}

// ── Pure helper functions ───────────────────────────────────────────────────

/// Check if an artifact name/version matches the replication filter.
/// Returns true if the artifact should be replicated.
///
/// The filter is a JSON object with optional `include_patterns` and
/// `exclude_patterns` arrays.  When `include_patterns` is non-empty, at least
/// one pattern must match.  Any matching `exclude_patterns` entry rejects the
/// artifact.  A `None` filter (or null JSON) means replicate everything.
fn matches_replication_filter(
    artifact_identifier: &str,
    filter: Option<&serde_json::Value>,
) -> bool {
    let filter = match filter {
        Some(f) => f,
        None => return true, // No filter = replicate everything
    };

    // Check include patterns (if specified, at least one must match).
    if let Some(includes) = filter.get("include_patterns").and_then(|v| v.as_array()) {
        if !includes.is_empty() {
            let mut any_match = false;
            for pattern in includes {
                if let Some(pat_str) = pattern.as_str() {
                    match regex::Regex::new(pat_str) {
                        Ok(re) => {
                            if re.is_match(artifact_identifier) {
                                any_match = true;
                                break;
                            }
                        }
                        Err(e) => {
                            tracing::warn!("Invalid replication filter regex '{}': {}", pat_str, e);
                            return false;
                        }
                    }
                }
            }
            if !any_match {
                return false;
            }
        }
    }

    // Check exclude patterns (if any match, exclude).
    if let Some(excludes) = filter.get("exclude_patterns").and_then(|v| v.as_array()) {
        for pattern in excludes {
            if let Some(pat_str) = pattern.as_str() {
                match regex::Regex::new(pat_str) {
                    Ok(re) => {
                        if re.is_match(artifact_identifier) {
                            return false;
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Invalid replication filter regex '{}': {}", pat_str, e);
                    }
                }
            }
        }
    }

    true
}

/// Calculate backoff duration from consecutive failure count using the default
/// retry policy.
pub fn calculate_backoff(consecutive_failures: i32) -> Duration {
    SyncRetryPolicy::from_env().calculate_backoff(consecutive_failures)
}

pub(crate) fn calculate_configured_backoff(
    consecutive_failures: i32,
    base_secs: u64,
    max_secs: u64,
) -> Duration {
    let failures = consecutive_failures.max(0) as u32;
    let capped_base = base_secs.max(1);
    let capped_max = max_secs.max(1);
    let secs = std::cmp::min(
        capped_max,
        capped_base.saturating_mul(2u64.saturating_pow(failures)),
    );
    Duration::from_secs(secs)
}

/// Check whether a given time falls within a sync window.
///
/// Handles windows that wrap past midnight (e.g. 22:00 - 06:00).
pub fn is_within_sync_window(start: NaiveTime, end: NaiveTime, now: NaiveTime) -> bool {
    if start <= end {
        // Same-day window: e.g. 02:00 - 06:00
        now >= start && now < end
    } else {
        // Overnight window: e.g. 22:00 - 06:00
        now >= start || now < end
    }
}

/// Parse a timezone string into a UTC offset in seconds.
///
/// Supports:
///   - `"UTC"` → 0
///   - Fixed offsets: `"+05:30"`, `"-08:00"`, `"+0530"`, `"-0800"`
///   - IANA-style common abbreviations as best-effort:
///     `"EST"` → -5h, `"PST"` → -8h, `"CET"` → +1h, etc.
///
/// Falls back to 0 (UTC) for unrecognized values.
fn parse_utc_offset_secs(tz: &str) -> i64 {
    let tz = tz.trim();

    if tz.eq_ignore_ascii_case("UTC") || tz.eq_ignore_ascii_case("GMT") {
        return 0;
    }

    // Try parsing fixed offset like "+05:30", "-08:00", "+0530", "-0800"
    if tz.starts_with('+') || tz.starts_with('-') {
        let sign: i64 = if tz.starts_with('-') { -1 } else { 1 };
        let digits = &tz[1..];
        let (hours, minutes) = if digits.contains(':') {
            let parts: Vec<&str> = digits.split(':').collect();
            if parts.len() == 2 {
                (
                    parts[0].parse::<i64>().unwrap_or(0),
                    parts[1].parse::<i64>().unwrap_or(0),
                )
            } else {
                return 0;
            }
        } else if digits.len() == 4 {
            (
                digits[..2].parse::<i64>().unwrap_or(0),
                digits[2..].parse::<i64>().unwrap_or(0),
            )
        } else {
            return 0;
        };
        return sign * (hours * 3600 + minutes * 60);
    }

    // Common abbreviations (best-effort).
    match tz.to_uppercase().as_str() {
        "EST" => -5 * 3600,
        "EDT" => -4 * 3600,
        "CST" => -6 * 3600,
        "CDT" => -5 * 3600,
        "MST" => -7 * 3600,
        "MDT" => -6 * 3600,
        "PST" => -8 * 3600,
        "PDT" => -7 * 3600,
        "CET" => 3600,
        "CEST" => 2 * 3600,
        "EET" => 2 * 3600,
        "EEST" => 3 * 3600,
        "IST" => 5 * 3600 + 1800,
        "JST" => 9 * 3600,
        "AEST" => 10 * 3600,
        "AEDT" => 11 * 3600,
        "NZST" => 12 * 3600,
        "NZDT" => 13 * 3600,
        _ => {
            tracing::warn!(
                "Unrecognized timezone '{}', defaulting to UTC for sync window",
                tz
            );
            0
        }
    }
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::repo_selector_service::RepoSelector;
    use crate::services::sync_policy_service::{
        ArtifactFilter, CreateSyncPolicyRequest, PeerSelector, SyncPolicyService,
    };
    use bytes::Bytes;
    use chrono::NaiveTime;
    use futures::stream::BoxStream;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::time::Duration;

    struct RangeRecordingBackend {
        data: Bytes,
        range_calls: Mutex<Vec<(String, u64, usize)>>,
        stream_calls: AtomicUsize,
    }

    impl RangeRecordingBackend {
        fn new(data: &'static [u8]) -> Self {
            Self {
                data: Bytes::from_static(data),
                range_calls: Mutex::new(Vec::new()),
                stream_calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait::async_trait]
    impl crate::storage::StorageBackend for RangeRecordingBackend {
        async fn put(&self, _key: &str, _content: Bytes) -> crate::error::Result<()> {
            Ok(())
        }

        async fn get(&self, _key: &str) -> crate::error::Result<Bytes> {
            Ok(self.data.clone())
        }

        async fn exists(&self, _key: &str) -> crate::error::Result<bool> {
            Ok(true)
        }

        async fn delete(&self, _key: &str) -> crate::error::Result<()> {
            Ok(())
        }

        async fn get_stream(
            &self,
            _key: &str,
        ) -> crate::error::Result<BoxStream<'static, crate::error::Result<Bytes>>> {
            self.stream_calls.fetch_add(1, Ordering::SeqCst);
            Err(crate::error::AppError::Storage(
                "get_stream should not be used for chunk reads".to_string(),
            ))
        }

        async fn get_range(
            &self,
            key: &str,
            offset: u64,
            length: usize,
        ) -> crate::error::Result<Bytes> {
            self.range_calls
                .lock()
                .unwrap()
                .push((key.to_string(), offset, length));

            let start = offset as usize;
            if start >= self.data.len() {
                return Ok(Bytes::new());
            }

            let end = start.saturating_add(length).min(self.data.len());
            Ok(self.data.slice(start..end))
        }
        async fn put_stream(
            &self,
            key: &str,
            stream: futures::stream::BoxStream<'static, crate::error::Result<bytes::Bytes>>,
        ) -> crate::error::Result<crate::storage::PutStreamResult> {
            crate::storage::buffered_put_stream_fallback(self, key, stream).await
        }
    }

    fn test_task(storage_backend: &str) -> TaskRow {
        TaskRow {
            id: Uuid::new_v4(),
            peer_instance_id: Uuid::new_v4(),
            artifact_id: Some(Uuid::new_v4()),
            priority: 0,
            storage_key: "object-key".to_string(),
            artifact_size: 26,
            artifact_name: "artifact.bin".to_string(),
            artifact_version: None,
            artifact_path: "path/artifact.bin".to_string(),
            artifact_metadata_format: None,
            artifact_metadata: None,
            artifact_metadata_properties: None,
            package_description: None,
            package_metadata: None,
            repository_key: "repo".to_string(),
            repository_id: Some(Uuid::new_v4()),
            repository_storage_backend: storage_backend.to_string(),
            repository_storage_path: String::new(),
            content_type: "application/octet-stream".to_string(),
            checksum_sha256: "source-sha256".to_string(),
            task_type: "push".to_string(),
            replication_filter: None,
            retry_count: 0,
            max_retries: DEFAULT_MAX_RETRIES,
        }
    }

    #[tokio::test]
    async fn test_read_artifact_chunk_uses_storage_range_read() {
        let backend = Arc::new(RangeRecordingBackend::new(b"abcdefghijklmnopqrstuvwxyz"));
        let mut backends: HashMap<String, Arc<dyn crate::storage::StorageBackend>> = HashMap::new();
        backends.insert("s3-peer".to_string(), backend.clone());
        let registry = StorageRegistry::new(backends, "s3-peer".to_string());
        let task = test_task("s3-peer");

        let chunk = read_artifact_chunk_from_storage(&registry, &task, 5, 8)
            .await
            .unwrap();

        assert_eq!(chunk, b"fghijklm");
        assert_eq!(
            *backend.range_calls.lock().unwrap(),
            vec![("object-key".to_string(), 5, 8)]
        );
        assert_eq!(backend.stream_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn test_read_artifact_chunk_rejects_short_range_read() {
        let backend = Arc::new(RangeRecordingBackend::new(b"abcdefghijklmnopqrstuvwxyz"));
        let mut backends: HashMap<String, Arc<dyn crate::storage::StorageBackend>> = HashMap::new();
        backends.insert("s3-peer".to_string(), backend);
        let registry = StorageRegistry::new(backends, "s3-peer".to_string());
        let task = test_task("s3-peer");

        let err = read_artifact_chunk_from_storage(&registry, &task, 24, 4)
            .await
            .unwrap_err();

        assert!(err.contains("Failed to read complete chunk"));
        assert!(err.contains("got=2"));
    }

    #[test]
    fn test_replication_upload_checksum_header_matches_put_handler() {
        assert_eq!(CHECKSUM_SHA256_HEADER, "x-checksum-sha256");
    }

    /// Storage backend whose reads always fail, used to exercise the storage
    /// error-handling branches in the transfer path without a real backend.
    struct FailingReadBackend;

    #[async_trait::async_trait]
    impl crate::storage::StorageBackend for FailingReadBackend {
        async fn put(&self, _key: &str, _content: Bytes) -> crate::error::Result<()> {
            Ok(())
        }

        async fn get(&self, _key: &str) -> crate::error::Result<Bytes> {
            Err(crate::error::AppError::Storage("boom-get".to_string()))
        }

        async fn exists(&self, _key: &str) -> crate::error::Result<bool> {
            Ok(true)
        }

        async fn delete(&self, _key: &str) -> crate::error::Result<()> {
            Ok(())
        }

        async fn get_stream(
            &self,
            _key: &str,
        ) -> crate::error::Result<BoxStream<'static, crate::error::Result<Bytes>>> {
            Err(crate::error::AppError::Storage("boom-stream".to_string()))
        }

        async fn get_range(
            &self,
            _key: &str,
            _offset: u64,
            _length: usize,
        ) -> crate::error::Result<Bytes> {
            Err(crate::error::AppError::Storage("boom-range".to_string()))
        }
        async fn put_stream(
            &self,
            key: &str,
            stream: futures::stream::BoxStream<'static, crate::error::Result<bytes::Bytes>>,
        ) -> crate::error::Result<crate::storage::PutStreamResult> {
            crate::storage::buffered_put_stream_fallback(self, key, stream).await
        }
    }

    fn registry_with(
        name: &str,
        backend: Arc<dyn crate::storage::StorageBackend>,
    ) -> StorageRegistry {
        let mut backends: HashMap<String, Arc<dyn crate::storage::StorageBackend>> = HashMap::new();
        backends.insert(name.to_string(), backend);
        StorageRegistry::new(backends, name.to_string())
    }

    #[test]
    fn test_storage_for_task_resolves_registered_backend() {
        let registry = registry_with("s3-peer", Arc::new(FailingReadBackend));
        let task = test_task("s3-peer");
        assert!(storage_for_task(&registry, &task).is_ok());
    }

    #[test]
    fn test_storage_for_task_reports_unresolvable_backend() {
        let registry = registry_with("s3-peer", Arc::new(FailingReadBackend));
        let task = test_task("does-not-exist");
        let err = match storage_for_task(&registry, &task) {
            Ok(_) => panic!("expected unresolvable backend to error"),
            Err(e) => e,
        };
        assert!(err.contains("Failed to resolve storage backend"));
        assert!(err.contains("does-not-exist"));
    }

    #[tokio::test]
    async fn test_read_artifact_from_storage_success() {
        let backend = Arc::new(RangeRecordingBackend::new(b"hello-world"));
        let registry = registry_with("s3-peer", backend);
        let task = test_task("s3-peer");

        let bytes = read_artifact_from_storage(&registry, &task).await.unwrap();
        assert_eq!(bytes, b"hello-world");
    }

    #[tokio::test]
    async fn test_read_artifact_from_storage_reports_backend_error() {
        let registry = registry_with("s3-peer", Arc::new(FailingReadBackend));
        let task = test_task("s3-peer");

        let err = read_artifact_from_storage(&registry, &task)
            .await
            .unwrap_err();
        assert!(err.contains("Failed to read"));
        assert!(err.contains("boom-get"));
    }

    #[tokio::test]
    async fn test_read_artifact_chunk_zero_length_short_circuits_without_backend_call() {
        let registry = registry_with("s3-peer", Arc::new(FailingReadBackend));
        let task = test_task("s3-peer");

        // A zero-length chunk must return empty bytes without ever touching the
        // backend (which would otherwise error).
        let chunk = read_artifact_chunk_from_storage(&registry, &task, 0, 0)
            .await
            .unwrap();
        assert!(chunk.is_empty());
    }

    #[tokio::test]
    async fn test_read_artifact_chunk_reports_backend_range_error() {
        let registry = registry_with("s3-peer", Arc::new(FailingReadBackend));
        let task = test_task("s3-peer");

        let err = read_artifact_chunk_from_storage(&registry, &task, 5, 8)
            .await
            .unwrap_err();
        assert!(err.contains("Failed to read range"));
        assert!(err.contains("boom-range"));
    }

    #[test]
    fn test_delete_response_is_success_status_boundaries() {
        // 199 is below the 2xx range; 300 is above it; both must be failures.
        assert!(!delete_response_is_success(199));
        assert!(!delete_response_is_success(300));
        // 299 is the inclusive top of the 2xx range.
        assert!(delete_response_is_success(299));
        // 403/410 are ordinary failures even though they are "not present"-ish.
        assert!(!delete_response_is_success(410));
    }

    #[test]
    fn test_format_peer_response_failure_preserves_multiline_body() {
        let body = "line1\nline2";
        let msg = format_peer_response_failure("Remote peer returned", 422, body);
        assert!(msg.starts_with("Remote peer returned 422: "));
        assert!(msg.ends_with("line1\nline2"));
    }

    // ── replication_put_headers ──────────────────────────────────────────

    #[test]
    fn test_replication_put_headers_order_and_values() {
        let mut task = test_task("s3-peer");
        task.content_type = "application/zip".to_string();
        task.artifact_name = "pkg.bin".to_string();
        task.artifact_version = Some("1.2.3".to_string());
        task.artifact_path = "a/b/pkg.bin".to_string();
        task.checksum_sha256 = "deadbeef".to_string();

        let headers = replication_put_headers(&task, "secret-key");

        assert_eq!(
            headers,
            vec![
                ("Authorization", "Bearer secret-key".to_string()),
                (REPLICATION_REQUEST_HEADER, "true".to_string()),
                ("Content-Type", "application/zip".to_string()),
                ("X-Artifact-Name", "pkg.bin".to_string()),
                ("X-Artifact-Version", "1.2.3".to_string()),
                ("X-Artifact-Path", "a/b/pkg.bin".to_string()),
                (CHECKSUM_SHA256_HEADER, "deadbeef".to_string()),
            ]
        );
    }

    #[test]
    fn test_replication_put_headers_missing_version_sends_empty_string() {
        let mut task = test_task("s3-peer");
        task.artifact_version = None;

        let headers = replication_put_headers(&task, "k");
        let version = headers
            .iter()
            .find(|(name, _)| *name == "X-Artifact-Version")
            .map(|(_, value)| value.clone());
        assert_eq!(version, Some(String::new()));
    }

    // ── parse_chunked_session_id ─────────────────────────────────────────

    #[test]
    fn test_parse_chunked_session_id_accepts_valid_uuid() {
        let id = Uuid::new_v4();
        let body = serde_json::json!({ "session_id": id.to_string() });
        assert_eq!(parse_chunked_session_id(&body), Some(id));
    }

    #[test]
    fn test_parse_chunked_session_id_rejects_missing_field() {
        let body = serde_json::json!({ "other": "value" });
        assert_eq!(parse_chunked_session_id(&body), None);
    }

    #[test]
    fn test_parse_chunked_session_id_rejects_non_string_field() {
        let body = serde_json::json!({ "session_id": 1234 });
        assert_eq!(parse_chunked_session_id(&body), None);
    }

    #[test]
    fn test_parse_chunked_session_id_rejects_malformed_uuid() {
        let body = serde_json::json!({ "session_id": "not-a-uuid" });
        assert_eq!(parse_chunked_session_id(&body), None);
    }

    #[test]
    fn test_parse_chunked_session_id_rejects_null_and_non_object() {
        let null_field = serde_json::json!({ "session_id": serde_json::Value::Null });
        assert_eq!(parse_chunked_session_id(&null_field), None);

        let array_body = serde_json::json!(["session_id"]);
        assert_eq!(parse_chunked_session_id(&array_body), None);
    }

    #[test]
    fn test_parse_chunked_session_id_accepts_hyphenated_uuid_roundtrip() {
        let id = Uuid::parse_str("123e4567-e89b-12d3-a456-426614174000").unwrap();
        let body = serde_json::json!({ "session_id": "123e4567-e89b-12d3-a456-426614174000" });
        assert_eq!(parse_chunked_session_id(&body), Some(id));
    }

    // ── chunk reads at multiple offsets ──────────────────────────────────

    #[tokio::test]
    async fn test_read_artifact_chunk_reads_distinct_offsets() {
        let backend = Arc::new(RangeRecordingBackend::new(b"0123456789"));
        let registry = registry_with("s3-peer", backend.clone());
        let task = test_task("s3-peer");

        let head = read_artifact_chunk_from_storage(&registry, &task, 0, 4)
            .await
            .unwrap();
        assert_eq!(head, b"0123");

        let tail = read_artifact_chunk_from_storage(&registry, &task, 6, 4)
            .await
            .unwrap();
        assert_eq!(tail, b"6789");

        let calls = backend.range_calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![
                ("object-key".to_string(), 0, 4),
                ("object-key".to_string(), 6, 4),
            ]
        );
    }

    #[test]
    fn test_build_chunked_upload_session_body_serializes_absent_version_as_null() {
        let mut task = test_task("filesystem");
        task.artifact_version = None;

        let body = build_chunked_upload_session_body(&task, 1_024);
        assert!(body["artifact_version"].is_null());
        assert_eq!(body["chunk_size"], 1_024);
        assert_eq!(body["total_size"], task.artifact_size);
        assert_eq!(body["checksum_sha256"], task.checksum_sha256);
    }

    // ── delete_response_is_success ───────────────────────────────────────

    #[test]
    fn test_delete_response_is_success_for_2xx() {
        assert!(delete_response_is_success(200));
        assert!(delete_response_is_success(202));
        assert!(delete_response_is_success(299));
    }

    #[test]
    fn test_delete_response_is_success_treats_404_as_idempotent() {
        assert!(delete_response_is_success(404));
    }

    #[test]
    fn test_delete_response_is_success_rejects_other_errors() {
        assert!(!delete_response_is_success(400));
        assert!(!delete_response_is_success(403));
        assert!(!delete_response_is_success(409));
        assert!(!delete_response_is_success(500));
        assert!(!delete_response_is_success(503));
    }

    // ── peer failure message helpers ─────────────────────────────────────

    #[test]
    fn test_unreadable_response_body_placeholder() {
        assert_eq!(unreadable_response_body(), "<unreadable>");
    }

    #[test]
    fn test_format_peer_response_failure_includes_status_and_body() {
        assert_eq!(
            format_peer_response_failure("Remote peer returned", 500, "boom"),
            "Remote peer returned 500: boom"
        );
    }

    #[test]
    fn test_format_peer_response_failure_supports_dynamic_action() {
        assert_eq!(
            format_peer_response_failure("Chunk 3 upload returned", 409, "conflict"),
            "Chunk 3 upload returned 409: conflict"
        );
    }

    #[test]
    fn test_format_peer_response_failure_with_empty_body() {
        assert_eq!(
            format_peer_response_failure("Chunked upload init returned", 502, ""),
            "Chunked upload init returned 502: "
        );
    }

    // ── calculate_backoff ───────────────────────────────────────────────

    #[test]
    fn test_backoff_zero_failures() {
        // Default policy retries every five minutes.
        let d = calculate_backoff(0);
        assert_eq!(d, Duration::from_secs(300));
    }

    #[test]
    fn test_backoff_one_failure() {
        // Default base and max are both 300s, so there is no ramp-up.
        let d = calculate_backoff(1);
        assert_eq!(d, Duration::from_secs(300));
    }

    #[test]
    fn test_backoff_two_failures() {
        let d = calculate_backoff(2);
        assert_eq!(d, Duration::from_secs(300));
    }

    #[test]
    fn test_backoff_three_failures() {
        let d = calculate_backoff(3);
        assert_eq!(d, Duration::from_secs(300));
    }

    #[test]
    fn test_backoff_four_failures() {
        let d = calculate_backoff(4);
        assert_eq!(d, Duration::from_secs(300));
    }

    #[test]
    fn test_backoff_five_failures_capped() {
        let d = calculate_backoff(5);
        assert_eq!(d, Duration::from_secs(300));
    }

    #[test]
    fn test_backoff_large_failures_capped() {
        // Should never exceed 300s regardless of failure count.
        let d = calculate_backoff(100);
        assert_eq!(d, Duration::from_secs(300));
    }

    #[test]
    fn test_backoff_negative_failures_treated_as_zero() {
        // Negative shouldn't happen but handle gracefully.
        let d = calculate_backoff(-1);
        assert_eq!(d, Duration::from_secs(300));
    }

    #[test]
    fn test_configured_backoff_can_use_old_exponential_shape() {
        assert_eq!(
            calculate_configured_backoff(0, 10, 300),
            Duration::from_secs(10)
        );
        assert_eq!(
            calculate_configured_backoff(1, 10, 300),
            Duration::from_secs(20)
        );
        assert_eq!(
            calculate_configured_backoff(4, 10, 300),
            Duration::from_secs(160)
        );
        assert_eq!(
            calculate_configured_backoff(5, 10, 300),
            Duration::from_secs(300)
        );
    }

    // ── env parsing helpers ─────────────────────────────────────────────

    #[test]
    fn test_env_bool_parses_truthy_and_falsey() {
        let key = "SYNC_TEST_ENV_BOOL_TRUTHY";
        for v in ["1", "true", "TRUE", "yes", "on"] {
            std::env::set_var(key, v);
            assert!(env_bool(key, false), "{v} should be true");
        }
        for v in ["0", "false", "no", "off"] {
            std::env::set_var(key, v);
            assert!(!env_bool(key, true), "{v} should be false");
        }
        std::env::remove_var(key);
    }

    #[test]
    fn test_env_bool_falls_back_on_unset_and_garbage() {
        let key = "SYNC_TEST_ENV_BOOL_FALLBACK";
        std::env::remove_var(key);
        assert!(env_bool(key, true));
        assert!(!env_bool(key, false));
        std::env::set_var(key, "maybe");
        assert!(env_bool(key, true));
        std::env::remove_var(key);
    }

    #[test]
    fn test_env_u64_min_clamps_and_defaults() {
        let key = "SYNC_TEST_ENV_U64";
        std::env::remove_var(key);
        // Unset -> default, but never below min.
        assert_eq!(env_u64_min(key, 5, 10), 10);
        assert_eq!(env_u64_min(key, 50, 10), 50);
        std::env::set_var(key, "3");
        assert_eq!(env_u64_min(key, 50, 10), 10); // parsed value clamped up to min
        std::env::set_var(key, "100");
        assert_eq!(env_u64_min(key, 50, 10), 100);
        std::env::set_var(key, "notanumber");
        assert_eq!(env_u64_min(key, 50, 10), 50); // garbage -> default
        std::env::remove_var(key);
    }

    #[test]
    fn test_env_i32_min_clamps_and_defaults() {
        let key = "SYNC_TEST_ENV_I32";
        std::env::remove_var(key);
        assert_eq!(env_i32_min(key, 3, 1), 3);
        std::env::set_var(key, "0");
        assert_eq!(env_i32_min(key, 3, 1), 1); // clamped up to min
        std::env::set_var(key, "9");
        assert_eq!(env_i32_min(key, 3, 1), 9);
        std::env::set_var(key, "nope");
        assert_eq!(env_i32_min(key, 3, 1), 3);
        std::env::remove_var(key);
    }

    // ── SyncRetryPolicy ─────────────────────────────────────────────────

    #[test]
    fn test_sync_retry_policy_default_is_flat_300s() {
        // The default backoff is flat 300s: base == max == 300, so every
        // attempt waits the full window (the changelog-flagged behavior
        // change from exponential to flat).
        for var in [
            "SYNC_TASK_RETRY_BACKOFF_MAX_SECS",
            "SYNC_TASK_RETRY_BACKOFF_BASE_SECS",
            "SYNC_TASK_MAX_RETRIES",
        ] {
            std::env::remove_var(var);
        }
        let policy = SyncRetryPolicy::from_env();
        assert_eq!(policy.max_retries, DEFAULT_MAX_RETRIES);
        assert_eq!(
            policy.backoff_max_secs,
            DEFAULT_SYNC_TASK_RETRY_BACKOFF_MAX_SECS
        );
        // base defaults to max, so backoff is flat at the max for every attempt.
        assert_eq!(policy.backoff_base_secs, policy.backoff_max_secs);
        assert_eq!(policy.calculate_backoff(0), Duration::from_secs(300));
        assert_eq!(policy.calculate_backoff(5), Duration::from_secs(300));
    }

    // ── interval_ticks_for_secs ─────────────────────────────────────────

    #[test]
    fn test_interval_ticks_for_secs_rounds_up_and_floors_at_one() {
        assert_eq!(interval_ticks_for_secs(60, 10), 6);
        assert_eq!(interval_ticks_for_secs(61, 10), 7); // rounds up
        assert_eq!(interval_ticks_for_secs(5, 10), 1); // never below 1 tick
        assert_eq!(interval_ticks_for_secs(0, 10), 1);
    }

    // ── storage_location_for_task ───────────────────────────────────────

    #[test]
    fn test_storage_location_for_task_uses_repository_columns() {
        let mut task = test_task("s3-peer");
        task.repository_storage_backend = "gcs-east".to_string();
        task.repository_storage_path = "repos/generic".to_string();
        let location = storage_location_for_task(&task);
        assert_eq!(location.backend, "gcs-east");
        assert_eq!(location.path, "repos/generic");
    }

    // ── build_transfer_url / path encoding ──────────────────────────────

    #[test]
    fn test_build_transfer_url_encodes_path_and_trims_slash() {
        let url = build_transfer_url("https://peer.example/", "my-repo", "a b/c+d/e.bin");
        assert_eq!(
            url,
            "https://peer.example/api/v1/repositories/my-repo/artifacts/a%20b/c%2Bd/e.bin"
        );
    }

    #[test]
    fn test_encode_artifact_path_preserves_separators_and_unreserved() {
        assert_eq!(
            encode_artifact_path("foo/bar.baz_1-2~3"),
            "foo/bar.baz_1-2~3"
        );
        assert_eq!(encode_artifact_path("a/b c"), "a/b%20c");
    }

    #[test]
    fn test_percent_encode_path_segment_escapes_reserved_bytes() {
        assert_eq!(percent_encode_path_segment("a b"), "a%20b");
        assert_eq!(percent_encode_path_segment("100%"), "100%25");
        assert_eq!(percent_encode_path_segment("ok-._~"), "ok-._~");
    }

    // ── is_within_sync_window ───────────────────────────────────────────

    #[test]
    fn test_sync_window_same_day_inside() {
        let start = NaiveTime::from_hms_opt(2, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(6, 0, 0).unwrap();
        let now = NaiveTime::from_hms_opt(3, 30, 0).unwrap();
        assert!(is_within_sync_window(start, end, now));
    }

    #[test]
    fn test_sync_window_same_day_outside_before() {
        let start = NaiveTime::from_hms_opt(2, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(6, 0, 0).unwrap();
        let now = NaiveTime::from_hms_opt(1, 0, 0).unwrap();
        assert!(!is_within_sync_window(start, end, now));
    }

    #[test]
    fn test_sync_window_same_day_outside_after() {
        let start = NaiveTime::from_hms_opt(2, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(6, 0, 0).unwrap();
        let now = NaiveTime::from_hms_opt(6, 0, 0).unwrap();
        // end is exclusive
        assert!(!is_within_sync_window(start, end, now));
    }

    #[test]
    fn test_sync_window_same_day_at_start() {
        let start = NaiveTime::from_hms_opt(2, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(6, 0, 0).unwrap();
        let now = NaiveTime::from_hms_opt(2, 0, 0).unwrap();
        // start is inclusive
        assert!(is_within_sync_window(start, end, now));
    }

    #[test]
    fn test_sync_window_overnight_inside_after_start() {
        let start = NaiveTime::from_hms_opt(22, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(6, 0, 0).unwrap();
        let now = NaiveTime::from_hms_opt(23, 0, 0).unwrap();
        assert!(is_within_sync_window(start, end, now));
    }

    #[test]
    fn test_sync_window_overnight_inside_before_end() {
        let start = NaiveTime::from_hms_opt(22, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(6, 0, 0).unwrap();
        let now = NaiveTime::from_hms_opt(3, 0, 0).unwrap();
        assert!(is_within_sync_window(start, end, now));
    }

    #[test]
    fn test_sync_window_overnight_outside() {
        let start = NaiveTime::from_hms_opt(22, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(6, 0, 0).unwrap();
        let now = NaiveTime::from_hms_opt(12, 0, 0).unwrap();
        assert!(!is_within_sync_window(start, end, now));
    }

    #[test]
    fn test_sync_window_full_day() {
        // start == end means empty window (never true).
        let start = NaiveTime::from_hms_opt(0, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(0, 0, 0).unwrap();
        let now = NaiveTime::from_hms_opt(12, 0, 0).unwrap();
        // start <= end, now >= start but now >= end → false
        assert!(!is_within_sync_window(start, end, now));
    }

    // ── parse_utc_offset_secs ───────────────────────────────────────────

    #[test]
    fn test_parse_utc() {
        assert_eq!(parse_utc_offset_secs("UTC"), 0);
        assert_eq!(parse_utc_offset_secs("utc"), 0);
        assert_eq!(parse_utc_offset_secs("GMT"), 0);
    }

    #[test]
    fn test_parse_fixed_offset_colon() {
        assert_eq!(parse_utc_offset_secs("+05:30"), 5 * 3600 + 30 * 60);
        assert_eq!(parse_utc_offset_secs("-08:00"), -8 * 3600);
        assert_eq!(parse_utc_offset_secs("+00:00"), 0);
    }

    #[test]
    fn test_parse_fixed_offset_no_colon() {
        assert_eq!(parse_utc_offset_secs("+0530"), 5 * 3600 + 30 * 60);
        assert_eq!(parse_utc_offset_secs("-0800"), -8 * 3600);
    }

    #[test]
    fn test_parse_common_abbreviations() {
        assert_eq!(parse_utc_offset_secs("EST"), -5 * 3600);
        assert_eq!(parse_utc_offset_secs("PST"), -8 * 3600);
        assert_eq!(parse_utc_offset_secs("CET"), 3600);
        assert_eq!(parse_utc_offset_secs("JST"), 9 * 3600);
        assert_eq!(parse_utc_offset_secs("IST"), 5 * 3600 + 1800);
    }

    #[test]
    fn test_parse_unknown_timezone_defaults_to_utc() {
        assert_eq!(parse_utc_offset_secs("Mars/Olympus"), 0);
        assert_eq!(parse_utc_offset_secs("INVALID"), 0);
    }

    // ── build_transfer_url (extracted pure function) ─────────────────────

    #[test]
    fn test_build_transfer_url_basic() {
        assert_eq!(
            build_transfer_url("https://peer.example.com", "maven-releases", "org/acme/app.jar"),
            "https://peer.example.com/api/v1/repositories/maven-releases/artifacts/org/acme/app.jar"
        );
    }

    #[test]
    fn test_build_transfer_url_trailing_slash() {
        assert_eq!(
            build_transfer_url("https://peer.example.com/", "npm-proxy", "@scope/pkg.tgz"),
            "https://peer.example.com/api/v1/repositories/npm-proxy/artifacts/%40scope/pkg.tgz"
        );
    }

    #[test]
    fn test_build_transfer_url_multiple_trailing_slashes() {
        assert_eq!(
            build_transfer_url(
                "https://peer.example.com///",
                "cargo-local",
                "crates/foo crate"
            ),
            "https://peer.example.com/api/v1/repositories/cargo-local/artifacts/crates/foo%20crate"
        );
    }

    #[test]
    fn test_build_transfer_url_with_port() {
        assert_eq!(
            build_transfer_url("http://localhost:8080", "docker-hub", "v2/name/manifests/latest"),
            "http://localhost:8080/api/v1/repositories/docker-hub/artifacts/v2/name/manifests/latest"
        );
    }

    #[test]
    fn test_build_transfer_url_with_path_prefix() {
        assert_eq!(
            build_transfer_url("https://peer.example.com/v2", "pypi-local", "pkg/file?x=1"),
            "https://peer.example.com/v2/api/v1/repositories/pypi-local/artifacts/pkg/file%3Fx%3D1"
        );
    }

    #[test]
    fn test_build_delete_url_encodes_artifact_path() {
        assert_eq!(
            build_delete_url("https://peer.example.com", "raw", "dir/file name.txt"),
            "https://peer.example.com/api/v1/repositories/raw/artifacts/dir/file%20name.txt"
        );
    }

    // ── compute_available_slots (extracted pure function) ─────────────────

    #[test]
    fn test_compute_available_slots_basic() {
        assert_eq!(compute_available_slots(Some(3), 2), 1);
    }

    #[test]
    fn test_compute_available_slots_at_limit() {
        assert_eq!(compute_available_slots(Some(3), 3), 0);
    }

    #[test]
    fn test_compute_available_slots_over_limit() {
        assert_eq!(compute_available_slots(Some(3), 5), -2);
    }

    #[test]
    fn test_compute_available_slots_default_limit() {
        // None defaults to 5
        assert_eq!(compute_available_slots(None, 2), 3);
    }

    #[test]
    fn test_compute_available_slots_default_limit_at_capacity() {
        assert_eq!(compute_available_slots(None, 5), 0);
    }

    #[test]
    fn test_compute_available_slots_zero_active() {
        assert_eq!(compute_available_slots(Some(10), 0), 10);
    }

    // ── Edge cases: no peers, no tasks ──────────────────────────────────

    #[test]
    fn test_empty_peers_no_panic() {
        let peers: Vec<PeerRow> = vec![];
        assert!(peers.is_empty());
    }

    #[test]
    fn test_empty_tasks_no_dispatch() {
        let tasks: Vec<TaskRow> = vec![];
        assert!(tasks.is_empty());
    }

    // ── Sync window with timezone offset ────────────────────────────────

    #[test]
    fn test_sync_window_with_positive_offset() {
        // Peer timezone is +05:30 (IST).
        // sync_window: 02:00 - 06:00 IST
        // UTC time: 00:00 → IST time: 05:30 → inside window
        let start = NaiveTime::from_hms_opt(2, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(6, 0, 0).unwrap();

        let offset_secs = parse_utc_offset_secs("+05:30");
        // Simulate UTC 00:00
        let utc_secs: i64 = 0;
        let local_secs = (utc_secs + offset_secs).rem_euclid(86400);
        let local_time =
            NaiveTime::from_num_seconds_from_midnight_opt(local_secs as u32, 0).unwrap();

        assert_eq!(local_time, NaiveTime::from_hms_opt(5, 30, 0).unwrap());
        assert!(is_within_sync_window(start, end, local_time));
    }

    #[test]
    fn test_sync_window_with_negative_offset() {
        // Peer timezone is -08:00 (PST).
        // sync_window: 22:00 - 06:00 PST (overnight)
        // UTC time: 07:00 → PST time: 23:00 → inside window
        let start = NaiveTime::from_hms_opt(22, 0, 0).unwrap();
        let end = NaiveTime::from_hms_opt(6, 0, 0).unwrap();

        let offset_secs = parse_utc_offset_secs("-08:00");
        // Simulate UTC 07:00
        let utc_secs: i64 = 7 * 3600;
        let local_secs = (utc_secs + offset_secs).rem_euclid(86400);
        let local_time =
            NaiveTime::from_num_seconds_from_midnight_opt(local_secs as u32, 0).unwrap();

        assert_eq!(local_time, NaiveTime::from_hms_opt(23, 0, 0).unwrap());
        assert!(is_within_sync_window(start, end, local_time));
    }

    // ── matches_replication_filter ─────────────────────────────────────

    #[test]
    fn test_matches_replication_filter_no_filter() {
        assert!(matches_replication_filter("anything", None));
    }

    #[test]
    fn test_matches_replication_filter_include_match() {
        let filter = serde_json::json!({
            "include_patterns": ["^v\\d+\\."]
        });
        assert!(matches_replication_filter("v1.2.3", Some(&filter)));
        assert!(!matches_replication_filter("snapshot-1.0", Some(&filter)));
    }

    #[test]
    fn test_matches_replication_filter_exclude_match() {
        let filter = serde_json::json!({
            "exclude_patterns": [".*-SNAPSHOT$"]
        });
        assert!(matches_replication_filter("v1.0.0", Some(&filter)));
        assert!(!matches_replication_filter(
            "v1.0.0-SNAPSHOT",
            Some(&filter)
        ));
    }

    #[test]
    fn test_matches_replication_filter_include_and_exclude() {
        let filter = serde_json::json!({
            "include_patterns": ["^v\\d+\\."],
            "exclude_patterns": [".*-SNAPSHOT$"]
        });
        assert!(matches_replication_filter("v1.0.0", Some(&filter)));
        assert!(!matches_replication_filter(
            "v1.0.0-SNAPSHOT",
            Some(&filter)
        ));
        assert!(!matches_replication_filter("snapshot-1.0", Some(&filter)));
    }

    #[test]
    fn test_matches_replication_filter_invalid_regex() {
        let filter = serde_json::json!({
            "include_patterns": ["[invalid"]
        });
        assert!(!matches_replication_filter("anything", Some(&filter)));
    }

    #[test]
    fn test_matches_replication_filter_empty_patterns() {
        let filter = serde_json::json!({
            "include_patterns": [],
            "exclude_patterns": []
        });
        assert!(matches_replication_filter("anything", Some(&filter)));
    }

    // ── evaluate_task_failure / RetryDecision ───────────────────────────

    #[test]
    fn test_evaluate_first_failure_will_retry() {
        let decision = evaluate_task_failure(0, 3);
        assert_eq!(
            decision,
            RetryDecision::WillRetry {
                attempt: 1,
                max_retries: 3
            }
        );
    }

    #[test]
    fn test_evaluate_second_failure_will_retry() {
        let decision = evaluate_task_failure(1, 3);
        assert_eq!(
            decision,
            RetryDecision::WillRetry {
                attempt: 2,
                max_retries: 3
            }
        );
    }

    #[test]
    fn test_evaluate_at_max_permanently_failed() {
        let decision = evaluate_task_failure(2, 3);
        // retry_count=2, after increment=3, matches max_retries=3 → permanently failed
        assert_eq!(
            decision,
            RetryDecision::PermanentlyFailed { total_attempts: 3 }
        );
    }

    #[test]
    fn test_evaluate_over_max_permanently_failed() {
        let decision = evaluate_task_failure(5, 3);
        assert_eq!(
            decision,
            RetryDecision::PermanentlyFailed { total_attempts: 6 }
        );
    }

    #[test]
    fn test_evaluate_zero_max_retries() {
        // No retries allowed at all.
        let decision = evaluate_task_failure(0, 0);
        assert_eq!(
            decision,
            RetryDecision::PermanentlyFailed { total_attempts: 1 }
        );
    }

    #[test]
    fn test_evaluate_single_retry_allowed() {
        // max_retries=1: first failure (0→1) already exhausts the single retry
        assert_eq!(
            evaluate_task_failure(0, 1),
            RetryDecision::PermanentlyFailed { total_attempts: 1 }
        );
    }

    #[test]
    fn test_evaluate_two_retries_allowed() {
        // max_retries=2: first failure (0→1) is retriable
        assert_eq!(
            evaluate_task_failure(0, 2),
            RetryDecision::WillRetry {
                attempt: 1,
                max_retries: 2
            }
        );
        // second failure (1→2) exhausts retries
        assert_eq!(
            evaluate_task_failure(1, 2),
            RetryDecision::PermanentlyFailed { total_attempts: 2 }
        );
    }

    #[test]
    fn test_evaluate_high_max_retries() {
        assert_eq!(
            evaluate_task_failure(0, 100),
            RetryDecision::WillRetry {
                attempt: 1,
                max_retries: 100
            }
        );
        assert_eq!(
            evaluate_task_failure(98, 100),
            RetryDecision::WillRetry {
                attempt: 99,
                max_retries: 100
            }
        );
        assert_eq!(
            evaluate_task_failure(99, 100),
            RetryDecision::PermanentlyFailed {
                total_attempts: 100
            }
        );
    }

    #[test]
    fn test_evaluate_extracts_correct_attempt_number() {
        // Verify the attempt number is always retry_count + 1
        for i in 0..5 {
            let decision = evaluate_task_failure(i, 10);
            match decision {
                RetryDecision::WillRetry { attempt, .. } => assert_eq!(attempt, i + 1),
                RetryDecision::PermanentlyFailed { total_attempts } => {
                    assert_eq!(total_attempts, i + 1)
                }
            }
        }
    }

    // ── RetryDecision methods ──────────────────────────────────────────────

    #[test]
    fn test_retry_decision_new_retry_count_will_retry() {
        let d = evaluate_task_failure(0, 3);
        assert_eq!(d.new_retry_count(), 1);
    }

    #[test]
    fn test_retry_decision_new_retry_count_permanently_failed() {
        let d = evaluate_task_failure(2, 3);
        assert_eq!(d.new_retry_count(), 3);
    }

    #[test]
    fn test_retry_decision_is_retriable_true() {
        let d = evaluate_task_failure(0, 3);
        assert!(d.is_retriable());
    }

    #[test]
    fn test_retry_decision_is_retriable_false() {
        let d = evaluate_task_failure(2, 3);
        assert!(!d.is_retriable());
    }

    #[test]
    fn test_retry_decision_is_retriable_zero_max() {
        let d = evaluate_task_failure(0, 0);
        assert!(!d.is_retriable());
    }

    #[test]
    fn test_retry_decision_clone_eq() {
        let d1 = evaluate_task_failure(0, 3);
        let d2 = d1.clone();
        assert_eq!(d1, d2);
    }

    // ── format_retry_log ────────────────────────────────────────────────

    #[test]
    fn test_format_retry_log_will_retry() {
        let task_id = Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
        let decision = RetryDecision::WillRetry {
            attempt: 1,
            max_retries: 3,
        };
        let msg = format_retry_log(task_id, &decision, "connection refused");
        assert!(msg.contains("attempt 1/3"));
        assert!(msg.contains("will retry"));
        assert!(msg.contains(&task_id.to_string()));
    }

    #[test]
    fn test_format_retry_log_permanently_failed() {
        let task_id = Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap();
        let decision = RetryDecision::PermanentlyFailed { total_attempts: 3 };
        let msg = format_retry_log(task_id, &decision, "timeout");
        assert!(msg.contains("permanently failed"));
        assert!(msg.contains("3 attempts"));
        assert!(msg.contains("timeout"));
        assert!(msg.contains(&task_id.to_string()));
    }

    #[test]
    fn test_format_retry_log_includes_error_for_permanent() {
        let task_id = Uuid::parse_str("00000000-0000-0000-0000-000000000003").unwrap();
        let decision = RetryDecision::PermanentlyFailed { total_attempts: 5 };
        let msg = format_retry_log(task_id, &decision, "remote returned 503");
        assert!(msg.contains("remote returned 503"));
    }

    #[test]
    fn test_format_retry_log_will_retry_no_error_in_message() {
        let task_id = Uuid::parse_str("00000000-0000-0000-0000-000000000004").unwrap();
        let decision = RetryDecision::WillRetry {
            attempt: 2,
            max_retries: 5,
        };
        let msg = format_retry_log(task_id, &decision, "some error");
        // Will retry messages don't include the error text
        assert!(!msg.contains("some error"));
        assert!(msg.contains("attempt 2/5"));
    }

    // ── DEFAULT_MAX_RETRIES ───────────────────────────────────────────────

    #[test]
    fn test_default_max_retries() {
        assert_eq!(DEFAULT_MAX_RETRIES, 3);
        // First two failures are retriable with default max.
        assert!(evaluate_task_failure(0, DEFAULT_MAX_RETRIES).is_retriable());
        assert!(evaluate_task_failure(1, DEFAULT_MAX_RETRIES).is_retriable());
        // Third failure exhausts retries.
        assert!(!evaluate_task_failure(2, DEFAULT_MAX_RETRIES).is_retriable());
    }

    // ── should_run_stale_check ────────────────────────────────────────────

    #[test]
    fn test_stale_check_fires_on_interval() {
        // With interval=6, ticks 6, 12, 18 should trigger.
        assert!(should_run_stale_check(6, 6));
        assert!(should_run_stale_check(12, 6));
        assert!(should_run_stale_check(18, 6));
    }

    #[test]
    fn test_stale_check_skips_between_intervals() {
        // Ticks 1-5, 7-11 should not trigger.
        for tick in 1..6 {
            assert!(!should_run_stale_check(tick, 6));
        }
        for tick in 7..12 {
            assert!(!should_run_stale_check(tick, 6));
        }
    }

    #[test]
    fn test_stale_check_tick_zero_fires() {
        // Tick 0 is divisible by any interval, so it triggers.
        assert!(should_run_stale_check(0, 6));
    }

    #[test]
    fn test_stale_check_interval_one_always_fires() {
        // With interval=1, every tick triggers.
        assert!(should_run_stale_check(1, 1));
        assert!(should_run_stale_check(2, 1));
        assert!(should_run_stale_check(100, 1));
    }

    #[test]
    fn test_stale_check_interval_zero_never_fires() {
        // Interval of 0 should never trigger (division by zero guard).
        assert!(!should_run_stale_check(0, 0));
        assert!(!should_run_stale_check(6, 0));
    }

    #[test]
    fn test_stale_check_large_tick() {
        // Large tick counts still work correctly.
        assert!(should_run_stale_check(600, 6));
        assert!(!should_run_stale_check(601, 6));
    }

    #[test]
    fn test_stale_check_default_interval() {
        // Verify the actual constant value works as expected.
        assert_eq!(STALE_CHECK_INTERVAL_TICKS, 6);
        assert!(should_run_stale_check(6, STALE_CHECK_INTERVAL_TICKS));
        assert!(!should_run_stale_check(5, STALE_CHECK_INTERVAL_TICKS));
    }

    #[test]
    fn test_peer_heartbeat_probe_fires_on_first_tick_and_interval() {
        assert!(should_run_peer_heartbeat_probe(1, 6));
        assert!(should_run_peer_heartbeat_probe(6, 6));
        assert!(should_run_peer_heartbeat_probe(12, 6));
        assert!(!should_run_peer_heartbeat_probe(2, 6));
        assert!(!should_run_peer_heartbeat_probe(0, 6));
    }

    /// #5288: a paused tick dispatches no peer transfer, and only that changes.
    #[test]
    fn test_peer_tick_plan_dispatches_nothing_while_upstream_jobs_paused() {
        for tick in 1..=12 {
            for heartbeat in [None, Some(6)] {
                let running = PeerTickPlan::for_tick(tick, heartbeat, 6, false);
                let paused = PeerTickPlan::for_tick(tick, heartbeat, 6, true);
                assert!(running.dispatch && !paused.dispatch, "tick {tick}");
                assert!(
                    !paused.mirror_schedule,
                    "tick {tick}: paused runs no mirror pass"
                );
                assert_eq!(running.mirror_schedule, should_run_mirror_schedule(tick));
                assert_eq!(
                    (running.heartbeat, running.stale_check),
                    (paused.heartbeat, paused.stale_check),
                    "tick {tick}: liveness must not depend on the switch"
                );
                assert_eq!(
                    running.heartbeat,
                    heartbeat.is_some() && (tick == 1 || tick.is_multiple_of(6))
                );
                assert_eq!(running.stale_check, tick.is_multiple_of(6));
            }
        }
    }

    #[test]
    fn test_peer_heartbeat_probe_interval_zero_never_fires() {
        assert!(!should_run_peer_heartbeat_probe(1, 0));
        assert!(!should_run_peer_heartbeat_probe(6, 0));
    }

    #[test]
    fn test_stale_threshold_default() {
        // Verify the threshold matches the admin default of 5 minutes.
        assert_eq!(STALE_PEER_THRESHOLD_MINUTES, 5);
    }

    #[test]
    fn test_stale_check_period_secs() {
        // 10s tick * 6 ticks = 60s check period.
        assert_eq!(stale_check_period_secs(), 60);
    }

    #[test]
    fn test_tick_interval_constant() {
        assert_eq!(TICK_INTERVAL_SECS, 10);
    }

    // ── format_stale_detection_log ──────────────────────────────────────

    #[test]
    fn test_format_stale_log_some_peers() {
        let msg = format_stale_detection_log(3, 5);
        assert!(msg.is_some());
        let text = msg.unwrap();
        assert!(text.contains("3 stale peer(s)"));
        assert!(text.contains("5+ minutes"));
    }

    #[test]
    fn test_format_stale_log_one_peer() {
        let msg = format_stale_detection_log(1, 5);
        assert!(msg.is_some());
        assert!(msg.unwrap().contains("1 stale peer(s)"));
    }

    #[test]
    fn test_format_stale_log_zero_peers() {
        let msg = format_stale_detection_log(0, 5);
        assert!(msg.is_none());
    }

    #[test]
    fn test_format_stale_log_custom_threshold() {
        let msg = format_stale_detection_log(2, 10);
        assert!(msg.is_some());
        assert!(msg.unwrap().contains("10+ minutes"));
    }

    #[test]
    fn test_format_stale_log_large_count() {
        let msg = format_stale_detection_log(100, 5);
        assert!(msg.is_some());
        assert!(msg.unwrap().contains("100 stale peer(s)"));
    }

    // ── failover deadline / env override (Bug #1440 A) ────────────────────

    #[test]
    fn test_failover_deadline_production_defaults() {
        // 6 ticks * 10s + 5min * 60s = 60 + 300 = 360s.
        // This is the absolute floor for failover detection with stock config,
        // which is why a 90s mesh-test budget cannot pass without overrides.
        let d = failover_detection_deadline_secs(6, 5, 10);
        assert_eq!(d, 360);
    }

    #[test]
    fn test_failover_deadline_e2e_overrides_fit_90s_budget() {
        // With PEER_STALE_CHECK_INTERVAL_TICKS=2 and
        // PEER_STALE_THRESHOLD_MINUTES=1, the deadline is
        // (2*10) + (1*60) = 80s, which fits the 90s test budget.
        let d = failover_detection_deadline_secs(2, 1, 10);
        assert_eq!(d, 80);
        assert!(d < 90, "e2e override must leave room before 90s budget");
    }

    #[test]
    fn test_failover_deadline_zero_threshold() {
        // Threshold of 0 means "detect immediately after the next poll".
        // We never enable this in code (the parser filters out 0), but the
        // deadline math must not panic.
        assert_eq!(failover_detection_deadline_secs(6, 0, 10), 60);
        assert_eq!(failover_detection_deadline_secs(0, 0, 10), 0);
    }

    #[test]
    fn test_failover_deadline_saturating_overflow() {
        // u64 saturating math must not panic on absurd inputs.
        let d = failover_detection_deadline_secs(u64::MAX, i32::MAX, u64::MAX);
        assert_eq!(d, u64::MAX);
    }

    // Env-var tests share process state with the rest of the test binary;
    // serialise them with a local mutex so parallel test runs don't race.
    static ENV_GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn test_stale_peer_threshold_env_override() {
        let _g = ENV_GUARD.lock().unwrap();
        std::env::set_var("PEER_STALE_THRESHOLD_MINUTES", "1");
        let observed = stale_peer_threshold_minutes();
        std::env::remove_var("PEER_STALE_THRESHOLD_MINUTES");
        assert_eq!(observed, 1);
        assert_eq!(stale_peer_threshold_minutes(), STALE_PEER_THRESHOLD_MINUTES);
    }

    /// #5652: the admin setting drives the detector unless the env pins it.
    #[test]
    fn test_resolve_stale_threshold_env_then_setting_then_default_5652() {
        let stored = serde_json::json!(12);
        assert_eq!(resolve_stale_threshold(Some(2), Some(&stored)), 2);
        assert_eq!(resolve_stale_threshold(None, Some(&stored)), 12);
        assert_eq!(
            resolve_stale_threshold(None, None),
            STALE_PEER_THRESHOLD_MINUTES
        );
        for bad in [
            serde_json::json!(0),
            serde_json::json!(-3),
            serde_json::json!("x"),
        ] {
            assert_eq!(
                resolve_stale_threshold(None, Some(&bad)),
                STALE_PEER_THRESHOLD_MINUTES,
                "{bad}"
            );
        }
    }

    #[test]
    fn test_stale_peer_threshold_rejects_non_positive() {
        let _g = ENV_GUARD.lock().unwrap();
        for bad in ["0", "-1", "garbage"] {
            std::env::set_var("PEER_STALE_THRESHOLD_MINUTES", bad);
            let observed = stale_peer_threshold_minutes();
            std::env::remove_var("PEER_STALE_THRESHOLD_MINUTES");
            assert_eq!(
                observed, STALE_PEER_THRESHOLD_MINUTES,
                "rejected value {bad:?} should fall back to default"
            );
        }
    }

    #[test]
    fn test_stale_check_interval_ticks_env_override() {
        let _g = ENV_GUARD.lock().unwrap();
        std::env::set_var("PEER_STALE_CHECK_INTERVAL_TICKS", "2");
        let observed = stale_check_interval_ticks();
        std::env::remove_var("PEER_STALE_CHECK_INTERVAL_TICKS");
        assert_eq!(observed, 2);

        std::env::set_var("PEER_STALE_CHECK_INTERVAL_TICKS", "0");
        let observed_zero = stale_check_interval_ticks();
        std::env::remove_var("PEER_STALE_CHECK_INTERVAL_TICKS");
        assert_eq!(observed_zero, STALE_CHECK_INTERVAL_TICKS);
    }

    // ── constants ────────────────────────────────────────────────────────

    #[test]
    fn test_default_max_retries_constant() {
        assert_eq!(DEFAULT_MAX_RETRIES, 3);
    }

    // ── Chunked transfer threshold ─────────────────────────────────────

    #[test]
    fn test_default_chunked_threshold() {
        // 100 MB
        assert_eq!(DEFAULT_CHUNKED_THRESHOLD_BYTES, 100 * 1024 * 1024);
    }

    #[test]
    fn test_default_sync_chunk_size() {
        // 50 MB
        assert_eq!(DEFAULT_SYNC_CHUNK_SIZE_BYTES, 50 * 1024 * 1024);
    }

    #[test]
    fn test_should_use_chunked_transfer_above_threshold() {
        let threshold: i64 = 100 * 1024 * 1024;
        assert!(should_use_chunked_transfer(threshold, threshold));
        assert!(should_use_chunked_transfer(threshold + 1, threshold));
        assert!(should_use_chunked_transfer(500 * 1024 * 1024, threshold));
    }

    #[test]
    fn test_should_use_chunked_transfer_below_threshold() {
        let threshold: i64 = 100 * 1024 * 1024;
        assert!(!should_use_chunked_transfer(threshold - 1, threshold));
        assert!(!should_use_chunked_transfer(0, threshold));
        assert!(!should_use_chunked_transfer(1024, threshold));
    }

    #[test]
    fn test_should_use_chunked_transfer_zero_threshold() {
        // A threshold of 0 means all artifacts use chunked transfer.
        assert!(should_use_chunked_transfer(0, 0));
        assert!(should_use_chunked_transfer(1, 0));
    }

    #[test]
    fn test_should_use_chunked_transfer_for_task_uses_size_threshold() {
        let mut task = test_task("filesystem");
        task.artifact_size = 100 * 1024 * 1024;

        assert!(should_use_chunked_transfer_for_task(
            &task,
            100 * 1024 * 1024
        ));
    }

    #[test]
    fn test_should_use_chunked_transfer_for_task_forces_metadata_tasks() {
        let mut task = test_task("filesystem");
        task.artifact_size = 1024;
        task.artifact_metadata_format = Some("debian".to_string());
        task.artifact_metadata = Some(serde_json::json!({"format": "debian"}));

        assert!(should_use_chunked_transfer_for_task(
            &task,
            100 * 1024 * 1024
        ));
    }

    /// #4916: a Maven plugin-prefix mapping must reach the receiver's Maven
    /// upload route (single PUT), which recognises the document and gives it a
    /// path-based row; the generic chunked completion cannot.
    #[test]
    fn test_plugin_prefix_metadata_uses_the_maven_single_put_4916() {
        let mut task = test_task("filesystem");
        task.artifact_size = 1024;
        task.artifact_path = "org/example/plugins/maven-metadata.xml".to_string();
        task.artifact_metadata_format = Some("maven".to_string());
        task.artifact_metadata = Some(serde_json::json!({
            "groupId": "org.example",
            "pluginPrefixMetadata": true,
        }));

        assert!(!should_use_chunked_transfer_for_task(
            &task,
            100 * 1024 * 1024
        ));
        assert_eq!(
            build_transfer_url_for_task("https://peer.example/", &task),
            "https://peer.example/maven/repo/org/example/plugins/maven-metadata.xml",
            "the plugin mapping must reach the Maven upload route"
        );

        task.artifact_metadata = Some(serde_json::json!({"groupId": "org.example"}));
        assert!(
            should_use_chunked_transfer_for_task(&task, 100 * 1024 * 1024),
            "an artifact-level metadata document keeps the chunked metadata path"
        );
    }

    #[test]
    fn test_should_use_chunked_transfer_for_task_keeps_plain_small_fast_path() {
        let mut task = test_task("filesystem");
        task.artifact_size = 1024;

        assert!(!should_use_chunked_transfer_for_task(
            &task,
            100 * 1024 * 1024
        ));
    }

    // ── compute_chunk_ranges ───────────────────────────────────────────

    #[test]
    fn test_compute_chunk_ranges_exact_division() {
        let ranges = compute_chunk_ranges(4 * 1024 * 1024, 1024 * 1024);
        assert_eq!(ranges.len(), 4);
        for (i, (idx, offset, length)) in ranges.iter().enumerate() {
            assert_eq!(*idx, i as i32);
            assert_eq!(*offset, (i as i64) * 1024 * 1024);
            assert_eq!(*length, 1024 * 1024);
        }
    }

    #[test]
    fn test_compute_chunk_ranges_non_exact_division() {
        // 2.5 MB split into 1 MB chunks: [1MB, 1MB, 0.5MB]
        let total_size: i64 = 2_500_000;
        let chunk_size: i32 = 1_000_000;
        let ranges = compute_chunk_ranges(total_size, chunk_size);
        assert_eq!(ranges.len(), 3);

        assert_eq!(ranges[0], (0, 0, 1_000_000));
        assert_eq!(ranges[1], (1, 1_000_000, 1_000_000));
        assert_eq!(ranges[2], (2, 2_000_000, 500_000));
    }

    #[test]
    fn test_compute_chunk_ranges_single_chunk() {
        let ranges = compute_chunk_ranges(500, 1024 * 1024);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0], (0, 0, 500));
    }

    #[test]
    fn test_compute_chunk_ranges_empty_file() {
        let ranges = compute_chunk_ranges(0, 1024 * 1024);
        assert!(ranges.is_empty());
    }

    #[test]
    fn test_compute_chunk_ranges_zero_chunk_size() {
        let ranges = compute_chunk_ranges(1000, 0);
        assert!(ranges.is_empty());
    }

    #[test]
    fn test_compute_chunk_ranges_negative_inputs() {
        assert!(compute_chunk_ranges(-1, 1024).is_empty());
        assert!(compute_chunk_ranges(1024, -1).is_empty());
    }

    #[test]
    fn test_compute_chunk_ranges_one_byte_file() {
        let ranges = compute_chunk_ranges(1, 1024 * 1024);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0], (0, 0, 1));
    }

    #[test]
    fn test_compute_chunk_ranges_sum_equals_total() {
        let total_size: i64 = 123_456_789;
        let chunk_size: i32 = 10_000_000;
        let ranges = compute_chunk_ranges(total_size, chunk_size);

        let sum: i64 = ranges.iter().map(|(_, _, len)| *len as i64).sum();
        assert_eq!(sum, total_size);
    }

    #[test]
    fn test_compute_chunk_ranges_contiguous() {
        let total_size: i64 = 77_777_777;
        let chunk_size: i32 = 25_000_000;
        let ranges = compute_chunk_ranges(total_size, chunk_size);

        // Each chunk starts where the previous one ended.
        for i in 1..ranges.len() {
            let prev_end = ranges[i - 1].1 + ranges[i - 1].2 as i64;
            assert_eq!(ranges[i].1, prev_end);
        }
    }

    // ── chunked upload URL helpers ─────────────────────────────────────

    #[test]
    fn test_build_chunked_upload_session_url() {
        assert_eq!(
            build_chunked_upload_session_url("https://peer.example.com"),
            "https://peer.example.com/api/v1/uploads"
        );
    }

    #[test]
    fn test_build_chunked_upload_session_url_trailing_slash() {
        assert_eq!(
            build_chunked_upload_session_url("https://peer.example.com/"),
            "https://peer.example.com/api/v1/uploads"
        );
    }

    #[test]
    fn test_build_chunked_upload_session_body_preserves_artifact_metadata() {
        let mut task = test_task("filesystem");
        task.artifact_name = "name-check".to_string();
        task.artifact_version = Some("20260603T072902Z".to_string());
        task.artifact_path = "name-check/20260603T072902Z/large-160m.bin".to_string();

        let body = build_chunked_upload_session_body(&task, 52_428_800);

        assert_eq!(body["repository_key"], "repo");
        assert_eq!(
            body["artifact_path"],
            "name-check/20260603T072902Z/large-160m.bin"
        );
        assert_eq!(body["artifact_name"], "name-check");
        assert_eq!(body["artifact_version"], "20260603T072902Z");
        assert_eq!(body["chunk_size"], 52_428_800);
    }

    #[test]
    fn test_build_chunked_upload_session_body_preserves_replication_metadata() {
        let mut task = test_task("filesystem");
        task.artifact_metadata_format = Some("debian".to_string());
        task.artifact_metadata = Some(serde_json::json!({
            "format": "debian",
            "architecture": "amd64",
            "component": "main"
        }));
        task.artifact_metadata_properties = Some(serde_json::json!({"source": "lux"}));
        task.package_description = Some("replicated Debian package".to_string());
        task.package_metadata = Some(serde_json::json!({
            "format": "debian",
            "component": "main"
        }));

        let body = build_chunked_upload_session_body(&task, 52_428_800);

        assert_eq!(body["artifact_metadata_format"], "debian");
        assert_eq!(body["artifact_metadata"]["architecture"], "amd64");
        assert_eq!(body["artifact_metadata_properties"]["source"], "lux");
        assert_eq!(body["package_description"], "replicated Debian package");
        assert_eq!(body["package_metadata"]["component"], "main");
    }

    #[test]
    fn test_build_chunked_upload_chunk_url() {
        let session_id = Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap();
        assert_eq!(
            build_chunked_upload_chunk_url("https://peer.example.com", &session_id),
            "https://peer.example.com/api/v1/uploads/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
        );
    }

    #[test]
    fn test_build_chunked_upload_chunk_url_trailing_slash() {
        let session_id = Uuid::parse_str("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb").unwrap();
        assert_eq!(
            build_chunked_upload_chunk_url("https://peer.example.com/", &session_id),
            "https://peer.example.com/api/v1/uploads/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
        );
    }

    #[test]
    fn test_build_chunked_upload_complete_url() {
        let session_id = Uuid::parse_str("cccccccc-cccc-cccc-cccc-cccccccccccc").unwrap();
        assert_eq!(
            build_chunked_upload_complete_url("https://peer.example.com", &session_id),
            "https://peer.example.com/api/v1/uploads/cccccccc-cccc-cccc-cccc-cccccccccccc/complete"
        );
    }

    #[test]
    fn test_build_chunked_upload_complete_url_trailing_slash() {
        let session_id = Uuid::parse_str("dddddddd-dddd-dddd-dddd-dddddddddddd").unwrap();
        assert_eq!(
            build_chunked_upload_complete_url("https://peer.example.com/", &session_id),
            "https://peer.example.com/api/v1/uploads/dddddddd-dddd-dddd-dddd-dddddddddddd/complete"
        );
    }

    #[test]
    fn test_build_content_range_first_chunk() {
        assert_eq!(build_content_range(0, 1024, 4096), "bytes 0-1023/4096");
    }

    #[test]
    fn test_build_content_range_middle_chunk() {
        assert_eq!(
            build_content_range(1_048_576, 1_048_576, 3_145_728),
            "bytes 1048576-2097151/3145728"
        );
    }

    #[test]
    fn test_build_content_range_last_short_chunk() {
        assert_eq!(
            build_content_range(104_857_600, 10, 104_857_610),
            "bytes 104857600-104857609/104857610"
        );
    }

    // ── chunked_threshold_bytes / sync_chunk_size_bytes ─────────────────

    #[test]
    fn test_chunked_threshold_bytes_default() {
        // Clear env var to test default. This test may be affected by env
        // state but the default should be 100MB when the var is unset.
        let val = DEFAULT_CHUNKED_THRESHOLD_BYTES;
        assert_eq!(val, 104_857_600);
    }

    #[test]
    fn test_sync_chunk_size_bytes_default() {
        let val = DEFAULT_SYNC_CHUNK_SIZE_BYTES;
        assert_eq!(val, 52_428_800);
    }

    // ── peer_connect_timeout_secs ───────────────────────────────────────

    #[test]
    fn test_peer_connect_timeout_default_is_bounded() {
        // The default must be small relative to the 300s request timeout so a
        // black-holed peer in a fan-out cannot hold a transfer slot for long.
        // Pins the exact default; 10 is well under the 300s request timeout.
        assert_eq!(DEFAULT_PEER_CONNECT_TIMEOUT_SECS, 10);
    }

    #[test]
    fn test_peer_connect_timeout_env_override() {
        // Guarded against parallel env mutation by using a unique read path:
        // set, read, clear. Other tests don't touch this var.
        std::env::set_var("SYNC_PEER_CONNECT_TIMEOUT_SECS", "3");
        assert_eq!(peer_connect_timeout_secs(), 3);
        std::env::set_var("SYNC_PEER_CONNECT_TIMEOUT_SECS", "0");
        // Non-positive is rejected, falls back to default.
        assert_eq!(
            peer_connect_timeout_secs(),
            DEFAULT_PEER_CONNECT_TIMEOUT_SECS
        );
        std::env::set_var("SYNC_PEER_CONNECT_TIMEOUT_SECS", "notanumber");
        assert_eq!(
            peer_connect_timeout_secs(),
            DEFAULT_PEER_CONNECT_TIMEOUT_SECS
        );
        std::env::remove_var("SYNC_PEER_CONNECT_TIMEOUT_SECS");
    }

    #[test]
    fn test_peer_degraded_failure_threshold_env_6030() {
        std::env::remove_var("PEER_DEGRADED_FAILURE_THRESHOLD");
        assert_eq!(
            peer_degraded_failure_threshold(),
            PEER_DEGRADED_FAILURE_THRESHOLD
        );
        std::env::set_var("PEER_DEGRADED_FAILURE_THRESHOLD", "5");
        assert_eq!(peer_degraded_failure_threshold(), 5);
        std::env::set_var("PEER_DEGRADED_FAILURE_THRESHOLD", "0");
        assert_eq!(peer_degraded_failure_threshold(), 1);
        std::env::remove_var("PEER_DEGRADED_FAILURE_THRESHOLD");
    }

    async fn demotion_peer(status: &str) -> Option<(arsenal_store::StorePool, Uuid)> {
        use crate::api::handlers::test_db_helpers as tdh;
        let pool = tdh::try_pool().await?;
        let peer_id = tdh::register_test_peer(&pool, "demote-6030", "t").await;
        arsenal_store::query(
            "UPDATE peer_instances SET status = $2::instance_status, \
             last_heartbeat_at = NOW() WHERE id = $1",
        )
        .bind(peer_id)
        .bind(status)
        .execute(&pool)
        .await
        .expect("set status");
        Some((pool, peer_id))
    }

    async fn peer_state(pool: &arsenal_store::StorePool, peer_id: Uuid) -> (String, i32) {
        arsenal_store::query_as(
            "SELECT status::TEXT, consecutive_failures FROM peer_instances WHERE id = $1",
        )
        .bind(peer_id)
        .fetch_one(pool)
        .await
        .expect("peer")
    }

    async fn drop_peer(pool: &arsenal_store::StorePool, peer_id: Uuid) {
        let _ = arsenal_store::query("DELETE FROM peer_instances WHERE id = $1")
            .bind(peer_id)
            .execute(pool)
            .await;
    }

    #[tokio::test]
    async fn stale_syncing_peer_goes_offline_6030() {
        let Some((pool, peer_id)) = demotion_peer("syncing").await else {
            return;
        };
        arsenal_store::query(
            "UPDATE peer_instances SET last_heartbeat_at = NOW() - INTERVAL '10 minutes' \
             WHERE id = $1",
        )
        .bind(peer_id)
        .execute(&pool)
        .await
        .expect("age heartbeat");

        run_stale_peer_detection(&pool, 5).await;
        let (status, _) = peer_state(&pool, peer_id).await;
        drop_peer(&pool, peer_id).await;

        assert_eq!(status, "offline");
    }

    #[tokio::test]
    async fn failed_probes_demote_a_syncing_peer_until_one_succeeds_6030() {
        let Some((pool, peer_id)) = demotion_peer("syncing").await else {
            return;
        };
        let mut seen = Vec::new();
        for _ in 0..PEER_DEGRADED_FAILURE_THRESHOLD {
            mark_peer_probe_failed(&pool, peer_id)
                .await
                .expect("probe failed");
            seen.push(peer_state(&pool, peer_id).await.0);
        }
        mark_peer_online(&pool, peer_id).await.expect("probe ok");
        let after = peer_state(&pool, peer_id).await;
        drop_peer(&pool, peer_id).await;

        assert_eq!(seen, ["syncing", "syncing", "degraded"]);
        assert_eq!(after, ("online".to_string(), 0));
    }

    #[tokio::test]
    async fn demotion_only_needs_the_threshold_on_online_or_syncing_6030() {
        let Some((pool, peer_id)) = demotion_peer("online").await else {
            return;
        };
        let set = |status: &'static str, failures: i32| {
            let pool = pool.clone();
            async move {
                arsenal_store::query(
                    "UPDATE peer_instances SET status = $2::instance_status, \
                     consecutive_failures = $3 WHERE id = $1",
                )
                .bind(peer_id)
                .bind(status)
                .bind(failures)
                .execute(&pool)
                .await
                .expect("seed peer");
            }
        };
        let mut got = Vec::new();
        for (status, failures) in [
            ("online", 3),
            ("syncing", 4),
            ("syncing", 2),
            ("degraded", 9),
            ("offline", 9),
        ] {
            set(status, failures).await;
            let demoted = demote_failing_peer(&pool, peer_id, 3)
                .await
                .expect("demote");
            got.push((demoted, peer_state(&pool, peer_id).await.0));
        }
        drop_peer(&pool, peer_id).await;

        let want: Vec<(bool, String)> = [
            (true, "degraded"),
            (true, "degraded"),
            (false, "syncing"),
            (false, "degraded"),
            (false, "offline"),
        ]
        .into_iter()
        .map(|(d, s)| (d, s.to_string()))
        .collect();
        assert_eq!(got, want);
    }

    /// A probe on another replica resets the peer to online with 0 failures
    /// while this replica is demoting it on the count it saw a moment ago.
    /// The reset holds the row lock until it commits, so the demotion runs
    /// against the reset row and must leave the recovered peer online. A
    /// demotion that read `(online, 3)` first and then matched only on
    /// `status = 'online'` wrote `degraded` over it.
    #[tokio::test]
    async fn demotion_skips_a_peer_reset_meanwhile_6030() {
        let Some((pool, peer_id)) = demotion_peer("online").await else {
            return;
        };
        arsenal_store::query("UPDATE peer_instances SET consecutive_failures = 3 WHERE id = $1")
            .bind(peer_id)
            .execute(&pool)
            .await
            .expect("seed failures");

        let mut reset = pool.begin().await.expect("begin");
        arsenal_store::query(
            "UPDATE peer_instances SET status = 'online', consecutive_failures = 0 \
             WHERE id = $1",
        )
        .bind(peer_id)
        .execute(&mut *reset)
        .await
        .expect("reset");

        let demotion = tokio::spawn({
            let pool = pool.clone();
            async move { demote_failing_peer(&pool, peer_id, 3).await }
        });
        // Let the demotion reach the locked row before the reset commits.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let waiting = pool.projection_waiters();
            if waiting > 0 || std::time::Instant::now() > deadline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        reset.commit().await.expect("commit reset");

        let demoted = demotion.await.expect("join").expect("demote");
        let after = peer_state(&pool, peer_id).await;
        drop_peer(&pool, peer_id).await;

        assert!(!demoted, "a peer reset to 0 failures must not be demoted");
        assert_eq!(after, ("online".to_string(), 0));
    }

    #[tokio::test]
    async fn failed_probes_leave_an_offline_peer_offline_6030() {
        let Some((pool, peer_id)) = demotion_peer("offline").await else {
            return;
        };
        for _ in 0..PEER_DEGRADED_FAILURE_THRESHOLD {
            mark_peer_probe_failed(&pool, peer_id)
                .await
                .expect("probe failed");
        }
        let (status, _) = peer_state(&pool, peer_id).await;
        drop_peer(&pool, peer_id).await;

        assert_eq!(status, "offline");
    }

    // -----------------------------------------------------------------------
    // Cluster-wide task claims (Tier-2: no-op without INDENTIADB_URL)
    // -----------------------------------------------------------------------

    /// Peer + repo + N artifacts + N pending sync tasks, torn down by
    /// [`teardown_claim_fixture`].
    struct ClaimFixture {
        pool: arsenal_store::StorePool,
        peer_id: Uuid,
        repo_id: Uuid,
        user_id: Uuid,
        task_ids: Vec<Uuid>,
    }

    async fn setup_claim_fixture(tasks: usize) -> Option<ClaimFixture> {
        use crate::api::handlers::test_db_helpers as tdh;
        let pool = tdh::try_pool().await?;
        let (user_id, _username) = tdh::create_user(&pool).await;
        let (repo_id, _repo_key, _path) = tdh::create_repo(&pool, "local", "generic").await;
        let peer_id = tdh::register_test_peer(&pool, "sync-claim", "t").await;

        let mut task_ids = Vec::with_capacity(tasks);
        for i in 0..tasks {
            let tag = Uuid::new_v4();
            let Ok(artifact_id) = crate::api::handlers::proxy_helpers::insert_artifact(
                &pool,
                crate::api::handlers::proxy_helpers::NewArtifact {
                    repository_id: repo_id,
                    path: &format!("claim-test/{tag}/{i}.bin"),
                    name: &format!("claim-test-{tag}-{i}"),
                    version: "1.0.0",
                    size_bytes: 3,
                    checksum_sha256: "claim-test",
                    content_type: "application/octet-stream",
                    storage_key: &format!("claim-test/{tag}/{i}"),
                    uploaded_by: user_id,
                },
            )
            .await
            else {
                panic!("insert artifact");
            };

            let task_id: Uuid = arsenal_store::query_scalar(
                "INSERT INTO sync_tasks (peer_instance_id, artifact_id, status, priority) \
                 VALUES ($1, $2, 'pending', 0) RETURNING id",
            )
            .bind(peer_id)
            .bind(artifact_id)
            .fetch_one(&pool)
            .await
            .expect("insert sync task");
            task_ids.push(task_id);
        }

        Some(ClaimFixture {
            pool,
            peer_id,
            repo_id,
            user_id,
            task_ids,
        })
    }

    async fn teardown_claim_fixture(f: &ClaimFixture) {
        use crate::api::handlers::test_db_helpers as tdh;
        let _ = arsenal_store::query("DELETE FROM sync_tasks WHERE peer_instance_id = $1")
            .bind(f.peer_id)
            .execute(&f.pool)
            .await;
        let _ = arsenal_store::query("DELETE FROM peer_instances WHERE id = $1")
            .bind(f.peer_id)
            .execute(&f.pool)
            .await;
        tdh::cleanup(&f.pool, f.repo_id, f.user_id).await;
    }

    async fn claim_all(
        f: &ClaimFixture,
        slots: i64,
        limit: i64,
        worker: &str,
        ttl: f64,
    ) -> Vec<Claimed<TaskRow>> {
        claim_pending_sync_tasks(&f.pool, f.peer_id, slots, limit, 3, worker, ttl)
            .await
            .expect("claim query ok")
    }

    /// Two claimers drain disjoint rows; a claimed row is never handed out
    /// twice while its claim is live — the exactly-once core of the fix.
    #[tokio::test]
    async fn claim_pending_sync_tasks_is_exactly_once() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };

        let first = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        assert_eq!(first.len(), 1, "single pending task must be claimable");
        assert_eq!(first[0].id, f.task_ids[0]);
        assert_eq!(first[0].claimed_by(), "worker-a");

        // Second claimer sees nothing: the row is in_progress with a live claim.
        let second = claim_all(&f, 5, 5, "worker-b", 60.0).await;
        assert!(
            second.is_empty(),
            "a claimed task must not be claimable again while the claim is live"
        );

        // Owner completes; the terminal state is visible and claim columns clear.
        handle_transfer_success(&f.pool, &first[0], 3).await;
        let (status, token): (String, Option<Uuid>) = arsenal_store::query_as(
            "SELECT status::TEXT, claim_token FROM sync_tasks WHERE id = $1",
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("fetch task");
        assert_eq!(status, "completed");
        assert!(token.is_none(), "completion must clear the claim");

        teardown_claim_fixture(&f).await;
    }

    /// #4424: a claimed pacman task carries its file list inside the
    /// replicated metadata document, so the receiving peer's `.files` is
    /// complete; other formats' documents are sent unchanged.
    #[tokio::test]
    async fn claimed_pacman_task_carries_its_file_list() {
        let Some(f) = setup_claim_fixture(2).await else {
            return;
        };
        let artifact_of = |task: Uuid| {
            arsenal_store::query_scalar::<_, Uuid>(
                "SELECT artifact_id FROM sync_tasks WHERE id = $1",
            )
            .bind(task)
            .fetch_one(&f.pool)
        };
        let (pacman, generic) = (
            artifact_of(f.task_ids[0]).await.unwrap(),
            artifact_of(f.task_ids[1]).await.unwrap(),
        );
        for (id, format, metadata) in [
            (
                pacman,
                "pacman",
                serde_json::json!({"filename": "p.pkg.tar"}),
            ),
            (
                generic,
                "maven",
                serde_json::json!({"files": ["kept.class"]}),
            ),
        ] {
            arsenal_store::query(
                "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, $2, $3)",
            )
            .bind(id)
            .bind(format)
            .bind(metadata)
            .execute(&f.pool)
            .await
            .unwrap();
        }
        arsenal_store::query("INSERT INTO pacman_file_lists (artifact_id, files) VALUES ($1, $2)")
            .bind(pacman)
            .bind(vec!["usr/".to_string(), "usr/bin/p".to_string()])
            .execute(&f.pool)
            .await
            .unwrap();

        let claimed = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        let metadata_of = |id: Uuid| {
            claimed
                .iter()
                .find(|t| t.artifact_id == Some(id))
                .and_then(|t| t.artifact_metadata.clone())
                .unwrap()
        };
        assert_eq!(
            metadata_of(pacman),
            serde_json::json!({"filename": "p.pkg.tar", "files": ["usr/", "usr/bin/p"]})
        );
        assert_eq!(
            metadata_of(generic),
            serde_json::json!({"files": ["kept.class"]})
        );
        teardown_claim_fixture(&f).await;
    }

    #[tokio::test]
    async fn push_is_not_claimed_while_delete_for_same_artifact_is_undelivered() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let push_id = f.task_ids[0];
        let delete_id: Uuid = arsenal_store::query_scalar(
            "INSERT INTO sync_tasks (peer_instance_id, artifact_id, task_type, status, priority) \
             SELECT peer_instance_id, artifact_id, 'delete', 'pending', 0 FROM sync_tasks \
             WHERE id = $1 RETURNING id",
        )
        .bind(push_id)
        .fetch_one(&f.pool)
        .await
        .expect("insert delete task");

        let first = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        assert_eq!(
            first.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![delete_id]
        );

        handle_transfer_success(&f.pool, &first[0], 0).await;

        let second = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        assert_eq!(
            second.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![push_id]
        );

        teardown_claim_fixture(&f).await;
    }

    #[tokio::test]
    async fn push_finished_after_concurrent_reupload_is_queued_again() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        arsenal_store::query("UPDATE repositories SET versioning_enabled = true WHERE id = $1")
            .bind(f.repo_id)
            .execute(&f.pool)
            .await
            .expect("enable versioning");

        let claimed = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        let task = &claimed[0];
        arsenal_store::query("UPDATE peer_instances SET active_transfers = 1 WHERE id = $1")
            .bind(f.peer_id)
            .execute(&f.pool)
            .await
            .expect("seed active transfers");

        arsenal_store::query("UPDATE artifacts SET checksum_sha256 = $2 WHERE id = $1")
            .bind(task.artifact_id)
            .bind(format!("{:064x}", 2))
            .execute(&f.pool)
            .await
            .expect("re-upload");
        crate::services::peer_instance_service::PeerInstanceService::new(f.pool.clone())
            .queue_sync_task(f.peer_id, task.artifact_id.expect("push artifact"), 0)
            .await
            .expect("enqueue re-upload");

        let (status, token): (String, Option<Uuid>) = arsenal_store::query_as(
            "SELECT status::TEXT, claim_token FROM sync_tasks WHERE id = $1",
        )
        .bind(task.id)
        .fetch_one(&f.pool)
        .await
        .expect("fetch claimed task");
        assert_eq!(status, "in_progress");
        assert_eq!(token, Some(task.claim_token()));

        handle_transfer_success(&f.pool, task, 3).await;

        let (status, token, retry_count): (String, Option<Uuid>, i32) = arsenal_store::query_as(
            "SELECT status::TEXT, claim_token, retry_count FROM sync_tasks WHERE id = $1",
        )
        .bind(task.id)
        .fetch_one(&f.pool)
        .await
        .expect("fetch finalized task");
        assert_eq!(status, "pending");
        assert!(token.is_none());
        assert_eq!(retry_count, 0);
        let active: i32 = arsenal_store::query_scalar(
            "SELECT active_transfers FROM peer_instances WHERE id = $1",
        )
        .bind(f.peer_id)
        .fetch_one(&f.pool)
        .await
        .expect("fetch peer");
        assert_eq!(active, 0);

        let again = claim_all(&f, 5, 5, "worker-b", 60.0).await;
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].checksum_sha256.trim(), format!("{:064x}", 2));

        teardown_claim_fixture(&f).await;
    }

    #[tokio::test]
    async fn failed_push_of_a_superseded_revision_keeps_a_retry_budget() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        arsenal_store::query("UPDATE repositories SET versioning_enabled = true WHERE id = $1")
            .bind(f.repo_id)
            .execute(&f.pool)
            .await
            .expect("enable versioning");
        arsenal_store::query("UPDATE sync_tasks SET retry_count = 2 WHERE id = $1")
            .bind(f.task_ids[0])
            .execute(&f.pool)
            .await
            .expect("seed retries");

        let claimed = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        let task = &claimed[0];
        arsenal_store::query("UPDATE artifacts SET checksum_sha256 = $2 WHERE id = $1")
            .bind(task.artifact_id)
            .bind(format!("{:064x}", 2))
            .execute(&f.pool)
            .await
            .expect("re-upload");

        handle_transfer_failure(
            &f.pool,
            task,
            "peer unavailable",
            SyncRetryPolicy {
                max_retries: 3,
                backoff_base_secs: 1,
                backoff_max_secs: 1,
            },
        )
        .await;

        let (status, retry_count, token): (String, i32, Option<Uuid>) = arsenal_store::query_as(
            "SELECT status::TEXT, retry_count, claim_token FROM sync_tasks WHERE id = $1",
        )
        .bind(task.id)
        .fetch_one(&f.pool)
        .await
        .expect("fetch task");
        assert_eq!((status.as_str(), retry_count, token), ("pending", 0, None));

        teardown_claim_fixture(&f).await;
    }

    // -----------------------------------------------------------------------
    // #4921: protobuf commit pushes and item-scoped failures
    // -----------------------------------------------------------------------

    #[test]
    fn peer_response_scope_separates_item_rejections_4921() {
        assert_eq!(
            failure_scope_for_peer_response(
                409,
                r#"{"error":"checksum mismatch: expected aa, got bb"}"#
            ),
            FailureScope::Item
        );
        assert_eq!(
            failure_scope_for_peer_response(
                400,
                r#"{"message":"SHA-256 checksum mismatch: declared aa but actual content hashes to bb"}"#
            ),
            FailureScope::Item
        );
        assert_eq!(
            failure_scope_for_peer_response(
                409,
                r#"{"code":"CONFLICT","message":"Artifact version already exists and is immutable"}"#
            ),
            FailureScope::Item
        );
        // #5455: a receiver that replicates the peer as an ordinary writer
        // refuses a released delete and a quota overrun for this item only.
        assert_eq!(
            failure_scope_for_peer_response(
                409,
                r#"{"code":"CONFLICT","message":"Cannot delete an immutable/released artifact"}"#
            ),
            FailureScope::Item
        );
        for status in [403, 413, 507] {
            assert_eq!(
                failure_scope_for_peer_response(
                    status,
                    r#"{"code":"QUOTA_EXCEEDED","message":"Repository storage quota exceeded"}"#
                ),
                FailureScope::Item,
                "{status}"
            );
            assert_eq!(
                failure_scope_for_peer_response(status, "No space left on device"),
                FailureScope::Peer,
                "{status}: a full disk is the peer's problem"
            );
        }
        // An instance at its storage quota refuses with its own code.
        assert_eq!(
            failure_scope_for_peer_response(
                403,
                r#"{"code":"STORAGE_QUOTA_EXCEEDED","message":"Storage quota reached: 1.0 GiB of 1.0 GiB used.","scope":"instance"}"#
            ),
            FailureScope::Item
        );
        // A chunk still in progress is a transient 409.
        assert_eq!(
            failure_scope_for_peer_response(409, "Chunk 0 is already being uploaded"),
            FailureScope::Peer
        );
        for status in [401, 403, 404, 429, 500, 502, 503] {
            assert_eq!(
                failure_scope_for_peer_response(status, "checksum mismatch"),
                FailureScope::Peer,
                "{status}"
            );
        }
    }

    /// Turn the fixture's single artifact into a stored protobuf commit
    /// bundle. `legacy` writes the pre-#4921 row shape (commit digest in
    /// `checksum_sha256`). Returns the bundle bytes and their sha256.
    async fn make_protobuf_commit_row(f: &ClaimFixture, legacy: bool) -> (Vec<u8>, String) {
        use sha2::{Digest, Sha256};
        let bundle = format!("protobuf bundle {}", Uuid::new_v4()).into_bytes();
        let sha = format!("{:x}", Sha256::digest(&bundle));
        let digest = format!("{:x}", Sha256::digest(format!("digest-{sha}")));
        let (artifact_id, storage_key): (Uuid, String) = arsenal_store::query_as(
            "SELECT a.id, a.storage_key FROM sync_tasks st \
             JOIN artifacts a ON a.id = st.artifact_id WHERE st.id = $1",
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("fixture artifact");
        let (backend, path): (String, String) = arsenal_store::query_as(
            "SELECT storage_backend, storage_path FROM repositories WHERE id = $1",
        )
        .bind(f.repo_id)
        .fetch_one(&f.pool)
        .await
        .expect("repo storage");
        assert_eq!(backend, "filesystem");
        let fs = crate::storage::filesystem::FilesystemStorage::new(&path);
        crate::storage::StorageBackend::put(&fs, &storage_key, Bytes::from(bundle.clone()))
            .await
            .expect("store bundle");
        arsenal_store::query(
            "UPDATE artifacts SET path = $2, name = 'acme/pushed', version = $3, \
                 size_bytes = $4, checksum_sha256 = $5, content_type = 'application/gzip' \
             WHERE id = $1",
        )
        .bind(artifact_id)
        .bind(format!("modules/acme/pushed/commits/{digest}"))
        .bind(&digest)
        .bind(bundle.len() as i64)
        .bind(if legacy { &digest } else { &sha })
        .execute(&f.pool)
        .await
        .expect("protobuf commit row");
        arsenal_store::query(
            "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
             VALUES ($1, 'protobuf', $2)",
        )
        .bind(artifact_id)
        .bind(serde_json::json!({ "moduleName": "acme/pushed", "commitDigest": digest }))
        .execute(&f.pool)
        .await
        .expect("protobuf metadata");
        (bundle, sha)
    }

    /// A peer that accepts upload sessions; the session complete answers
    /// `complete_status` with `complete_body`.
    async fn mock_upload_peer(complete_status: u16, complete_body: &str) -> wiremock::MockServer {
        use wiremock::matchers::{method, path, path_regex};
        use wiremock::{Mock, ResponseTemplate};
        let server = wiremock::MockServer::start().await;
        let session_id = Uuid::new_v4();
        Mock::given(method("POST"))
            .and(path("/api/v1/uploads"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(serde_json::json!({ "session_id": session_id })),
            )
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(format!("/api/v1/uploads/{session_id}")))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(r"^/api/v1/uploads/[^/]+/complete$"))
            .respond_with(ResponseTemplate::new(complete_status).set_body_string(complete_body))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        server
    }

    fn fast_retry_policy() -> SyncRetryPolicy {
        SyncRetryPolicy {
            max_retries: 3,
            backoff_base_secs: 300,
            backoff_max_secs: 300,
        }
    }

    async fn run_claimed_transfer(
        f: &ClaimFixture,
        server: &wiremock::MockServer,
    ) -> Result<(), String> {
        let claimed = claim_all(f, 5, 5, "worker-4921", 60.0).await;
        assert_eq!(claimed.len(), 1);
        let registry = Arc::new(StorageRegistry::new(
            HashMap::new(),
            "filesystem".to_string(),
        ));
        execute_transfer(
            &f.pool,
            &reqwest::Client::new(),
            registry,
            &claimed[0],
            &server.uri(),
            "peer-key",
            fast_retry_policy(),
        )
        .await
    }

    /// The checksum the worker declared when it opened the peer session, and
    /// the bytes it sent.
    async fn sent_session(server: &wiremock::MockServer) -> (String, Vec<u8>) {
        let requests = server.received_requests().await.expect("recorded requests");
        let init = requests
            .iter()
            .find(|r| r.method.as_str() == "POST")
            .expect("session init");
        let body: serde_json::Value = serde_json::from_slice(&init.body).unwrap();
        let sent: Vec<u8> = requests
            .iter()
            .filter(|r| r.method.as_str() == "PATCH")
            .flat_map(|r| r.body.clone())
            .collect();
        (body["checksum_sha256"].as_str().unwrap().to_string(), sent)
    }

    const IMMUTABLE_409: &str =
        r#"{"code":"CONFLICT","message":"Artifact version already exists and is immutable"}"#;

    /// Store fresh bytes as the fixture's single artifact and return its
    /// `(path, repository key, sha256)`. `chunked` adds a metadata document,
    /// which sends the push through the upload-session path.
    async fn store_fixture_artifact_5627(
        f: &ClaimFixture,
        chunked: bool,
    ) -> (String, String, String) {
        use sha2::{Digest, Sha256};
        let bytes = format!("restored bytes {}", Uuid::new_v4()).into_bytes();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        let (artifact_id, storage_key): (Uuid, String) = arsenal_store::query_as(
            "SELECT a.id, a.storage_key FROM sync_tasks st \
             JOIN artifacts a ON a.id = st.artifact_id WHERE st.id = $1",
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("fixture artifact");
        let storage_path: String =
            arsenal_store::query_scalar("SELECT storage_path FROM repositories WHERE id = $1")
                .bind(f.repo_id)
                .fetch_one(&f.pool)
                .await
                .expect("repo storage");
        let fs = crate::storage::filesystem::FilesystemStorage::new(&storage_path);
        crate::storage::StorageBackend::put(&fs, &storage_key, Bytes::from(bytes.clone()))
            .await
            .expect("store bytes");
        arsenal_store::query(
            "UPDATE artifacts SET size_bytes = $2, checksum_sha256 = $3 WHERE id = $1",
        )
        .bind(artifact_id)
        .bind(bytes.len() as i64)
        .bind(&sha)
        .execute(&f.pool)
        .await
        .expect("artifact row");
        if chunked {
            arsenal_store::query(
                "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
                 VALUES ($1, 'generic', $2)",
            )
            .bind(artifact_id)
            .bind(serde_json::json!({ "note": "5627" }))
            .execute(&f.pool)
            .await
            .expect("metadata");
        }
        let (path, _, key) = task_address(f, f.task_ids[0]).await;
        (path, key, sha)
    }

    /// The peer's artifact metadata route answers `checksum_sha256 = held`.
    async fn mount_peer_metadata_5627(
        server: &wiremock::MockServer,
        key: &str,
        path: &str,
        held: &str,
    ) {
        use wiremock::matchers::{method, path as url_path};
        use wiremock::{Mock, ResponseTemplate};
        Mock::given(method("GET"))
            .and(url_path(format!(
                "/api/v1/repositories/{key}/artifacts/{path}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "path": path,
                "checksum_sha256": held,
            })))
            .mount(server)
            .await;
    }

    /// `(status, retry_count, error_message, peer consecutive_failures,
    /// peer transfer_failures_total)` after the transfer.
    async fn push_outcome_5627(f: &ClaimFixture) -> (String, i32, Option<String>, i32, i64) {
        let (status, retries, error): (String, i32, Option<String>) = arsenal_store::query_as(
            "SELECT status::TEXT, retry_count, error_message FROM sync_tasks WHERE id = $1",
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("task");
        let (consecutive, failures): (i32, i64) = arsenal_store::query_as(
            "SELECT consecutive_failures, transfer_failures_total::BIGINT \
             FROM peer_instances WHERE id = $1",
        )
        .bind(f.peer_id)
        .fetch_one(&f.pool)
        .await
        .expect("peer");
        (status, retries, error, consecutive, failures)
    }

    /// A peer whose single-request PUT of the artifact answers the 409
    /// immutable refusal, and whose metadata route reports `held`.
    async fn immutable_put_peer_5627(key: &str, path: &str, held: &str) -> wiremock::MockServer {
        use wiremock::matchers::{method, path as url_path};
        use wiremock::{Mock, ResponseTemplate};
        let server = wiremock::MockServer::start().await;
        Mock::given(method("PUT"))
            .and(url_path(format!(
                "/api/v1/repositories/{key}/artifacts/{path}"
            )))
            .respond_with(ResponseTemplate::new(409).set_body_string(IMMUTABLE_409))
            .expect(1)
            .mount(&server)
            .await;
        mount_peer_metadata_5627(&server, key, path, held).await;
        server
    }

    /// #5627: a restore re-arms the push to a peer that never applied the
    /// delete, so the peer still holds the same bytes and refuses the
    /// overwrite with 409 immutable. That push is already applied: the task
    /// completes on the first attempt, with no failure charged to the task or
    /// the peer.
    #[tokio::test]
    async fn push_refused_as_immutable_for_identical_bytes_is_applied_5627() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let (path, key, sha) = store_fixture_artifact_5627(&f, false).await;
        let server = immutable_put_peer_5627(&key, &path, &sha.to_ascii_uppercase()).await;

        let result = run_claimed_transfer(&f, &server).await;
        let outcome = push_outcome_5627(&f).await;
        teardown_claim_fixture(&f).await;

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            outcome,
            ("completed".to_string(), 0, None, 0, 0),
            "an identical-bytes 409 is an applied push, not a failed task"
        );
        server.verify().await;
    }

    /// #5627 control: a 409 immutable for DIFFERENT bytes is still a failed
    /// push (an item rejection, #4921), and so is one the peer's metadata
    /// cannot confirm.
    #[tokio::test]
    async fn push_refused_as_immutable_for_other_bytes_still_fails_5627() {
        for held in [Some("0".repeat(64)), None] {
            let Some(f) = setup_claim_fixture(1).await else {
                return;
            };
            let (path, key, _sha) = store_fixture_artifact_5627(&f, false).await;
            let server = match &held {
                Some(held) => immutable_put_peer_5627(&key, &path, held).await,
                // No metadata route: the lookup 404s.
                None => {
                    use wiremock::matchers::method;
                    use wiremock::{Mock, ResponseTemplate};
                    let server = wiremock::MockServer::start().await;
                    Mock::given(method("PUT"))
                        .respond_with(ResponseTemplate::new(409).set_body_string(IMMUTABLE_409))
                        .mount(&server)
                        .await;
                    server
                }
            };

            let result = run_claimed_transfer(&f, &server).await;
            let (status, _, error, consecutive, failures) = push_outcome_5627(&f).await;
            teardown_claim_fixture(&f).await;

            assert!(result.is_err(), "{held:?}: {result:?}");
            assert_eq!(status, "failed", "{held:?}");
            assert!(
                error.as_deref().is_some_and(|e| e.contains("immutable")),
                "{held:?}: {error:?}"
            );
            assert_eq!(
                (consecutive, failures),
                (0, 1),
                "{held:?}: an item rejection"
            );
        }
    }

    /// #5627 on the upload-session path: the session complete answers the
    /// 409 immutable refusal for bytes the peer already holds.
    #[tokio::test]
    async fn chunked_push_refused_as_immutable_for_identical_bytes_is_applied_5627() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let (path, key, sha) = store_fixture_artifact_5627(&f, true).await;
        let server = mock_upload_peer(409, IMMUTABLE_409).await;
        mount_peer_metadata_5627(&server, &key, &path, &sha).await;

        let result = run_claimed_transfer(&f, &server).await;
        let outcome = push_outcome_5627(&f).await;
        let sessions = server
            .received_requests()
            .await
            .expect("recorded requests")
            .iter()
            .filter(|r| r.method.as_str() == "POST")
            .count();
        teardown_claim_fixture(&f).await;

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(sessions, 1, "the push took the upload-session path once");
        assert_eq!(outcome, ("completed".to_string(), 0, None, 0, 0));
    }

    /// #4921: a protobuf commit row written before the fix still pushes. The
    /// worker sends the sha256 of the stored bundle (what the peer verifies),
    /// not the commit digest held in the row, and repairs the row.
    #[tokio::test]
    async fn legacy_protobuf_commit_row_pushes_with_bundle_sha256_4921() {
        use sha2::{Digest, Sha256};
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let (bundle, sha) = make_protobuf_commit_row(&f, true).await;
        let server = mock_upload_peer(200, "{}").await;

        let result = run_claimed_transfer(&f, &server).await;
        let (declared, sent) = sent_session(&server).await;
        let (status, row_checksum): (String, String) = arsenal_store::query_as(
            "SELECT st.status::TEXT, a.checksum_sha256 FROM sync_tasks st \
             JOIN artifacts a ON a.id = st.artifact_id WHERE st.id = $1",
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("task");
        teardown_claim_fixture(&f).await;

        assert_eq!(sent, bundle);
        assert_eq!(
            declared,
            format!("{:x}", Sha256::digest(&sent)),
            "the declared checksum must be the sha256 of the pushed bytes"
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(status, "completed");
        assert_eq!(row_checksum.trim(), sha, "the legacy row is repaired");
    }

    /// #4916: a `_labels` row written before #4889 has no stored document.
    /// The worker rebuilds it from the inline label map before pushing, so a
    /// peer's initial sync does not fail on a zero-byte object.
    #[tokio::test]
    async fn legacy_protobuf_label_row_is_rebuilt_before_push_4916() {
        use sha2::{Digest, Sha256};
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let artifact_id: Uuid =
            arsenal_store::query_scalar("SELECT artifact_id FROM sync_tasks WHERE id = $1")
                .bind(f.task_ids[0])
                .fetch_one(&f.pool)
                .await
                .expect("fixture artifact id");
        let legacy_path = "modules/acme/legacy/_labels";
        arsenal_store::query(
            "UPDATE artifacts SET path = $2, name = 'acme/legacy', version = '_labels', \
                 size_bytes = 0, checksum_sha256 = 'none', \
                 content_type = 'application/json', storage_key = $2 \
             WHERE id = $1",
        )
        .bind(artifact_id)
        .bind(legacy_path)
        .execute(&f.pool)
        .await
        .expect("legacy label row");
        arsenal_store::query(
            "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
             VALUES ($1, 'protobuf', $2) \
             ON CONFLICT (artifact_id) DO UPDATE SET metadata = EXCLUDED.metadata",
        )
        .bind(artifact_id)
        .bind(serde_json::json!({"labels": {"main": "commit-a"}}))
        .execute(&f.pool)
        .await
        .expect("legacy label metadata");
        let server = mock_upload_peer(200, "{}").await;

        let result = run_claimed_transfer(&f, &server).await;
        let (declared, sent) = sent_session(&server).await;
        let (status, size, checksum, storage_key, metadata): (
            String,
            i64,
            String,
            String,
            serde_json::Value,
        ) = arsenal_store::query_as(
            "SELECT st.status::TEXT, a.size_bytes, a.checksum_sha256, a.storage_key, am.metadata \
             FROM sync_tasks st JOIN artifacts a ON a.id = st.artifact_id \
             JOIN artifact_metadata am ON am.artifact_id = a.id \
             WHERE st.id = $1",
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("repaired label row");
        teardown_claim_fixture(&f).await;

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(status, "completed");
        let sent_json: serde_json::Value = serde_json::from_slice(&sent).expect("label JSON");
        assert_eq!(sent_json["labels"]["main"], "commit-a");
        assert_eq!(sent_json["revision"], 1);
        assert_eq!(
            declared,
            format!("{:x}", Sha256::digest(&sent)),
            "the declared checksum must be the sha256 of the rebuilt bytes"
        );
        assert!(size > 0, "the rebuilt label row must have bytes");
        assert_eq!(checksum.trim(), declared);
        assert_ne!(
            storage_key, legacy_path,
            "the row must point at a content-addressed object"
        );
        assert_eq!(metadata["revision"], 1);
    }

    #[tokio::test]
    async fn failed_transfers_demote_the_peer_6030() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        make_protobuf_commit_row(&f, false).await;
        arsenal_store::query(
            "UPDATE peer_instances SET status = 'syncing', consecutive_failures = $2 \
             WHERE id = $1",
        )
        .bind(f.peer_id)
        .bind(PEER_DEGRADED_FAILURE_THRESHOLD - 1)
        .execute(&f.pool)
        .await
        .expect("seed failures");
        let flaky = mock_upload_peer(503, "unavailable").await;

        let result = run_claimed_transfer(&f, &flaky).await;
        let (status, _) = peer_state(&f.pool, f.peer_id).await;
        teardown_claim_fixture(&f).await;

        assert!(result.is_err());
        assert_eq!(status, "degraded");
    }

    /// #4921: a permanent rejection of one artifact (409 checksum mismatch)
    /// fails that task for good but must not back off the whole peer; a
    /// transient 5xx still does.
    #[tokio::test]
    async fn item_rejection_does_not_back_off_the_peer_4921() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        make_protobuf_commit_row(&f, false).await;
        let server =
            mock_upload_peer(409, r#"{"error":"checksum mismatch: expected aa, got bb"}"#).await;

        let result = run_claimed_transfer(&f, &server).await;
        let (backoff_set, consecutive, active): (bool, i32, i32) = arsenal_store::query_as(
            "SELECT backoff_until IS NOT NULL AND backoff_until > NOW(), \
                    consecutive_failures, active_transfers \
             FROM peer_instances WHERE id = $1",
        )
        .bind(f.peer_id)
        .fetch_one(&f.pool)
        .await
        .expect("peer");
        let (status, retry_count, max_retries): (String, i32, i32) = arsenal_store::query_as(
            "SELECT status::TEXT, retry_count, max_retries FROM sync_tasks WHERE id = $1",
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("task");

        // Control: a transient failure of the same task backs the peer off.
        arsenal_store::query(
            "UPDATE sync_tasks SET status = 'pending', retry_count = 0, \
                 completed_at = NULL, error_message = NULL WHERE id = $1",
        )
        .bind(f.task_ids[0])
        .execute(&f.pool)
        .await
        .expect("reset task");
        let flaky = mock_upload_peer(503, "unavailable").await;
        let transient = run_claimed_transfer(&f, &flaky).await;
        let transient_backoff: bool = arsenal_store::query_scalar(
            "SELECT backoff_until IS NOT NULL AND backoff_until > NOW() \
             FROM peer_instances WHERE id = $1",
        )
        .bind(f.peer_id)
        .fetch_one(&f.pool)
        .await
        .expect("peer");
        teardown_claim_fixture(&f).await;

        assert!(result.is_err());
        assert!(
            !backoff_set,
            "a per-artifact rejection must not put the peer into backoff"
        );
        assert_eq!(consecutive, 0);
        assert_eq!(active, 0);
        assert_eq!(status, "failed");
        assert!(
            retry_count >= max_retries.max(fast_retry_policy().max_retries),
            "the rejected task must not be reset for retry ({retry_count}/{max_retries})"
        );
        assert!(transient.is_err());
        assert!(transient_backoff, "a 503 still backs the peer off");
    }

    /// `(artifact path, repository id, repository key)` of the fixture's task.
    async fn task_address(f: &ClaimFixture, task_id: Uuid) -> (String, Uuid, String) {
        arsenal_store::query_as(
            "SELECT a.path, r.id, r.key FROM sync_tasks st \
             JOIN artifacts a ON a.id = st.artifact_id \
             JOIN repositories r ON r.id = a.repository_id WHERE st.id = $1",
        )
        .bind(task_id)
        .fetch_one(&f.pool)
        .await
        .expect("task address")
    }

    /// #5624: a delete task outlives its artifact row (purge, `?permanent`,
    /// repository delete): the row's removal nulls `artifact_id` instead of
    /// cascading, and the worker still claims the task and sends the delete
    /// to the peer by the repository key and path the task carries.
    #[tokio::test]
    async fn delete_of_a_removed_artifact_reaches_the_peer_by_path_5624() {
        use wiremock::matchers::{method, path as url_path};
        use wiremock::{Mock, ResponseTemplate};
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let task_id = f.task_ids[0];
        let (path, repo_id, repo_key) = task_address(&f, task_id).await;
        arsenal_store::query(
            "UPDATE sync_tasks SET task_type = 'delete', target_repository_id = $2, \
                 target_repository_key = $3, target_path = $4 \
             WHERE id = $1",
        )
        .bind(task_id)
        .bind(repo_id)
        .bind(&repo_key)
        .bind(&path)
        .execute(&f.pool)
        .await
        .expect("address the delete");
        arsenal_store::query(
            "DELETE FROM artifacts WHERE id = (SELECT artifact_id FROM sync_tasks WHERE id = $1)",
        )
        .bind(task_id)
        .execute(&f.pool)
        .await
        .expect("hard-delete the artifact");
        let survived: Option<Option<Uuid>> =
            arsenal_store::query_scalar("SELECT artifact_id FROM sync_tasks WHERE id = $1")
                .bind(task_id)
                .fetch_optional(&f.pool)
                .await
                .expect("read task");

        let server = wiremock::MockServer::start().await;
        let expected = format!("/api/v1/repositories/{repo_key}/artifacts/{path}");
        Mock::given(method("DELETE"))
            .and(url_path(expected.as_str()))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let result = run_claimed_transfer(&f, &server).await;
        // `None` once finished: the sweep (run concurrently by another test)
        // removes a completed delete whose artifact row is gone.
        let status: Option<String> =
            arsenal_store::query_scalar("SELECT status::TEXT FROM sync_tasks WHERE id = $1")
                .bind(task_id)
                .fetch_optional(&f.pool)
                .await
                .expect("task");
        teardown_claim_fixture(&f).await;

        assert_eq!(
            survived,
            Some(None),
            "removing the artifact must keep its delete task, with artifact_id NULL"
        );
        assert!(result.is_ok(), "{result:?}");
        assert!(
            matches!(status.as_deref(), Some("completed") | None),
            "the delete must finish: {status:?}"
        );
        server.verify().await;
    }

    /// #5624/#5699: after a purge, a re-upload to the same path is pushed
    /// only once the removed artifact's delete has been delivered. The delete
    /// is never superseded by the push: the peer still holds the removed
    /// bytes at that path and refuses the push with `409` (immutable) until
    /// they are gone. The delete is matched by repository KEY and path: here
    /// it names a different repository id, as it does when the repository was
    /// deleted and re-created under the same key.
    #[tokio::test]
    async fn push_after_a_purge_waits_for_the_old_delete_5624() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let push_id = f.task_ids[0];
        let (path, _repo_id, repo_key) = task_address(&f, push_id).await;
        let recreated_from = Uuid::new_v4();
        // In flight under a live claim of another worker, so crash recovery
        // (`recover_expired_sync_task_claims`, run by other tests) leaves it.
        let delete_id: Uuid = arsenal_store::query_scalar(
            "INSERT INTO sync_tasks (peer_instance_id, artifact_id, task_type, status, \
                 started_at, claimed_by, claim_token, claim_expires_at, \
                 target_repository_id, target_repository_key, target_path) \
             VALUES ($1, NULL, 'delete', 'in_progress', NOW(), 'worker-other', \
                     gen_random_uuid(), NOW() + INTERVAL '10 minutes', $2, $3, $4) \
             RETURNING id",
        )
        .bind(f.peer_id)
        .bind(recreated_from)
        .bind(&repo_key)
        .bind(&path)
        .fetch_one(&f.pool)
        .await
        .expect("insert removed artifact's delete");

        let while_in_flight = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        arsenal_store::query(
            "UPDATE sync_tasks SET status = 'pending', started_at = NULL, claimed_by = NULL, \
                 claim_token = NULL, claim_expires_at = NULL WHERE id = $1",
        )
        .bind(delete_id)
        .execute(&f.pool)
        .await
        .expect("delete back to pending");
        let while_pending = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        arsenal_store::query(
            "UPDATE sync_tasks SET status = 'completed', completed_at = NOW(), \
                 claimed_by = NULL, claim_token = NULL, claim_expires_at = NULL WHERE id = $1",
        )
        .bind(delete_id)
        .execute(&f.pool)
        .await
        .expect("delete delivered");
        let after = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        teardown_claim_fixture(&f).await;

        assert!(
            while_in_flight.is_empty(),
            "a push must not race an in-flight delete of the same key and path"
        );
        assert_eq!(
            while_pending.iter().map(|t| t.id).collect::<Vec<_>>(),
            [delete_id],
            "#5699: a pending delete at the same key and path goes out first; \
             the push must neither cancel it nor run beside it"
        );
        assert_eq!(after.iter().map(|t| t.id).collect::<Vec<_>>(), [push_id]);
    }

    /// #5624/#5699: a delete of a removed artifact runs for every peer it was
    /// queued for, whether or not the re-uploaded artifact at its path is
    /// pushed there. The peer the re-upload goes to gets the delete first
    /// (its push waits); a peer whose subscription is disabled, or whose sync
    /// policy excludes the new artifact, gets no push and loses the removed
    /// bytes.
    #[tokio::test]
    async fn delete_of_a_removed_artifact_runs_for_every_peer_5624() {
        use crate::services::peer_instance_service::{PeerInstanceService, PublishedArtifact};
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let (path, repo_id, repo_key) = task_address(&f, f.task_ids[0]).await;
        let artifact_id: Uuid =
            arsenal_store::query_scalar("SELECT artifact_id FROM sync_tasks WHERE id = $1")
                .bind(f.task_ids[0])
                .fetch_one(&f.pool)
                .await
                .expect("artifact");
        arsenal_store::query("DELETE FROM sync_tasks WHERE id = $1")
            .bind(f.task_ids[0])
            .execute(&f.pool)
            .await
            .expect("drop the fixture push");
        let tag = Uuid::new_v4().simple().to_string();
        let policy_id: Uuid = arsenal_store::query_scalar(
            "INSERT INTO sync_policies \
                 (name, repo_selector, peer_selector, artifact_filter, precedence) \
             VALUES ($1, $2, '{}'::jsonb, $3, 0) RETURNING id",
        )
        .bind(format!("purge-reupload-exclude-{tag}"))
        .bind(serde_json::json!({ "match_repos": [repo_id] }))
        .bind(serde_json::json!({ "exclude_paths": [path.clone()] }))
        .fetch_one(&f.pool)
        .await
        .expect("policy");
        let mut peers = Vec::new();
        for (label, enabled, policy) in [
            ("pushed", true, None),
            ("disabled", false, None),
            ("excluded", true, Some(policy_id)),
        ] {
            let peer = if label == "pushed" {
                f.peer_id
            } else {
                crate::api::handlers::test_db_helpers::register_test_peer(&f.pool, label, &tag)
                    .await
            };
            arsenal_store::query(
                "INSERT INTO peer_repo_subscriptions \
                     (peer_instance_id, repository_id, sync_enabled, replication_mode, policy_id) \
                 VALUES ($1, $2, $3, 'push', $4)",
            )
            .bind(peer)
            .bind(repo_id)
            .bind(enabled)
            .bind(policy)
            .execute(&f.pool)
            .await
            .expect("subscribe");
            let delete_id: Uuid = arsenal_store::query_scalar(
                "INSERT INTO sync_tasks (peer_instance_id, artifact_id, task_type, status, \
                     target_repository_id, target_repository_key, target_path) \
                 VALUES ($1, NULL, 'delete', 'pending', $2, $3, $4) RETURNING id",
            )
            .bind(peer)
            .bind(repo_id)
            .bind(&repo_key)
            .bind(&path)
            .fetch_one(&f.pool)
            .await
            .expect("removed artifact's delete");
            peers.push((label, peer, delete_id));
        }
        // The re-upload's push fan-out, as upload does it.
        let queued = PeerInstanceService::new(f.pool.clone())
            .queue_push_sync_tasks(&PublishedArtifact {
                id: artifact_id,
                repository_id: repo_id,
                path: &path,
                size_bytes: 3,
                created_at: Utc::now(),
            })
            .await;

        let mut outcomes = Vec::new();
        for (label, peer, delete_id) in &peers {
            let claimed = claim_pending_sync_tasks(&f.pool, *peer, 5, 5, 3, "worker-a", 60.0)
                .await
                .expect("claim");
            let status: String =
                arsenal_store::query_scalar("SELECT status::TEXT FROM sync_tasks WHERE id = $1")
                    .bind(delete_id)
                    .fetch_one(&f.pool)
                    .await
                    .expect("delete status");
            let kinds: Vec<String> = claimed.iter().map(|t| t.task_type.clone()).collect();
            outcomes.push((*label, status, kinds));
        }
        for (label, peer, _) in &peers {
            if *label != "pushed" {
                let _ = arsenal_store::query("DELETE FROM peer_instances WHERE id = $1")
                    .bind(peer)
                    .execute(&f.pool)
                    .await;
            }
        }
        teardown_claim_fixture(&f).await;
        let _ = arsenal_store::query("DELETE FROM sync_policies WHERE id = $1")
            .bind(policy_id)
            .execute(&f.pool)
            .await;

        assert_eq!(queued, 1, "only the enabled, unfiltered peer gets the push");
        assert_eq!(
            outcomes,
            vec![
                (
                    "pushed",
                    "in_progress".to_string(),
                    vec!["delete".to_string()]
                ),
                (
                    "disabled",
                    "in_progress".to_string(),
                    vec!["delete".to_string()]
                ),
                (
                    "excluded",
                    "in_progress".to_string(),
                    vec!["delete".to_string()]
                ),
            ],
            "the delete runs everywhere; the pushed peer's push waits for it"
        );
    }

    /// #5624: with `ON DELETE SET NULL` the rows the cascade used to remove
    /// stay behind; the sweep removes the ones with nothing to deliver and
    /// keeps a delete still on its way to the peer.
    #[tokio::test]
    async fn sweep_removes_finished_tasks_of_removed_artifacts_5624() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let insert = |task_type: &'static str, status: &'static str, addressed: bool| {
            arsenal_store::query_scalar::<_, Uuid>(
                "INSERT INTO sync_tasks (peer_instance_id, artifact_id, task_type, status, \
                     target_repository_key, target_path) \
                 VALUES ($1, NULL, $2, $3::text::sync_status, \
                         CASE WHEN $4 THEN 'repo' END, CASE WHEN $4 THEN 'gone.bin' END) \
                 RETURNING id",
            )
            .bind(f.peer_id)
            .bind(task_type)
            .bind(status)
            .bind(addressed)
            .fetch_one(&f.pool)
        };
        let push = insert("push", "completed", false).await.unwrap();
        let done = insert("delete", "completed", true).await.unwrap();
        let unaddressed = insert("delete", "pending", false).await.unwrap();
        let pending = insert("delete", "pending", true).await.unwrap();
        let failed = insert("delete", "failed", true).await.unwrap();

        // Other tests' rows may be swept too; loop until this fixture's are.
        while sweep_orphaned_sync_tasks(&f.pool).await.expect("sweep") > 0 {}
        let left: Vec<Uuid> = arsenal_store::query_scalar(
            "SELECT id FROM sync_tasks WHERE peer_instance_id = $1 AND artifact_id IS NULL \
             ORDER BY id",
        )
        .bind(f.peer_id)
        .fetch_all(&f.pool)
        .await
        .expect("left");
        let live_push_kept: bool =
            arsenal_store::query_scalar("SELECT EXISTS (SELECT 1 FROM sync_tasks WHERE id = $1)")
                .bind(f.task_ids[0])
                .fetch_one(&f.pool)
                .await
                .expect("live push");
        teardown_claim_fixture(&f).await;

        let mut kept = vec![pending, failed];
        kept.sort();
        assert_eq!(left, kept, "swept {push}, {done} and {unaddressed}");
        assert!(live_push_kept, "a task of a live artifact is never swept");
    }

    /// #5455: a receiver that refuses a mirrored delete of a released
    /// artifact (the peer key is not an administrator's token there, so the
    /// delete is an ordinary writer's) fails that delete task only; the peer
    /// is not backed off, so its other deliveries continue.
    #[tokio::test]
    async fn refused_released_delete_does_not_back_off_the_peer_5455() {
        use wiremock::matchers::method;
        use wiremock::{Mock, ResponseTemplate};
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        arsenal_store::query("UPDATE sync_tasks SET task_type = 'delete' WHERE id = $1")
            .bind(f.task_ids[0])
            .execute(&f.pool)
            .await
            .expect("delete task");
        let server = wiremock::MockServer::start().await;
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(409).set_body_string(
                r#"{"code":"CONFLICT","message":"Cannot delete an immutable/released artifact"}"#,
            ))
            .mount(&server)
            .await;

        let result = run_claimed_transfer(&f, &server).await;
        let (backoff_set, consecutive): (bool, i32) = arsenal_store::query_as(
            "SELECT backoff_until IS NOT NULL AND backoff_until > NOW(), consecutive_failures \
             FROM peer_instances WHERE id = $1",
        )
        .bind(f.peer_id)
        .fetch_one(&f.pool)
        .await
        .expect("peer");
        let status: String =
            arsenal_store::query_scalar("SELECT status::TEXT FROM sync_tasks WHERE id = $1")
                .bind(f.task_ids[0])
                .fetch_one(&f.pool)
                .await
                .expect("task");
        teardown_claim_fixture(&f).await;

        assert!(result.is_err());
        assert!(
            !backoff_set,
            "a refused released delete must not back off the peer"
        );
        assert_eq!(consecutive, 0);
        assert_eq!(status, "failed");
    }

    /// The in-statement live-claim count caps the batch at the peer's
    /// concurrency limit even when the stale active_transfers snapshot
    /// suggests more slots are free.
    #[tokio::test]
    async fn claim_pending_sync_tasks_caps_at_live_concurrency() {
        let Some(f) = setup_claim_fixture(3).await else {
            return;
        };

        // available_slots (from the stale counter) says 5, but the true peer
        // limit is 2: the claim must hand out at most 2.
        let batch = claim_all(&f, 5, 2, "worker-a", 60.0).await;
        assert_eq!(batch.len(), 2, "claim must honor the concurrency limit");

        // With 2 live claims outstanding the peer is saturated.
        let extra = claim_all(&f, 5, 2, "worker-b", 60.0).await;
        assert!(extra.is_empty(), "saturated peer must yield no more claims");

        // Completing one frees a slot for the remaining task.
        handle_transfer_success(&f.pool, &batch[0], 3).await;
        let refill = claim_all(&f, 5, 2, "worker-b", 60.0).await;
        assert_eq!(refill.len(), 1, "finished claim must free one slot");

        teardown_claim_fixture(&f).await;
    }

    /// Expired claims are recovered to pending (crash recovery), and a stale
    /// owner's token can no longer finalize the row afterwards.
    #[tokio::test]
    async fn expired_sync_task_claims_recover_and_fence_stale_owner() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };

        // Claim with an already-expired TTL to simulate a dead owner.
        let stale = claim_all(&f, 5, 5, "worker-dead", -1.0).await;
        assert_eq!(stale.len(), 1);

        // The recovery is instance-wide: its count includes expired claims
        // other tests leave on the shared database, and a concurrent test's
        // recovery may take this row first. Assert on this task's row only
        // (#5818).
        recover_expired_sync_task_claims(&f.pool)
            .await
            .expect("recovery query ok");

        let (status, token): (String, Option<Uuid>) = arsenal_store::query_as(
            "SELECT status::TEXT, claim_token FROM sync_tasks WHERE id = $1",
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("fetch task");
        assert_eq!(status, "pending", "recovered task must be pending again");
        assert!(token.is_none(), "recovery must clear the claim");

        // A new owner claims the recovered task...
        let fresh = claim_all(&f, 5, 5, "worker-new", 60.0).await;
        assert_eq!(fresh.len(), 1);

        // ...and the dead owner's finalizers are fenced by the token check.
        handle_transfer_success(&f.pool, &stale[0], 999).await;
        let (status, bytes): (String, i64) = arsenal_store::query_as(
            "SELECT status::TEXT, bytes_transferred FROM sync_tasks WHERE id = $1",
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("fetch task");
        assert_eq!(
            status, "in_progress",
            "stale owner must not complete a re-claimed task"
        );
        assert_eq!(bytes, 0, "stale owner must not write bytes_transferred");

        teardown_claim_fixture(&f).await;
    }

    /// Rows left `in_progress` by pre-claim code have no claim token or expiry.
    /// They must not occupy peer capacity forever after the claim columns land.
    #[tokio::test]
    async fn legacy_in_progress_sync_task_without_claim_metadata_recovers() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };

        arsenal_store::query(
            r#"
            UPDATE sync_tasks
            SET status = 'in_progress',
                started_at = NOW(),
                claimed_by = NULL,
                claim_token = NULL,
                claim_expires_at = NULL
            WHERE id = $1
            "#,
        )
        .bind(f.task_ids[0])
        .execute(&f.pool)
        .await
        .expect("seed legacy in_progress task");
        arsenal_store::query("UPDATE peer_instances SET active_transfers = 1 WHERE id = $1")
            .bind(f.peer_id)
            .execute(&f.pool)
            .await
            .expect("seed active transfer counter");

        // Instance-wide, like the test above: the row and its peer's counter
        // are what this test owns, not the returned count (#5818).
        recover_expired_sync_task_claims(&f.pool)
            .await
            .expect("recovery query ok");

        let (status, token, claim_expires_at, active_transfers): (
            String,
            Option<Uuid>,
            Option<chrono::DateTime<Utc>>,
            i32,
        ) = arsenal_store::query_as(
            r#"
            SELECT st.status::TEXT, st.claim_token, st.claim_expires_at, p.active_transfers
            FROM sync_tasks st
            JOIN peer_instances p ON p.id = st.peer_instance_id
            WHERE st.id = $1
            "#,
        )
        .bind(f.task_ids[0])
        .fetch_one(&f.pool)
        .await
        .expect("fetch recovered task");

        assert_eq!(status, "pending");
        assert!(token.is_none(), "recovery must clear claim_token");
        assert!(
            claim_expires_at.is_none(),
            "recovery must clear claim_expires_at"
        );
        assert_eq!(
            active_transfers, 0,
            "recovery must compensate the peer transfer counter"
        );

        teardown_claim_fixture(&f).await;
    }

    /// Policy re-evaluation must not reset a live claimed row back to
    /// `pending`; otherwise the owner later loses its token-fenced finalizer
    /// and leaks the peer's active transfer counter.
    #[tokio::test]
    async fn sync_policy_reevaluation_preserves_live_claim_and_finalizes() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };

        let svc = SyncPolicyService::new(f.pool.clone());
        let policy = svc
            .create_policy(CreateSyncPolicyRequest {
                name: format!("sync-claim-policy-{}", Uuid::new_v4()),
                description: "preserve live sync task claims".to_string(),
                enabled: true,
                repo_selector: RepoSelector {
                    match_repos: vec![f.repo_id],
                    ..Default::default()
                },
                peer_selector: PeerSelector {
                    match_peers: vec![f.peer_id],
                    ..Default::default()
                },
                replication_mode: "push".to_string(),
                priority: 0,
                artifact_filter: ArtifactFilter::default(),
                precedence: 100,
            })
            .await
            .expect("create sync policy");

        let claimed = claim_all(&f, 5, 5, "worker-a", 60.0).await;
        assert_eq!(claimed.len(), 1, "task must be claimable");
        let task = &claimed[0];
        let claim_token = task.claim_token();

        arsenal_store::query("UPDATE peer_instances SET active_transfers = 1 WHERE id = $1")
            .bind(f.peer_id)
            .execute(&f.pool)
            .await
            .expect("seed active transfer counter");

        svc.evaluate_for_artifact(task.artifact_id.expect("push artifact"))
            .await
            .expect("re-evaluate artifact policy");

        let (status, token, claimed_by): (String, Option<Uuid>, Option<String>) =
            arsenal_store::query_as(
                "SELECT status::TEXT, claim_token, claimed_by FROM sync_tasks WHERE id = $1",
            )
            .bind(task.id)
            .fetch_one(&f.pool)
            .await
            .expect("fetch task after policy re-evaluation");
        assert_eq!(status, "in_progress");
        assert_eq!(token, Some(claim_token), "policy must preserve claim token");
        assert_eq!(
            claimed_by.as_deref(),
            Some("worker-a"),
            "policy must preserve claimed_by"
        );

        handle_transfer_success(&f.pool, task, 3).await;

        let (status, token, active_transfers, bytes_transferred): (String, Option<Uuid>, i32, i64) =
            arsenal_store::query_as(
                r#"
            SELECT st.status::TEXT, st.claim_token, p.active_transfers, st.bytes_transferred
            FROM sync_tasks st
            JOIN peer_instances p ON p.id = st.peer_instance_id
            WHERE st.id = $1
            "#,
            )
            .bind(task.id)
            .fetch_one(&f.pool)
            .await
            .expect("fetch finalized task");
        assert_eq!(status, "completed");
        assert!(
            token.is_none(),
            "successful finalize must clear claim token"
        );
        assert_eq!(
            active_transfers, 0,
            "successful finalize must decrement active_transfers"
        );
        assert_eq!(bytes_transferred, 3);

        let _ = arsenal_store::query("DELETE FROM sync_policies WHERE id = $1")
            .bind(policy.id)
            .execute(&f.pool)
            .await;
        teardown_claim_fixture(&f).await;
    }

    /// Fire `workers` claimers at one peer as concurrently as the runtime
    /// allows — a [`tokio::sync::Barrier`] releases them together — and return
    /// how many tasks each one claimed. Every claimer uses `available_slots`
    /// and `concurrent_limit`, mirroring N replicas ticking at the same instant
    /// off the same stale `active_transfers` snapshot.
    async fn claim_counts_concurrently(
        f: &ClaimFixture,
        workers: usize,
        slots: i64,
        limit: i64,
        ttl: f64,
    ) -> Vec<usize> {
        let barrier = Arc::new(tokio::sync::Barrier::new(workers));
        let mut handles = Vec::with_capacity(workers);
        for i in 0..workers {
            let pool = f.pool.clone();
            let peer_id = f.peer_id;
            let barrier = barrier.clone();
            let worker = format!("worker-{i}");
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                claim_pending_sync_tasks(&pool, peer_id, slots, limit, 3, &worker, ttl)
                    .await
                    .expect("claim query ok")
                    .len()
            }));
        }
        let mut counts = Vec::with_capacity(workers);
        for h in handles {
            counts.push(h.await.expect("claim task join"));
        }
        counts
    }

    /// Two replicas racing for the same single pending task: exactly one wins
    /// it, never both. The sequential `claim_pending_sync_tasks_is_exactly_once`
    /// cannot exercise this — there the first claim commits (flipping the row
    /// `in_progress`) before the second even selects candidates, so the race
    /// window never opens.
    #[tokio::test]
    async fn claim_pending_sync_tasks_exactly_once_under_concurrency() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };

        let counts = claim_counts_concurrently(&f, 2, 5, 5, 60.0).await;
        let total: usize = counts.iter().sum();
        assert_eq!(
            total, 1,
            "one pending task must be claimed by exactly one of two concurrent \
             replicas, never both (per-worker claims: {counts:?})"
        );

        teardown_claim_fixture(&f).await;
    }

    /// Two replicas ticking together, each believing from the stale
    /// `active_transfers` snapshot that all 5 slots are free, must not
    /// collectively exceed the peer's true concurrency limit of 2. The per-peer
    /// claim advisory lock makes the live-claim cap hold even when the two claim
    /// statements overlap exactly (where the in-statement `COUNT(*)` alone is
    /// racy under READ COMMITTED and would let each grab 2 on disjoint rows).
    #[tokio::test]
    async fn claim_pending_sync_tasks_caps_peer_under_concurrency() {
        let Some(f) = setup_claim_fixture(4).await else {
            return;
        };

        // available_slots = 5 (stale/over-optimistic), true peer limit = 2.
        let counts = claim_counts_concurrently(&f, 2, 5, 2, 60.0).await;
        let total: usize = counts.iter().sum();
        assert_eq!(
            total, 2,
            "two concurrent replicas must claim exactly the 2 available slots \
             and never oversubscribe the peer (per-worker claims: {counts:?})"
        );

        teardown_claim_fixture(&f).await;
    }

    // -----------------------------------------------------------------------
    // Scheduled `mirror` passes (#5342; Tier-2: no-op without INDENTIADB_URL)
    // -----------------------------------------------------------------------

    fn utc(s: &str) -> chrono::DateTime<Utc> {
        chrono::DateTime::parse_from_rfc3339(s)
            .expect("rfc3339")
            .with_timezone(&Utc)
    }

    /// #5342: the worker tick, driven directly, queues a `mirror`
    /// subscription's missing artifacts when its cron schedule is due, with
    /// no call to the run-now `sync` route; does nothing when it is not due,
    /// on a non-schedule tick or while upstream jobs are paused; and
    /// advances `last_replicated_at` exactly when a pass completes.
    #[tokio::test]
    async fn mirror_schedule_tick_queues_due_passes_and_stamps_completion() {
        use crate::api::handlers::test_db_helpers as tdh;
        use crate::services::peer_instance_service::{PeerInstanceService, ReplicationMode};
        let Some(pool) = tdh::try_pool().await else {
            return;
        };
        let (user_id, _username) = tdh::create_user(&pool).await;
        let (repo_id, _repo_key, _path) = tdh::create_repo(&pool, "local", "generic").await;
        let peer_id = tdh::register_test_peer(&pool, "mirror-sched", "t").await;
        let svc = PeerInstanceService::new(pool.clone());
        let tag = Uuid::new_v4();
        let add_artifact = |i: usize| {
            let pool = pool.clone();
            async move {
                crate::api::handlers::proxy_helpers::insert_artifact(
                    &pool,
                    crate::api::handlers::proxy_helpers::NewArtifact {
                        repository_id: repo_id,
                        path: &format!("mirror-sched/{tag}/{i}.bin"),
                        name: &format!("mirror-sched-{tag}-{i}"),
                        version: "1.0.0",
                        size_bytes: 3,
                        checksum_sha256: "mirror-sched",
                        content_type: "application/octet-stream",
                        storage_key: &format!("mirror-sched/{tag}/{i}"),
                        uploaded_by: user_id,
                    },
                )
                .await
                .unwrap_or_else(|_| panic!("insert artifact {i}"))
            }
        };
        let a1 = add_artifact(1).await;
        let a2 = add_artifact(2).await;

        // Daily at 03:00 UTC; the last pass ran at 03:00 on Jan 1.
        svc.assign_repository(
            peer_id,
            repo_id,
            true,
            Some(ReplicationMode::Mirror),
            Some("0 3 * * *".to_string()),
            None,
        )
        .await
        .expect("assign mirror subscription");
        let t0 = utc("2026-01-01T03:00:00Z");
        arsenal_store::query(
            "UPDATE peer_repo_subscriptions SET last_replicated_at = $3 \
             WHERE peer_instance_id = $1 AND repository_id = $2",
        )
        .bind(peer_id)
        .bind(repo_id)
        .bind(t0)
        .execute(&pool)
        .await
        .unwrap();

        let queued = || {
            let pool = pool.clone();
            async move {
                let mut ids: Vec<Uuid> = arsenal_store::query_scalar(
                    "SELECT artifact_id FROM sync_tasks WHERE peer_instance_id = $1 \
                     AND task_type = 'push' AND status = 'pending'",
                )
                .bind(peer_id)
                .fetch_all(&pool)
                .await
                .unwrap();
                ids.sort();
                ids
            }
        };
        let last = || {
            let pool = pool.clone();
            async move {
                arsenal_store::query_scalar::<_, Option<chrono::DateTime<Utc>>>(
                    "SELECT last_replicated_at FROM peer_repo_subscriptions \
                     WHERE peer_instance_id = $1 AND repository_id = $2",
                )
                .bind(peer_id)
                .bind(repo_id)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let schedule_tick = PeerTickPlan::for_tick(6, None, 6, false);
        assert!(schedule_tick.mirror_schedule);

        // Not due: the next occurrence (Jan 2 03:00) is still ahead.
        let ran = run_mirror_schedule(&pool, schedule_tick, utc("2026-01-01T12:00:00Z")).await;
        assert!(ran.is_some(), "a schedule tick runs the mirror step");
        assert!(
            queued().await.is_empty(),
            "a not-due schedule queues nothing"
        );
        assert_eq!(
            last().await,
            Some(t0),
            "a not-due schedule leaves the stamp"
        );

        // Due, but upstream jobs are paused (#5288): nothing, stamp kept.
        let due_at = utc("2026-01-02T04:00:00Z");
        let paused = PeerTickPlan::for_tick(6, None, 6, true);
        assert!(run_mirror_schedule(&pool, paused, due_at).await.is_none());
        // Due, but not a schedule tick: nothing either.
        let off_tick = PeerTickPlan::for_tick(2, None, 6, false);
        assert!(run_mirror_schedule(&pool, off_tick, due_at).await.is_none());
        assert!(queued().await.is_empty());
        assert_eq!(last().await, Some(t0));

        // Due on a schedule tick: every artifact is queued, no `sync` call,
        // and the stamp moves to the tick's instant.
        let ran = run_mirror_schedule(&pool, schedule_tick, due_at)
            .await
            .expect("mirror step ran");
        assert!(ran.passes >= 1 && ran.tasks_queued >= 2, "{ran:?}");
        let mut both = vec![a1, a2];
        both.sort();
        assert_eq!(queued().await, both, "a due schedule queues the repository");
        assert_eq!(
            last().await,
            Some(due_at),
            "a completed pass stamps its time"
        );

        // A new artifact lands (and is not queued by an upload hook here).
        // Later the same day the schedule is not due again: no new task.
        let a3 = add_artifact(3).await;
        run_mirror_schedule(&pool, schedule_tick, utc("2026-01-02T23:59:00Z")).await;
        assert_eq!(queued().await, both);
        assert_eq!(last().await, Some(due_at));

        // A pass decided on a stale read (another replica or run-now got
        // there first) neither queues nor moves the stamp.
        let stale = svc
            .run_mirror_pass(peer_id, repo_id, Some(t0), utc("2026-01-03T03:00:00Z"))
            .await
            .expect("stale pass");
        assert_eq!(stale, None);
        assert_eq!(queued().await, both);
        assert_eq!(last().await, Some(due_at));

        // The next occurrence queues only what the peer is missing.
        let next = utc("2026-01-03T03:00:30Z");
        run_mirror_schedule(&pool, schedule_tick, next).await;
        let mut all = vec![a1, a2, a3];
        all.sort();
        assert_eq!(queued().await, all);
        assert_eq!(last().await, Some(next));

        // A disabled mirror subscription is never scheduled.
        svc.assign_repository(
            peer_id,
            repo_id,
            false,
            Some(ReplicationMode::Mirror),
            Some("0 3 * * *".to_string()),
            None,
        )
        .await
        .unwrap();
        run_mirror_schedule(&pool, schedule_tick, utc("2026-01-09T03:00:00Z")).await;
        assert_eq!(
            last().await,
            Some(next),
            "a disabled subscription is skipped"
        );

        let _ = arsenal_store::query("DELETE FROM sync_tasks WHERE peer_instance_id = $1")
            .bind(peer_id)
            .execute(&pool)
            .await;
        let _ = arsenal_store::query("DELETE FROM peer_instances WHERE id = $1")
            .bind(peer_id)
            .execute(&pool)
            .await;
        tdh::cleanup(&pool, repo_id, user_id).await;
    }

    #[test]
    fn mirror_schedule_runs_on_the_first_tick_and_every_minute() {
        let fired: Vec<u64> = (0..=13)
            .filter(|t| should_run_mirror_schedule(*t))
            .collect();
        assert_eq!(fired, vec![1, 6, 12]);
    }

    /// A push peer modelled on the receive side's immutability: a `PUT` onto
    /// a path that holds a live artifact is refused with the `409` a real
    /// peer answers; a `DELETE` frees the path. Holds the sha256 the peer
    /// serves at its one path.
    #[derive(Clone, Default)]
    struct ImmutablePeer {
        served: Arc<std::sync::Mutex<Option<String>>>,
    }

    impl wiremock::Respond for ImmutablePeer {
        fn respond(&self, request: &wiremock::Request) -> wiremock::ResponseTemplate {
            use sha2::Digest;
            let mut served = self.served.lock().expect("peer state");
            match request.method.as_str() {
                "PUT" if served.is_some() => wiremock::ResponseTemplate::new(409).set_body_string(
                    r#"{"code":"CONFLICT","message":"Artifact version already exists and is immutable"}"#,
                ),
                "PUT" => {
                    *served = Some(hex::encode(sha2::Sha256::digest(&request.body)));
                    wiremock::ResponseTemplate::new(201)
                }
                "DELETE" => match served.take() {
                    Some(_) => wiremock::ResponseTemplate::new(200),
                    None => wiremock::ResponseTemplate::new(404),
                },
                _ => wiremock::ResponseTemplate::new(405),
            }
        }
    }

    /// One worker tick for one peer, as `process_pending_tasks` runs it: claim
    /// what is claimable and run those transfers concurrently. Returns the
    /// task types it ran.
    async fn run_peer_tick(
        pool: &StorePool,
        registry: Arc<StorageRegistry>,
        peer_id: Uuid,
        endpoint: &str,
    ) -> Vec<String> {
        let claimed = claim_pending_sync_tasks(pool, peer_id, 5, 5, 3, "worker-5699", 60.0)
            .await
            .expect("claim");
        let client = reqwest::Client::new();
        let runs = claimed.iter().map(|task| {
            execute_transfer(
                pool,
                &client,
                registry.clone(),
                task,
                endpoint,
                "peer-key",
                fast_retry_policy(),
            )
        });
        let _ = futures::future::join_all(runs).await;
        claimed.iter().map(|t| t.task_type.clone()).collect()
    }

    /// #5699 regression, the recut-verify R1 sequence end to end: X1 at path
    /// P is replicated, deleted and purged (its peer delete is queued,
    /// addressed by path); a different X2 is uploaded at P, deleted and
    /// restored before the worker ticks. The restore cancelled the purged
    /// X1's delete as well as X2's own, then X2's push met the peer's live
    /// X1 and failed with `409` immutable: the hub served X2 while the peer
    /// served the purged X1 for good. Now the X1 delete survives the
    /// restore, the next tick sends it, and the tick after that pushes X2.
    #[tokio::test]
    async fn restore_after_purge_leaves_the_peer_with_the_restored_bytes_5699() {
        use crate::api::handlers::test_db_helpers as tdh;
        use crate::services::artifact_service::ArtifactService;
        use crate::services::peer_instance_service::{PeerInstanceService, PublishedArtifact};
        use crate::services::trash_service::TrashService;
        use sha2::Digest;
        let Some(fx) = tdh::Fixture::setup("local", "generic").await else {
            return;
        };
        let peer = ImmutablePeer::default();
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(peer.clone())
            .mount(&server)
            .await;
        let tag = Uuid::new_v4().simple().to_string();
        let peer_id = tdh::register_test_peer(&fx.pool, "purge-restore-5699", &tag).await;
        arsenal_store::query(
            "INSERT INTO peer_repo_subscriptions \
                 (peer_instance_id, repository_id, sync_enabled, replication_mode) \
             VALUES ($1, $2, true, 'push')",
        )
        .bind(peer_id)
        .bind(fx.repo_id)
        .execute(&fx.pool)
        .await
        .expect("subscribe");
        let repo = fx.repo_info("local", None);
        let storage = fx
            .state
            .storage_for_repo(&repo.storage_location())
            .expect("storage");
        let artifacts = ArtifactService::new(fx.pool.clone(), storage);
        let trash = TrashService::new(fx.pool.clone(), fx.state.storage_registry.clone(), 30);
        let registry = fx.state.storage_registry.clone();
        let path = format!("files/{tag}/P");
        let upload = |key: &'static str, bytes: &'static [u8]| {
            let (fx, repo, path) = (&fx, &repo, &path);
            async move {
                let id = tdh::seed_artifact_with_checksum(
                    &fx.state,
                    &fx.pool,
                    repo,
                    &format!("{path}-{key}"),
                    path,
                    "P",
                    "1.0.0",
                    "application/octet-stream",
                    Bytes::from_static(bytes),
                    fx.user_id,
                    &hex::encode(sha2::Sha256::digest(bytes)),
                )
                .await;
                let queued = PeerInstanceService::new(fx.pool.clone())
                    .queue_push_sync_tasks(&PublishedArtifact {
                        id,
                        repository_id: fx.repo_id,
                        path,
                        size_bytes: bytes.len() as i64,
                        created_at: Utc::now(),
                    })
                    .await;
                (id, queued)
            }
        };

        // 1. X1 is replicated.
        let (x1, x1_queued) = upload("x1", b"purged secret bytes").await;
        let first_tick = run_peer_tick(&fx.pool, registry.clone(), peer_id, &server.uri()).await;
        let replicated = peer.served.lock().unwrap().clone();
        // 2-5 inside one worker tick: delete + purge X1, upload X2, delete +
        // restore X2.
        artifacts.delete(x1).await.expect("delete X1");
        let purged = trash.purge(x1).await;
        let (x2, _) = upload("x2", b"the restored artifact").await;
        artifacts.delete(x2).await.expect("delete X2");
        let restored = trash.restore(x2).await;
        let mut ticks = Vec::new();
        for _ in 0..4 {
            ticks.push(run_peer_tick(&fx.pool, registry.clone(), peer_id, &server.uri()).await);
        }
        let served = peer.served.lock().unwrap().clone();
        let push_state: (String, Option<String>) = arsenal_store::query_as(
            "SELECT status::TEXT, error_message FROM sync_tasks \
             WHERE peer_instance_id = $1 AND artifact_id = $2 AND task_type = 'push'",
        )
        .bind(peer_id)
        .bind(x2)
        .fetch_one(&fx.pool)
        .await
        .expect("X2 push");
        let _ = arsenal_store::query("DELETE FROM sync_tasks WHERE peer_instance_id = $1")
            .bind(peer_id)
            .execute(&fx.pool)
            .await;
        let _ = arsenal_store::query("DELETE FROM peer_instances WHERE id = $1")
            .bind(peer_id)
            .execute(&fx.pool)
            .await;
        fx.teardown().await;

        let sha = |bytes: &[u8]| Some(hex::encode(sha2::Sha256::digest(bytes)));
        assert_eq!((x1_queued, first_tick), (1, vec!["push".to_string()]));
        assert_eq!(
            replicated,
            sha(b"purged secret bytes"),
            "X1 reached the peer"
        );
        assert!(purged.is_ok(), "{purged:?}");
        assert!(restored.is_ok(), "{restored:?}");
        assert_eq!(
            served,
            sha(b"the restored artifact"),
            "#5699: after the purge the peer must serve the restored X2, never the \
             purged X1 (ticks: {ticks:?}, X2 push: {push_state:?})"
        );
        assert_eq!(
            ticks[..2],
            [vec!["delete".to_string()], vec!["push".to_string()]],
            "the purged X1's delete goes out first, then X2's push"
        );
        assert_eq!(push_state.0, "completed");
    }

    #[test]
    fn a_freed_slot_only_dispatches() {
        for dispatch in [true, false] {
            assert_eq!(
                PeerTickPlan::for_freed_slot(dispatch),
                PeerTickPlan {
                    heartbeat: false,
                    stale_check: false,
                    dispatch,
                    mirror_schedule: false,
                }
            );
        }
    }

    #[test]
    fn a_blob_the_peer_lost_is_sent_again_and_not_held_against_it() {
        assert_eq!(
            failure_scope_for_peer_response(
                400,
                r#"{"errors":[{"code":"MANIFEST_BLOB_UNKNOWN"}]}"#
            ),
            FailureScope::Source
        );
    }

    /// The claim fixture's artifact as an image with two layers, each stored
    /// unless named in `lost`. Returns the image's `(config, layer1, layer2)`
    /// digests.
    async fn make_image_task(f: &ClaimFixture, lost: Option<usize>) -> Vec<String> {
        use sha2::{Digest, Sha256};
        let digest_of = |b: &[u8]| format!("sha256:{:x}", Sha256::digest(b));
        let storage_path: String =
            arsenal_store::query_scalar("SELECT storage_path FROM repositories WHERE id = $1")
                .bind(f.repo_id)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        let fs = crate::storage::filesystem::FilesystemStorage::new(&storage_path);
        let tag = Uuid::new_v4();
        let blobs: Vec<Vec<u8>> = ["config", "layer-one", "layer-two"]
            .iter()
            .map(|n| format!("{n} {tag}").into_bytes())
            .collect();
        let digests: Vec<String> = blobs.iter().map(|b| digest_of(b)).collect();
        let manifest = serde_json::json!({
            "schemaVersion": 2,
            "config": { "digest": digests[0], "size": blobs[0].len() },
            "layers": [
                { "digest": digests[1], "size": blobs[1].len() },
                { "digest": digests[2], "size": blobs[2].len() },
            ],
        })
        .to_string();
        let manifest_digest = digest_of(manifest.as_bytes());
        for (i, (bytes, digest)) in blobs.iter().zip(&digests).enumerate() {
            let key = format!("oci-blobs/{digest}");
            if lost != Some(i) {
                crate::storage::StorageBackend::put(&fs, &key, Bytes::from(bytes.clone()))
                    .await
                    .unwrap();
            }
            arsenal_store::query(
                "INSERT INTO oci_blobs (repository_id, digest, size_bytes, storage_key) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(f.repo_id)
            .bind(digest)
            .bind(bytes.len() as i64)
            .bind(&key)
            .execute(&f.pool)
            .await
            .unwrap();
            arsenal_store::query(
                "INSERT INTO manifest_blob_refs \
                     (repository_id, manifest_digest, blob_digest, kind) \
                 VALUES ($1, $2, $3, 'layer')",
            )
            .bind(f.repo_id)
            .bind(&manifest_digest)
            .bind(digest)
            .execute(&f.pool)
            .await
            .unwrap();
        }
        let manifest_key = format!("oci-manifests/{manifest_digest}");
        crate::storage::StorageBackend::put(&fs, &manifest_key, Bytes::from(manifest))
            .await
            .unwrap();
        arsenal_store::query(
            "UPDATE artifacts SET path = $2, storage_key = $3, checksum_sha256 = $4 \
             WHERE id = (SELECT artifact_id FROM sync_tasks WHERE id = $1)",
        )
        .bind(f.task_ids[0])
        .bind(format!("v2/app-{tag}/manifests/latest"))
        .bind(&manifest_key)
        .bind(manifest_digest.trim_start_matches("sha256:"))
        .execute(&f.pool)
        .await
        .unwrap();
        digests
    }

    async fn drop_image_rows(f: &ClaimFixture) {
        for table in ["manifest_blob_refs", "oci_blobs"] {
            let sql = format!("DELETE FROM {table} WHERE repository_id = $1");
            let _ = arsenal_store::query(arsenal_store::AssertSqlSafe(sql))
                .bind(f.repo_id)
                .execute(&f.pool)
                .await;
        }
    }

    /// A peer that takes every PUT and answers the "do you hold this" question
    /// with `held` for `(digest, size)`, `otherwise` for the rest.
    async fn image_peer(held: Option<(&str, usize)>, otherwise: u16) -> wiremock::MockServer {
        use wiremock::matchers::{method, path_regex};
        use wiremock::{Mock, ResponseTemplate};
        let server = wiremock::MockServer::start().await;
        if let Some((digest, size)) = held {
            Mock::given(method("HEAD"))
                .and(path_regex(format!(
                    "/oci/blobs/.*{}$",
                    digest.trim_start_matches("sha256:")
                )))
                .respond_with(
                    ResponseTemplate::new(200).insert_header("content-length", size.to_string()),
                )
                .mount(&server)
                .await;
        }
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(otherwise))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;
        server
    }

    /// `(path, body, content-length header)` of every PUT, in order.
    async fn sent_objects(server: &wiremock::MockServer) -> Vec<(String, Vec<u8>, String)> {
        server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.method.as_str() == "PUT")
            .map(|r| {
                let length = r
                    .headers
                    .get("content-length")
                    .map(|v| v.to_str().unwrap().to_string())
                    .unwrap_or_default();
                (r.url.path().to_string(), r.body.clone(), length)
            })
            .collect()
    }

    /// Only the layers the peer lacks are sent, with their real length, and
    /// the manifest goes last. A peer that does not know the question (405)
    /// gets everything, as before.
    #[tokio::test]
    async fn an_image_push_skips_layers_the_peer_holds() {
        for (peer_knows, expected) in [(true, 3), (false, 4)] {
            let Some(f) = setup_claim_fixture(1).await else {
                return;
            };
            let digests = make_image_task(&f, None).await;
            let size = "layer-one ".len() + 36;
            let server = if peer_knows {
                image_peer(Some((&digests[1], size)), 404).await
            } else {
                image_peer(None, 405).await
            };

            let result = run_claimed_transfer(&f, &server).await;
            let outcome = push_outcome_5627(&f).await;
            let sent = sent_objects(&server).await;
            let bytes: i64 = arsenal_store::query_scalar(
                "SELECT bytes_transferred FROM sync_tasks WHERE id = $1",
            )
            .bind(f.task_ids[0])
            .fetch_one(&f.pool)
            .await
            .unwrap();
            drop_image_rows(&f).await;
            teardown_claim_fixture(&f).await;

            assert!(result.is_ok(), "{result:?}");
            assert_eq!(outcome.0, "completed");
            assert_eq!(sent.len(), expected, "{sent:?}");
            let skipped = digests[1].trim_start_matches("sha256:");
            assert_eq!(
                sent.iter().any(|(path, ..)| path.ends_with(skipped)),
                !peer_knows
            );
            assert!(sent.last().unwrap().0.contains("/oci/manifests/"));
            for (path, body, length) in &sent {
                assert_eq!(length, &body.len().to_string(), "{path}");
            }
            assert_eq!(bytes, sent.iter().map(|s| s.1.len() as i64).sum::<i64>());
        }
    }

    /// Once the same tag was delivered, repair a lost layer without
    /// re-publishing it, then a lost manifest without re-sending any layers.
    #[tokio::test]
    async fn oci_mirror_repairs_only_missing_objects_of_a_completed_push() {
        use crate::services::peer_instance_service::{PeerInstanceService, ReplicationMode};
        use wiremock::matchers::{header, method, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let digests = make_image_task(&f, None).await;
        let service = PeerInstanceService::new(f.pool.clone());
        service
            .assign_repository(
                f.peer_id,
                f.repo_id,
                true,
                Some(ReplicationMode::Mirror),
                Some("0 * * * *".into()),
                None,
            )
            .await
            .unwrap();
        let initial = image_peer(None, 404).await;
        run_claimed_transfer(&f, &initial).await.unwrap();
        let original = sent_objects(&initial).await;
        assert_eq!(original.len(), 4);
        let digest: String = arsenal_store::query_scalar(
            "SELECT checksum_sha256 FROM artifacts WHERE repository_id = $1",
        )
        .bind(f.repo_id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        let mut previous = None;
        for missing in ["layer", "manifest", "nothing"] {
            let server = MockServer::start().await;
            let now = Utc::now();
            let count = service
                .run_mirror_pass(f.peer_id, f.repo_id, previous, now)
                .await
                .unwrap();
            assert_eq!(count, Some(1));
            previous = Some(now);
            for (i, blob) in digests.iter().enumerate() {
                let response = if missing == "layer" && i == 1 {
                    ResponseTemplate::new(404)
                } else {
                    let size = ["config ", "layer-one ", "layer-two "][i].len() + 36;
                    ResponseTemplate::new(200).insert_header("content-length", size.to_string())
                };
                Mock::given(method("HEAD"))
                    .and(path_regex(format!("/oci/blobs/.*{}$", &blob[7..])))
                    .respond_with(response)
                    .expect(1)
                    .mount(&server)
                    .await;
            }
            let response = if missing == "manifest" {
                ResponseTemplate::new(404)
            } else {
                ResponseTemplate::new(200)
                    .insert_header("docker-content-digest", format!("sha256:{digest}"))
            };
            Mock::given(method("HEAD"))
                .and(path_regex("/oci/manifests/"))
                .and(header("x-oci-reference", "latest"))
                .and(header("x-artifact-keeper-replication", "true"))
                .respond_with(response)
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("PUT"))
                .respond_with(ResponseTemplate::new(201))
                .mount(&server)
                .await;
            run_claimed_transfer(&f, &server).await.unwrap();
            let sent = sent_objects(&server).await;
            let expected: Vec<_> = original
                .iter()
                .filter(|(path, _, _)| match missing {
                    "layer" => path.ends_with(&digests[1][7..]),
                    "manifest" => path.contains("/oci/manifests/"),
                    _ => false,
                })
                .cloned()
                .collect();
            assert_eq!(sent, expected);
        }
        drop_image_rows(&f).await;
        teardown_claim_fixture(&f).await;
    }

    /// The peer has part of a layer from a transfer that was cut off: the rest
    /// is sent, and only that. One that has every byte gets the last again,
    /// which makes it finish.
    #[tokio::test]
    async fn an_image_push_continues_a_layer_the_peer_has_part_of() {
        use wiremock::matchers::{method, path_regex};
        use wiremock::{Mock, ResponseTemplate};
        let size = "layer-one ".len() + 36;
        for (received, from) in [(7, 7), (size, size - 1)] {
            let Some(f) = setup_claim_fixture(1).await else {
                return;
            };
            let digests = make_image_task(&f, None).await;
            let layer = digests[1].trim_start_matches("sha256:").to_string();
            let server = wiremock::MockServer::start().await;
            Mock::given(method("HEAD"))
                .and(path_regex(format!("/oci/blobs/.*{layer}$")))
                .respond_with(
                    ResponseTemplate::new(404)
                        .insert_header(BLOB_RECEIVED_HEADER, received.to_string()),
                )
                .mount(&server)
                .await;
            Mock::given(method("HEAD"))
                .respond_with(ResponseTemplate::new(404))
                .mount(&server)
                .await;
            Mock::given(method("PUT"))
                .respond_with(ResponseTemplate::new(201))
                .mount(&server)
                .await;

            let result = run_claimed_transfer(&f, &server).await;
            let requests = server.received_requests().await.unwrap();
            drop_image_rows(&f).await;
            teardown_claim_fixture(&f).await;

            assert!(result.is_ok(), "{result:?}");
            let ranges: Vec<_> = requests
                .iter()
                .filter(|r| r.method.as_str() == "PUT")
                .filter_map(|r| {
                    let range = r.headers.get("content-range")?.to_str().unwrap();
                    Some((r.url.path().ends_with(&layer), range, r.body.len()))
                })
                .collect();
            let expected = format!("bytes {from}-{}/{size}", size - 1);
            assert_eq!(ranges, vec![(true, expected.as_str(), size - from)]);
        }
    }

    /// A chunk that fails in passing is sent again within the session; one the
    /// peer refuses is not.
    #[tokio::test]
    async fn a_chunk_is_sent_again_only_when_that_can_help() {
        use wiremock::matchers::method;
        use wiremock::{Mock, ResponseTemplate};
        for (status, failures, tries, succeeds) in
            [(503, 2, 3, true), (503, 9, 5, false), (400, 9, 1, false)]
        {
            let Some(f) = setup_claim_fixture(1).await else {
                return;
            };
            store_fixture_artifact_5627(&f, true).await;
            let server = wiremock::MockServer::start().await;
            Mock::given(method("PATCH"))
                .respond_with(ResponseTemplate::new(status))
                .up_to_n_times(failures)
                .with_priority(1)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .respond_with(
                    ResponseTemplate::new(201)
                        .set_body_json(serde_json::json!({ "session_id": Uuid::new_v4() })),
                )
                .mount(&server)
                .await;
            Mock::given(wiremock::matchers::any())
                .respond_with(ResponseTemplate::new(200))
                .with_priority(9)
                .mount(&server)
                .await;

            let result = run_claimed_transfer(&f, &server).await;
            let patches = server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter(|r| r.method.as_str() == "PATCH")
                .count();
            teardown_claim_fixture(&f).await;

            assert_eq!(result.is_ok(), succeeds, "{status} x{failures}: {result:?}");
            assert_eq!(patches, tries, "{status} x{failures}");
        }
    }

    /// A layer missing from this instance's own storage fails the one image.
    /// It is retried, and the peer keeps receiving everything else.
    #[tokio::test]
    async fn an_unreadable_layer_does_not_back_off_the_peer() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        let digests = make_image_task(&f, Some(2)).await;
        let server = image_peer(None, 404).await;

        let result = run_claimed_transfer(&f, &server).await;
        let outcome = push_outcome_5627(&f).await;
        let backoff: bool = arsenal_store::query_scalar(
            "SELECT backoff_until IS NOT NULL FROM peer_instances WHERE id = $1",
        )
        .bind(f.peer_id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        let sent = sent_objects(&server).await;
        drop_image_rows(&f).await;
        teardown_claim_fixture(&f).await;

        assert!(result.unwrap_err().contains(&digests[2]));
        assert_eq!((outcome.0.as_str(), outcome.1), ("failed", 1));
        assert_eq!(outcome.3, 0, "no failure is charged to the peer");
        assert!(!backoff);
        assert!(
            !sent
                .iter()
                .any(|(path, ..)| path.contains("/oci/manifests/")),
            "no manifest without its layers"
        );
    }

    /// A peer that cannot be reached for the upload session fails the task and
    /// frees its slot, instead of leaving it claimed until the lease runs out.
    #[tokio::test]
    async fn an_unreachable_peer_fails_a_chunked_push_at_once() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        store_fixture_artifact_5627(&f, true).await;
        let claimed = claim_all(&f, 5, 5, "worker-unreachable", 60.0).await;
        let registry = Arc::new(StorageRegistry::new(
            HashMap::new(),
            "filesystem".to_string(),
        ));
        let result = execute_transfer(
            &f.pool,
            &reqwest::Client::new(),
            registry,
            &claimed[0],
            "http://127.0.0.1:1",
            "peer-key",
            fast_retry_policy(),
        )
        .await;
        let outcome = push_outcome_5627(&f).await;
        let active: i32 = arsenal_store::query_scalar(
            "SELECT active_transfers FROM peer_instances WHERE id = $1",
        )
        .bind(f.peer_id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        teardown_claim_fixture(&f).await;

        assert!(result.is_err());
        assert_eq!((outcome.0.as_str(), outcome.1), ("failed", 1));
        assert_eq!(active, 0);
    }

    /// A dispatch sends to the peer the task names, reports the freed slot,
    /// and retries failed tasks on the tick only.
    #[tokio::test]
    async fn dispatch_reports_freed_slots_and_retries_on_the_tick_only() {
        let Some(f) = setup_claim_fixture(1).await else {
            return;
        };
        store_fixture_artifact_5627(&f, false).await;
        let server = image_peer(None, 404).await;
        arsenal_store::query(
            "UPDATE peer_instances SET endpoint_url = $2, status = 'online' WHERE id = $1",
        )
        .bind(f.peer_id)
        .bind(server.uri())
        .execute(&f.pool)
        .await
        .unwrap();
        arsenal_store::query(
            "UPDATE sync_tasks SET status = 'failed', retry_count = 1 WHERE id = $1",
        )
        .bind(f.task_ids[0])
        .execute(&f.pool)
        .await
        .unwrap();
        let registry = Arc::new(StorageRegistry::new(
            HashMap::new(),
            "filesystem".to_string(),
        ));
        let freed = Arc::new(Notify::new());
        let dispatch = |on_tick| {
            let (pool, registry, freed) = (f.pool.clone(), registry.clone(), freed.clone());
            async move {
                process_pending_tasks(
                    &pool,
                    &reqwest::Client::new(),
                    registry,
                    fast_retry_policy(),
                    &freed,
                    on_tick,
                )
                .await
                .unwrap()
            }
        };

        dispatch(false).await;
        let between_ticks = push_outcome_5627(&f).await.0;
        dispatch(true).await;
        let signalled = tokio::time::timeout(Duration::from_secs(20), freed.notified()).await;
        let after_tick = push_outcome_5627(&f).await.0;
        publish_sync_backlog(&f.pool).await;
        let sent = sent_objects(&server).await.len();
        teardown_claim_fixture(&f).await;

        assert_eq!(between_ticks, "failed");
        assert!(signalled.is_ok(), "a finished transfer frees its slot");
        assert_eq!((after_tick.as_str(), sent), ("completed", 1));
    }
}
