//! The scan worker (plan task 0.3): one tokio task per process that watches
//! native `scan_results` for scans that finished after its watermark
//! (`compat_xr_state`, migration 1250) and hands each batch to the Xray side.
//!
//! The native scanner is never hooked: the worker polls every
//! [`POLL`] on `(completed_at, id)` and advances the watermark after a batch.
//! [`handle_batch`] derives the Xray findings of artifacts whose scan is
//! final (plan task 3.1) and records their watch evaluation (plan task 2.2).
//! After each round the issues not enriched yet are read from the advisory
//! feeds ([`findings::enrich_pending`]), NVD paced to its public rate limit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arsenal_store::StorePool;
use chrono::{DateTime, Utc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::scan::{evaluate, findings, state};
use crate::storage::StorageRegistry;

/// The worker's row in `compat_xr_state`.
pub const WORKER: &str = "scan";
/// Idle wait between rounds.
pub const POLL: Duration = Duration::from_secs(2);
/// Finished scans read per round.
pub const BATCH: i64 = 256;
/// Issues read from OSV per round.
pub const ENRICH: i64 = 32;

/// A position in the `(completed_at, id)` order of finished scans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Watermark {
    pub at: DateTime<Utc>,
    pub id: Uuid,
}

impl Default for Watermark {
    fn default() -> Self {
        Self {
            at: DateTime::<Utc>::UNIX_EPOCH,
            id: Uuid::nil(),
        }
    }
}

/// One finished native scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub scan_id: Uuid,
    pub artifact_id: Uuid,
    pub repository_id: Uuid,
    pub status: String,
    pub completed_at: DateTime<Utc>,
}

impl Finished {
    fn mark(&self) -> Watermark {
        Watermark {
            at: self.completed_at,
            id: self.scan_id,
        }
    }
}

/// The watermark after `batch`: the greatest position in it, never moving
/// backwards.
pub fn advance(current: Watermark, batch: &[Finished]) -> Watermark {
    batch
        .iter()
        .map(Finished::mark)
        .fold(current, Watermark::max)
}

/// Start the worker once per process (no-op without a Tokio runtime and in
/// unit tests, which share one database).
pub fn start(state: &SharedState) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if cfg!(test) || STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        STARTED.store(false, Ordering::SeqCst);
        return;
    };
    handle.spawn(run(
        state.db.clone(),
        Some(state.storage_registry.clone()),
        Some(findings::Feeds::from_env()),
        state.shutdown_token.child_token(),
    ));
}

/// The worker loop: a round, then [`POLL`] (or straight on after a full
/// batch), until `stop` is cancelled. `storage` lets findings read a Maven
/// pom; without `feeds` no advisory feed is asked.
pub async fn run(
    db: StorePool,
    storage: Option<Arc<StorageRegistry>>,
    feeds: Option<findings::Feeds>,
    stop: CancellationToken,
) {
    let mut last_nvd: Option<Instant> = None;
    loop {
        let full = match round(&db, storage.as_deref(), feeds.is_some()).await {
            Ok(n) => n as i64 >= BATCH,
            Err(e) => {
                tracing::warn!(error = %e, "compat xray scan worker round failed");
                false
            }
        };
        if let Some(feeds) = &feeds {
            let nvd = last_nvd.is_none_or(|t| t.elapsed() >= feeds.nvd_interval());
            match findings::enrich_pending(&db, feeds, ENRICH, nvd).await {
                Ok(_) if nvd => last_nvd = Some(Instant::now()),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "compat xray issue enrichment failed"),
            }
        }
        if full {
            if stop.is_cancelled() {
                return;
            }
            continue;
        }
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(POLL) => {}
        }
    }
}

/// One round: read the scans finished past the watermark, handle them,
/// store the new watermark. Returns how many scans were read.
pub async fn round(
    db: &StorePool,
    storage: Option<&StorageRegistry>,
    osv_fallback: bool,
) -> arsenal_store::Result<usize> {
    evaluate::lapse_ignores(db).await?;
    if let Some(mark) = evaluate::pending_change(db).await? {
        evaluate::reevaluate_all(db).await?;
        evaluate::applied(db, mark).await?;
    }
    let current = load(db).await?;
    let batch = finished_after(db, current).await?;
    if batch.is_empty() {
        return Ok(0);
    }
    handle_batch(db, storage, osv_fallback, &batch).await?;
    store(db, advance(current, &batch)).await?;
    Ok(batch.len())
}

/// What the Xray side does with finished scans: once every scanner of an
/// artifact is final, its findings are derived, the policies of its watches
/// evaluated into violations (plan task 4.1) and the evaluation time
/// recorded, which turns `violations` `DONE` (plan task 2.2).
async fn handle_batch(
    db: &StorePool,
    storage: Option<&StorageRegistry>,
    osv_fallback: bool,
    batch: &[Finished],
) -> arsenal_store::Result<()> {
    tracing::debug!(scans = batch.len(), "compat xray scan worker batch");
    let artifacts = distinct_artifacts(batch);
    let ids: Vec<Uuid> = artifacts.iter().map(|(a, _)| *a).collect();
    let runs = state::latest_runs(db, &ids).await.map_err(app_to_store)?;
    let watches = evaluate::active_watches(db).await?;
    let ignore = evaluate::ignore_rules(db).await?;
    for (artifact_id, repository_id) in artifacts {
        let runs = runs
            .get(&artifact_id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !state::sca(runs).is_final() {
            continue;
        }
        if let Err(e) = findings::ingest(db, storage, artifact_id, osv_fallback).await {
            tracing::warn!(artifact = %artifact_id, error = %e, "compat xray findings not derived");
        }
        if let Err(e) = evaluate::evaluate_artifact(db, artifact_id, &watches, &ignore).await {
            tracing::warn!(artifact = %artifact_id, error = %e, "compat xray violations not evaluated");
        }
        state::mark_evaluated(db, artifact_id, repository_id, state::scanned_at(runs))
            .await
            .map_err(app_to_store)?;
    }
    Ok(())
}

/// The artifacts of a batch, each once, in batch order.
pub fn distinct_artifacts(batch: &[Finished]) -> Vec<(Uuid, Uuid)> {
    let mut seen = std::collections::HashSet::new();
    batch
        .iter()
        .filter(|f| seen.insert(f.artifact_id))
        .map(|f| (f.artifact_id, f.repository_id))
        .collect()
}

fn app_to_store(e: crate::error::AppError) -> arsenal_store::Error {
    arsenal_store::Error::Protocol(e.to_string())
}

/// The stored watermark, or the start of time.
pub async fn load(db: &StorePool) -> arsenal_store::Result<Watermark> {
    let row: Option<(DateTime<Utc>, Uuid)> = arsenal_store::query_as(
        "SELECT watermark_at, watermark_id FROM compat_xr_state WHERE worker = $1",
    )
    .bind(WORKER)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(at, id)| Watermark { at, id }).unwrap_or_default())
}

/// Store `mark` as the watermark.
pub async fn store(db: &StorePool, mark: Watermark) -> arsenal_store::Result<()> {
    arsenal_store::query(
        "INSERT INTO compat_xr_state (worker, watermark_at, watermark_id, updated_at) \
         VALUES ($1, $2, $3, now()) \
         ON CONFLICT (worker) DO UPDATE SET watermark_at = EXCLUDED.watermark_at, \
         watermark_id = EXCLUDED.watermark_id, updated_at = now()",
    )
    .bind(WORKER)
    .bind(mark.at)
    .bind(mark.id)
    .execute(db)
    .await?;
    Ok(())
}

/// Native scans that finished after `mark`, oldest first.
pub async fn finished_after(
    db: &StorePool,
    mark: Watermark,
) -> arsenal_store::Result<Vec<Finished>> {
    let rows: Vec<(Uuid, Uuid, Uuid, String, DateTime<Utc>)> = arsenal_store::query_as(
        "SELECT id, artifact_id, repository_id, status::text, completed_at FROM scan_results \
         WHERE status IN ('completed', 'failed', 'not_applicable') AND completed_at IS NOT NULL \
         AND (completed_at, id) > ($1, $2) \
         ORDER BY completed_at, id LIMIT $3",
    )
    .bind(mark.at)
    .bind(mark.id)
    .bind(BATCH)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(scan_id, artifact_id, repository_id, status, completed_at)| Finished {
                scan_id,
                artifact_id,
                repository_id,
                status,
                completed_at,
            },
        )
        .collect())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn finished(secs: i64, id: u128) -> Finished {
        Finished {
            scan_id: Uuid::from_u128(id),
            artifact_id: Uuid::nil(),
            repository_id: Uuid::nil(),
            status: "completed".into(),
            completed_at: Utc.timestamp_opt(secs, 0).unwrap(),
        }
    }

    #[test]
    fn batches_name_each_artifact_once() {
        let mut a = finished(1, 1);
        a.artifact_id = Uuid::from_u128(7);
        let mut b = finished(2, 2);
        b.artifact_id = Uuid::from_u128(7);
        let mut c = finished(3, 3);
        c.artifact_id = Uuid::from_u128(8);
        let got = distinct_artifacts(&[a, b, c]);
        assert_eq!(
            got.iter().map(|(a, _)| *a).collect::<Vec<_>>(),
            vec![Uuid::from_u128(7), Uuid::from_u128(8)]
        );
    }

    #[test]
    fn default_watermark_is_the_start_of_time() {
        let w = Watermark::default();
        assert_eq!(w.at.timestamp(), 0);
        assert!(w.id.is_nil());
    }

    #[test]
    fn advance_takes_the_greatest_position() {
        let start = Watermark::default();
        assert_eq!(advance(start, &[]), start);
        let batch = [
            finished(10, 2),
            finished(20, 1),
            finished(20, 3),
            finished(5, 9),
        ];
        assert_eq!(advance(start, &batch), finished(20, 3).mark());
        // Same timestamp: the id breaks the tie.
        assert!(finished(20, 3).mark() > finished(20, 1).mark());
    }

    #[test]
    fn advance_never_moves_backwards() {
        let later = finished(100, 1).mark();
        assert_eq!(advance(later, &[finished(50, 7)]), later);
    }

    #[tokio::test]
    async fn run_returns_once_cancelled() {
        // A pool that never connects: the round fails, the loop then waits
        // on the token, which is already cancelled.
        let db = arsenal_store::driver::PoolOptions::new()
            .acquire_timeout(Duration::from_millis(50))
            .connect_lazy("http://127.0.0.1:1")
            .unwrap();
        let stop = CancellationToken::new();
        stop.cancel();
        tokio::time::timeout(Duration::from_secs(5), run(db, None, None, stop))
            .await
            .expect("worker stops on cancel");
    }
}
