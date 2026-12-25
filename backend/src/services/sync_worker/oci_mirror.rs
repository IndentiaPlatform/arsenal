//! Scheduled OCI reconciliation uses the normal peer queue. Refresh the
//! oldest deliveries first. Their new completion times move them to the
//! back of the rotation, including checks that transferred zero bytes.
use arsenal_store::{Error, StoreConnection};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::FailureScope;

pub(super) const CHECK_PRIORITY: i32 =
    crate::services::peer_instance_service::BACKFILL_PRIORITY - 1;
const CHECK_LIMIT: usize = 256;

/// The caller holds the subscription's schedule claim in this transaction.
/// Reuse the unique push row, never resetting a live claim, pending upload,
/// delete, failed transfer or a task outside the current policy.
pub(crate) async fn queue_checks(
    conn: &mut StoreConnection,
    peer: Uuid,
    repo: Uuid,
    selected: Option<&[Uuid]>,
) -> Result<i64, Error> {
    queue_batch(conn, peer, repo, selected, CHECK_LIMIT).await
}

async fn queue_batch(
    conn: &mut StoreConnection,
    peer: Uuid,
    repo: Uuid,
    selected: Option<&[Uuid]>,
    budget: usize,
) -> Result<i64, Error> {
    if selected.is_some_and(<[Uuid]>::is_empty) {
        return Ok(0);
    }
    let outstanding: i64 = arsenal_store::query_scalar(
        "SELECT COUNT(*) FROM sync_tasks t JOIN artifacts a ON a.id = t.artifact_id
         WHERE t.peer_instance_id = $1 AND a.repository_id = $2
           AND t.status IN ('pending','in_progress') AND t.task_type = 'push' AND t.priority = $3",
    )
    .bind(peer)
    .bind(repo)
    .bind(CHECK_PRIORITY)
    .fetch_one(&mut *conn)
    .await?;
    let limit = budget.saturating_sub(outstanding as usize);
    if limit == 0 {
        return Ok(0);
    }

    // Bound the selection per query even when a policy matches the entire
    // catalog. Keep the oldest tasks across chunks, not the first IDs.
    macro_rules! candidates {
        ($filter:literal) => {
            concat!(
                "SELECT t.id, t.completed_at FROM sync_tasks t
                 JOIN artifacts a ON a.id = t.artifact_id
                 WHERE t.peer_instance_id = $1 AND a.repository_id = $2
                   AND t.status = 'completed' AND t.task_type = 'push'
                   AND a.is_deleted = false AND a.storage_key LIKE 'oci-manifests/%'
                   AND a.path LIKE 'v2/%/manifests/%' ",
                $filter,
                " ORDER BY t.completed_at ASC NULLS FIRST, t.id LIMIT $3"
            )
        };
    }
    type Candidate = (Uuid, Option<DateTime<Utc>>);
    let tasks: Vec<Candidate> = if let Some(selected) = selected {
        let mut oldest = Vec::new();
        for batch in selected.chunks(1000) {
            let rows = arsenal_store::query_as::<_, Candidate>(candidates!("AND a.id = ANY($4)"))
                .bind(peer)
                .bind(repo)
                .bind(limit as i64)
                .bind(batch)
                .fetch_all(&mut *conn)
                .await?;
            oldest.extend(rows);
            oldest.sort_unstable_by_key(|&(id, completed)| (completed, id));
            oldest.truncate(limit);
        }
        oldest
    } else {
        arsenal_store::query_as(candidates!(""))
            .bind(peer)
            .bind(repo)
            .bind(limit as i64)
            .fetch_all(&mut *conn)
            .await?
    };
    if tasks.is_empty() {
        return Ok(0);
    }
    let ids: Vec<_> = tasks.into_iter().map(|(id, _)| id).collect();
    let result = arsenal_store::query(
        "UPDATE sync_tasks SET status = 'pending', priority = $2, retry_count = 0,
            error_message = NULL, started_at = NULL, completed_at = NULL,
            claimed_by = NULL, claim_token = NULL, claim_expires_at = NULL
         WHERE id = ANY($1) AND status = 'completed' AND task_type = 'push'",
    )
    .bind(ids)
    .bind(CHECK_PRIORITY)
    .execute(conn)
    .await?;
    Ok(result.rows_affected() as i64)
}

/// Only an affirmative match on the peer's replication route skips a
/// manifest. A legacy peer answers 405, so it gets the usual manifest PUT.
/// A timeout or server error is not evidence that a write is needed.
pub(super) async fn manifest_held(
    probe: reqwest::RequestBuilder,
    digest: &str,
) -> Result<bool, (String, FailureScope)> {
    let response = probe.send().await.map_err(|_| {
        (
            "OCI manifest check unavailable".to_string(),
            FailureScope::Peer,
        )
    })?;
    match response.status() {
        reqwest::StatusCode::OK
            if response
                .headers()
                .get("docker-content-digest")
                .is_some_and(|v| v.as_bytes() == digest.as_bytes()) =>
        {
            Ok(true)
        }
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::METHOD_NOT_ALLOWED => Ok(false),
        reqwest::StatusCode::CONFLICT => Err((
            "The mirror tag points at a different digest".to_string(),
            FailureScope::Item,
        )),
        status => Err((
            format!("Peer did not confirm OCI manifest ({status})"),
            super::failure_scope_for_peer_response(status.as_u16(), ""),
        )),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::handlers::test_db_helpers as tdh;
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn oci_mirror_accepts_only_the_expected_manifest_and_respects_conflicts() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        for (status, header, expected) in [
            (200, digest.as_str(), Ok(true)),
            (200, "wrong", Err(FailureScope::Peer)),
            (404, "", Ok(false)),
            (405, "", Ok(false)),
            (409, "", Err(FailureScope::Item)),
            (503, "", Err(FailureScope::Peer)),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("HEAD"))
                .respond_with(
                    ResponseTemplate::new(status).insert_header("docker-content-digest", header),
                )
                .expect(1)
                .mount(&server)
                .await;
            let response = manifest_held(client.head(server.uri()), &digest).await;
            assert_eq!(response.map_err(|(_, scope)| scope), expected);
        }
    }

    #[tokio::test]
    async fn oci_mirror_rotates_completed_pushes_within_policy_and_reuses_the_same_rows() {
        let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
            return;
        };
        let pool = &fx.pool;
        let peer = tdh::register_test_peer(pool, "oci-mirror", "rotation").await;
        let mut tx = pool.begin().await.unwrap();
        let mut artifacts = vec![];
        for (i, status) in [
            "completed",
            "completed",
            "completed",
            "in_progress",
            "cancelled",
            "completed",
        ]
        .iter()
        .enumerate()
        {
            let key = if i == 5 {
                "files/a.bin"
            } else {
                "oci-manifests/object"
            };
            let artifact: Uuid = arsenal_store::query_scalar(
                "INSERT INTO artifacts (repository_id, path, name, size_bytes, checksum_sha256, content_type, storage_key)
                 VALUES ($1, $2, 'image', 3, 'abc', 'application/octet-stream', $3) RETURNING id",
            ).bind(fx.repo_id).bind(format!("v2/app/manifests/v{i}")).bind(key)
                .fetch_one(&mut *tx).await.unwrap();
            artifacts.push(artifact);
            arsenal_store::query(
                "INSERT INTO sync_tasks (artifact_id, peer_instance_id, status, completed_at)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(artifact)
            .bind(peer)
            .bind(*status)
            .bind(DateTime::<Utc>::from_timestamp(1_700_000_000 + i as i64, 0).unwrap())
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        let repo = fx.repo_id;
        // The older first image is deliberately outside this policy.
        assert_eq!(
            queue_batch(&mut tx, peer, repo, Some(&artifacts[1..]), 1)
                .await
                .unwrap(),
            1
        );
        assert_eq!(queue_batch(&mut tx, peer, repo, None, 1).await.unwrap(), 0);
        let pending: Uuid = arsenal_store::query_scalar(
            "SELECT artifact_id FROM sync_tasks WHERE peer_instance_id = $1 AND status = 'pending'",
        )
        .bind(peer)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(pending, artifacts[1]);
        arsenal_store::query(
            "UPDATE sync_tasks SET status = 'completed', completed_at = NOW()
                              WHERE peer_instance_id = $1 AND status = 'pending'",
        )
        .bind(peer)
        .execute(&mut *tx)
        .await
        .unwrap();
        assert_eq!(queue_batch(&mut tx, peer, repo, None, 2).await.unwrap(), 2);
        let tasks: Vec<(Uuid, String)> = arsenal_store::query_as(
            "SELECT artifact_id, status FROM sync_tasks WHERE peer_instance_id = $1",
        )
        .bind(peer)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(tasks.len(), artifacts.len());
        for (id, status) in artifacts.iter().zip([
            "pending",
            "completed",
            "pending",
            "in_progress",
            "cancelled",
            "completed",
        ]) {
            assert!(tasks.contains(&(*id, status.to_string())), "{tasks:?}");
        }
        tx.rollback().await.unwrap();
        arsenal_store::query("DELETE FROM peer_instances WHERE id = $1")
            .bind(peer)
            .execute(pool)
            .await
            .unwrap();
        fx.teardown().await;
    }
}
