//! One writer per proxy. Collect only ready requests, never wait to fill a batch.
use super::{record_proxy_download, record_uncached_proxy_download};
use arsenal_store::{GraphExecutor, StorePool};
use std::sync::OnceLock;
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit};
use uuid::Uuid;

// Larger batches reduced total lock time but delayed competing build and sync writes.
const BATCH: usize = 4;

pub(crate) struct Download {
    pub repo: Uuid,
    pub path: String,
    pub keys: Option<(String, String)>,
    pub user: Option<Uuid>,
    pub ip: Option<String>,
    pub agent: Option<String>,
}

impl Download {
    async fn insert<'a>(&self, db: impl GraphExecutor<'a>) -> crate::error::Result<u64> {
        let ip = self.ip.as_deref();
        let agent = self.agent.as_deref();
        match &self.keys {
            Some((storage, metadata)) => {
                record_proxy_download(
                    db, self.repo, &self.path, storage, metadata, self.user, ip, agent,
                )
                .await
            }
            None => {
                record_uncached_proxy_download(db, self.repo, &self.path, self.user, ip, agent)
                    .await
            }
        }
    }
}

struct Pending {
    download: Download,
    _permit: Option<OwnedSemaphorePermit>,
    done: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
pub(crate) struct Writer(OnceLock<mpsc::Sender<Pending>>);

impl Writer {
    pub async fn record(
        &self,
        db: &StorePool,
        download: Download,
        permit: Option<OwnedSemaphorePermit>,
    ) {
        let tx = self.0.get_or_init(|| {
            let (tx, mut rx) = mpsc::channel(BATCH * 2);
            let db = db.clone();
            tokio::spawn(async move {
                let mut batch = Vec::with_capacity(BATCH);
                loop {
                    let limit = if db.under_pressure() { 2 } else { BATCH };
                    if rx.recv_many(&mut batch, limit).await == 0 {
                        break;
                    }
                    metrics::histogram!("ak_proxy_download_batch_size").record(batch.len() as f64);
                    flush(&db, &batch).await;
                    for pending in batch.drain(..) {
                        if let Some(done) = pending.done {
                            let _ = done.send(());
                        }
                    }
                }
            });
            tx
        });
        // Inline callers must see the catalog entry before returning. Deferred
        // callers hold their existing concurrency permit until publication.
        let (done, wait) = if permit.is_none() {
            let (tx, rx) = oneshot::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        if let Err(event) = tx
            .send(Pending {
                download,
                _permit: permit,
                done,
            })
            .await
        {
            write_one(db, &event.0.download).await;
        } else if let Some(wait) = wait {
            let _ = wait.await;
        }
    }
}

fn lost(count: usize, error: impl std::fmt::Display) {
    crate::services::metrics_service::record_download_events_dropped(
        "proxy",
        "flush_failed",
        count as u64,
    );
    tracing::warn!(count, %error, "proxy download statistics write failed");
}

async fn write_one(db: &StorePool, download: &Download) {
    if let Err(error) = download.insert(db).await {
        lost(1, error);
    }
}

async fn flush(db: &StorePool, batch: &[Pending]) {
    if batch.len() > 1 {
        let mut tx = match db.begin().await {
            Ok(tx) => tx,
            Err(error) => return lost(batch.len(), error),
        };
        let mut valid = true;
        for pending in batch {
            if pending.download.insert(&mut *tx).await.is_err() {
                valid = false;
                break;
            }
        }
        if valid {
            match tx.commit().await {
                Ok(()) => return,
                // Retry a rejected transaction, never an ambiguous publication.
                Err(arsenal_store::Error::Database(fault))
                    if fault.state.starts_with("23") || fault.state == "40P01" => {}
                Err(error) => return lost(batch.len(), error),
            }
        } else {
            drop(tx);
        }
    }
    for pending in batch {
        write_one(db, &pending.download).await;
    }
}

#[cfg(ak_test_shard = "services-1")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::handlers::test_db_helpers as tdh;

    #[tokio::test]
    async fn batch_counts_repeats_and_isolates_a_rejected_serve() {
        let Some(pool) = tdh::try_pool().await else {
            return;
        };
        let (repo, _, _dir) = tdh::create_repo(&pool, "remote", "npm").await;
        let event = |path: &str, user| Pending {
            download: Download {
                repo,
                path: path.into(),
                keys: (path != "over-quota").then(|| ("content".into(), "metadata".into())),
                user,
                ip: None,
                agent: Some("ci".into()),
            },
            _permit: None,
            done: None,
        };
        flush(
            &pool,
            &[
                event("tool", None),
                event("tool", None),
                event("over-quota", None),
            ],
        )
        .await;
        flush(
            &pool,
            &[event("tool", None), event("bad", Some(Uuid::new_v4()))],
        )
        .await;
        let rows: Vec<(String, Option<Uuid>, String)> = arsenal_store::query_as(
            "SELECT path, proxy_cache_id, user_agent FROM proxy_download_statistics WHERE repository_id=$1 ORDER BY path",
        ).bind(repo).fetch_all(&pool).await.unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], ("over-quota".to_string(), None, "ci".to_string()));
        assert!(rows[1].1.is_some());
        assert!(rows[1..]
            .iter()
            .all(|(path, id, agent)| path == "tool" && *id == rows[1].1 && agent == "ci"));
        let cached: i64 = arsenal_store::query_scalar(
            "SELECT COUNT(*) FROM proxy_cache_artifacts WHERE repository_id=$1",
        )
        .bind(repo)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(cached, 1);
        tdh::cleanup(&pool, repo, Uuid::nil()).await;
    }
}
