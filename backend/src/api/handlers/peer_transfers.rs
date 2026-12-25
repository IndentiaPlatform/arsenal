//! What the transfers page shows: which peers there are, what is moving
//! between them and this instance now, and what waits, failed or arrived.

use arsenal_store::StorePool;
use axum::{
    extract::{Extension, Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::error::{AppError, Result};
use crate::services::transfer_board::{board, Direction, LiveTransfer, TransferStep, STEP};

/// Routes under `/api/v1/peers`.
pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/transfers", get(get_transfers))
        .route("/transfers/tasks", get(get_transfer_tasks))
        .route("/transfers/tasks/{id}/retry", post(retry_transfer))
}

/// A peer this instance sends to, with what the sync worker knows of it.
#[derive(Debug, Serialize, ToSchema, arsenal_store::FromRow)]
pub struct TransferPeer {
    pub id: Uuid,
    pub name: String,
    pub endpoint_url: String,
    /// `online`, `offline`, `syncing` or `degraded`.
    pub status: String,
    pub region: Option<String>,
    pub last_heartbeat_at: Option<DateTime<Utc>>,
    pub last_sync_at: Option<DateTime<Utc>>,
    /// Bits per second; null or 0 is unlimited.
    pub max_bandwidth_bps: Option<i64>,
    pub concurrent_transfers_limit: Option<i32>,
    /// Until when the worker leaves the peer alone after failures.
    pub backoff_until: Option<DateTime<Utc>>,
    pub consecutive_failures: i32,
    pub bytes_transferred_total: i64,
}

/// The state of this moment. Transfers and history are those of the server
/// process that answers.
#[derive(Debug, Serialize, ToSchema)]
pub struct TransfersResponse {
    /// What this instance calls itself.
    pub instance: String,
    pub generated_at: DateTime<Utc>,
    pub peers: Vec<TransferPeer>,
    pub sending: Vec<LiveTransfer>,
    pub receiving: Vec<LiveTransfer>,
    /// Length of one step of `history`.
    pub step_seconds: u64,
    /// Bytes per step over the last 15 minutes, oldest first.
    pub history: Vec<TransferStep>,
}

/// Transfers to and from peers at this moment
#[utoipa::path(
    get,
    path = "/transfers",
    context_path = "/api/v1/peers",
    tag = "peers",
    responses(
        (status = 200, description = "Peers, running transfers and recent throughput", body = TransfersResponse),
        (status = 403, description = "Admin access required"),
        (status = 500, description = "Internal server error")
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_transfers(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
) -> Result<Json<TransfersResponse>> {
    auth.require_unscoped_admin("peer transfers")?;
    let peers = transfer_peers(&state.db).await?;
    let mut sending = board().live(Direction::Sending);
    for transfer in &mut sending {
        transfer.peer_name = peers
            .iter()
            .find(|peer| Some(peer.id) == transfer.peer_id)
            .map(|peer| peer.name.clone());
    }
    let generated_at = Utc::now();
    Ok(Json(TransfersResponse {
        instance: state.config.peer_instance_name.clone(),
        generated_at,
        peers,
        sending,
        receiving: board().live(Direction::Receiving),
        step_seconds: STEP.as_secs(),
        history: board().history(generated_at.timestamp()),
    }))
}

async fn transfer_peers(db: &StorePool) -> Result<Vec<TransferPeer>> {
    arsenal_store::query_as(
        r#"
        SELECT id, name, endpoint_url, status, region, last_heartbeat_at, last_sync_at,
               max_bandwidth_bps, concurrent_transfers_limit, backoff_until,
               consecutive_failures, bytes_transferred_total
        FROM peer_instances
        WHERE is_local = false
        ORDER BY name
        "#,
    )
    .fetch_all(db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))
}

/// Which tasks to list.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum TaskState {
    /// Queued, in the order they are sent.
    #[default]
    Waiting,
    /// Failed, the latest first.
    Failed,
    /// Arrived, the latest first.
    Completed,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct TransferTasksQuery {
    /// `waiting` (the default), `failed` or `completed`.
    #[serde(default)]
    #[param(inline)]
    pub state: TaskState,
    /// Only tasks for this peer.
    pub peer_id: Option<Uuid>,
    /// Tasks to list, 50 by default and at most 200.
    pub limit: Option<i64>,
}

/// How many tasks a peer has per state.
#[derive(Debug, Serialize, ToSchema, arsenal_store::FromRow)]
pub struct TransferCounts {
    pub peer_id: Uuid,
    pub waiting: i64,
    /// Size of what waits. Layers the peer already holds are not sent, so
    /// less may move.
    pub waiting_bytes: i64,
    pub running: i64,
    pub failed: i64,
    pub completed_last_day: i64,
    pub completed_last_day_bytes: i64,
}

/// One queued, failed or finished task.
#[derive(Debug, Serialize, ToSchema, arsenal_store::FromRow)]
pub struct TransferTask {
    pub id: Uuid,
    /// Current source checksum, not a receipt for earlier versions of this tag.
    pub source_sha256: Option<String>,
    pub peer_id: Uuid,
    pub peer_name: String,
    /// `push` or `delete`.
    pub task_type: String,
    pub repository: Option<String>,
    pub path: Option<String>,
    pub size_bytes: Option<i64>,
    /// Bytes that were really sent.
    pub bytes_transferred: i64,
    pub error_message: Option<String>,
    pub retry_count: i32,
    pub max_retries: i32,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TransferTasksResponse {
    /// One entry per peer that has tasks.
    pub counts: Vec<TransferCounts>,
    pub items: Vec<TransferTask>,
}

/// Queued, failed and finished transfers to peers
#[utoipa::path(
    get,
    path = "/transfers/tasks",
    context_path = "/api/v1/peers",
    tag = "peers",
    params(TransferTasksQuery),
    responses(
        (status = 200, description = "Counts per peer, and the tasks in the requested state", body = TransferTasksResponse),
        (status = 403, description = "Admin access required"),
        (status = 500, description = "Internal server error")
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_transfer_tasks(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Query(query): Query<TransferTasksQuery>,
) -> Result<Json<TransferTasksResponse>> {
    auth.require_unscoped_admin("peer transfers")?;
    Ok(Json(TransferTasksResponse {
        counts: transfer_counts(&state.db).await?,
        items: transfer_tasks(&state.db, &query).await?,
    }))
}

async fn transfer_counts(db: &StorePool) -> Result<Vec<TransferCounts>> {
    arsenal_store::query_as(
        r#"
        SELECT st.peer_instance_id AS peer_id,
               COUNT(CASE WHEN st.status = 'pending' THEN 1 END)::BIGINT AS waiting,
               COALESCE(SUM(CASE WHEN st.status = 'pending' AND st.task_type = 'push'
                                 THEN a.size_bytes END), 0)::BIGINT AS waiting_bytes,
               COUNT(CASE WHEN st.status = 'in_progress' THEN 1 END)::BIGINT AS running,
               COUNT(CASE WHEN st.status = 'failed' THEN 1 END)::BIGINT AS failed,
               COUNT(CASE WHEN st.status = 'completed' THEN 1 END)::BIGINT AS completed_last_day,
               COALESCE(SUM(CASE WHEN st.status = 'completed'
                                 THEN st.bytes_transferred END), 0)::BIGINT
                   AS completed_last_day_bytes
        FROM sync_tasks st
        LEFT JOIN artifacts a ON a.id = st.artifact_id
        WHERE st.status IN ('pending', 'in_progress', 'failed')
           OR (st.status = 'completed' AND st.completed_at >= NOW() - INTERVAL '24 hours')
        GROUP BY st.peer_instance_id
        "#,
    )
    .fetch_all(db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))
}

/// Re-arm only a failed transfer. Claim ownership, subscriptions and peer
/// backoff remain the worker's responsibility. A live claim is never stolen.
pub async fn retry_transfer(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode> {
    auth.require_unscoped_admin("peer transfers")?;
    let result = arsenal_store::query(
        "UPDATE sync_tasks SET status='pending', retry_count=0, error_message=NULL,
             started_at=NULL, completed_at=NULL, claimed_by=NULL, claim_token=NULL, claim_expires_at=NULL
         WHERE id=$1 AND status='failed' AND task_type='push'
           AND EXISTS (SELECT 1 FROM artifacts a JOIN peer_repo_subscriptions s ON s.repository_id=a.repository_id
             WHERE a.id=sync_tasks.artifact_id AND a.is_deleted=false AND s.peer_instance_id=sync_tasks.peer_instance_id
             AND s.sync_enabled=true AND s.replication_mode IN ('push','mirror'))")
        .bind(id).execute(&state.db).await?;
    if result.rows_affected() != 1 {
        return Err(AppError::Conflict(
            "No failed push for an active subscription".into(),
        ));
    }
    Ok(axum::http::StatusCode::ACCEPTED)
}

async fn transfer_tasks(db: &StorePool, query: &TransferTasksQuery) -> Result<Vec<TransferTask>> {
    let (status, order) = match query.state {
        TaskState::Waiting => ("pending", "st.priority DESC, st.created_at"),
        TaskState::Failed => ("failed", "st.completed_at DESC"),
        TaskState::Completed => ("completed", "st.completed_at DESC"),
    };
    arsenal_store::query_as(format!(
        r#"
        SELECT st.id, st.peer_instance_id AS peer_id, p.name AS peer_name, st.task_type,
               COALESCE(r.key, st.target_repository_key) AS repository,
               COALESCE(a.path, st.target_path) AS path,
               a.size_bytes, a.checksum_sha256 AS source_sha256, st.bytes_transferred, st.error_message,
               st.retry_count, st.max_retries,
               st.created_at, st.started_at, st.completed_at
        FROM sync_tasks st
        JOIN peer_instances p ON p.id = st.peer_instance_id
        LEFT JOIN artifacts a ON a.id = st.artifact_id
        LEFT JOIN repositories r ON r.id = a.repository_id
        WHERE st.status = $1
          AND ($2::UUID IS NULL OR st.peer_instance_id = $2)
        ORDER BY {order}
        LIMIT $3
        "#
    ))
    .bind(status)
    .bind(query.peer_id)
    .bind(query.limit.unwrap_or(50).clamp(1, 200))
    .fetch_all(db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::handlers::test_db_helpers as tdh;
    use crate::services::transfer_board::Subject;
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    async fn read(state: &SharedState, uri: &str) -> Value {
        let mut admin = tdh::make_auth(Uuid::new_v4(), "transfers.admin");
        admin.is_admin = true;
        let app = tdh::router_with_auth_ext(router(), state.clone(), admin);
        let (status, body) = tdh::send(app, tdh::get(uri.to_string())).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body:?}");
        serde_json::from_slice(&body).unwrap()
    }

    fn of_peer(list: &Value, field: &str, peer: Uuid) -> Vec<Value> {
        let listed = list.as_array().unwrap().iter();
        listed
            .filter(|item| item[field] == json!(peer))
            .cloned()
            .collect()
    }

    #[tokio::test]
    async fn a_running_transfer_is_shown_with_the_name_of_its_peer() {
        let Some(pool) = tdh::try_pool().await else {
            return;
        };
        let state = tdh::build_state(pool.clone(), "/tmp/ph-peer-transfers-live");
        let peer = tdh::register_test_peer(&pool, "transfers", "live").await;
        let subject = Subject {
            peer_id: Some(peer),
            repository: "docker-hosted".into(),
            name: "app:1".into(),
            layer: Some((2, 5)),
            ..Subject::default()
        };
        let watch = board().begin(Direction::Sending, subject, Some(100), 0);
        watch.moved(40);
        let shown = read(&state, "/transfers").await;
        drop(watch);
        tdh::remove_test_peer(&pool, peer).await;

        assert_eq!(shown["instance"], json!(state.config.peer_instance_name));
        assert_eq!(shown["step_seconds"], 10);
        let peers = of_peer(&shown["peers"], "id", peer);
        assert_eq!(peers.len(), 1);
        assert!(peers[0].get("api_key").is_none(), "no credential leaves");
        let sending = of_peer(&shown["sending"], "peer_id", peer);
        assert_eq!(sending[0]["peer_name"], peers[0]["name"]);
        assert_eq!(sending[0]["done_bytes"], 40);
        assert_eq!(
            (&sending[0]["layer"], &sending[0]["layers"]),
            (&json!(2), &json!(5))
        );
    }

    #[tokio::test]
    async fn retry_only_rearms_a_failed_push_once() {
        let Some(fx) = tdh::Fixture::setup("local", "generic").await else {
            return;
        };
        let peer = tdh::subscribe_push_peer(&fx.pool, fx.repo_id, "retry").await;
        let artifact = tdh::seed_artifact(
            &fx.state,
            &fx.pool,
            &fx.repo_info("local", None),
            "pkg",
            "pkg",
            "pkg",
            "v1",
            "application/octet-stream",
            axum::body::Bytes::from_static(b"x"),
            fx.user_id,
        )
        .await;
        let id: Uuid = arsenal_store::query_scalar(
            "INSERT INTO sync_tasks(peer_instance_id,artifact_id,task_type,status,retry_count)
          VALUES ($1,$2,'push','failed',3) RETURNING id",
        )
        .bind(peer)
        .bind(artifact)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
        let admin = tdh::admin_auth(fx.user_id, &fx.username);
        let mut restricted = admin.clone();
        restricted.allowed_repo_ids =
            crate::models::access_scope::AccessScope::Restricted(vec![fx.repo_id]);
        assert!(
            retry_transfer(State(fx.state.clone()), Extension(restricted), Path(id))
                .await
                .is_err()
        );
        let retry = || retry_transfer(State(fx.state.clone()), Extension(admin.clone()), Path(id));
        assert_eq!(retry().await.unwrap(), StatusCode::ACCEPTED);
        assert!(retry().await.is_err());
        let result: (String, i32) =
            arsenal_store::query_as("SELECT status,retry_count FROM sync_tasks WHERE id=$1")
                .bind(id)
                .fetch_one(&fx.pool)
                .await
                .unwrap();
        assert_eq!(result, ("pending".to_string(), 0));
        tdh::delete_push_peer(&fx.pool, peer).await;
        fx.teardown().await;
    }

    #[tokio::test]
    async fn tasks_are_counted_and_listed_per_state() {
        let Some(pool) = tdh::try_pool().await else {
            return;
        };
        let state = tdh::build_state(pool.clone(), "/tmp/ph-peer-transfers-tasks");
        let peer = tdh::register_test_peer(&pool, "transfers", "tasks").await;
        // Deletes of removed artifacts carry their own address, so these need
        // no repository or artifact row.
        for (path, status, sent, error, hours_ago) in [
            ("a", "pending", 0, None, None),
            ("b", "pending", 0, None, None),
            ("c", "failed", 0, Some("HTTP request failed"), Some(1)),
            ("d", "completed", 70, None, Some(1)),
            ("e", "completed", 900, None, Some(48)),
        ] {
            let done = hours_ago.map(|h| Utc::now() - chrono::Duration::hours(h));
            arsenal_store::query(
                "INSERT INTO sync_tasks (peer_instance_id, task_type, status, bytes_transferred, \
                 error_message, completed_at, target_repository_key, target_path) \
                 VALUES ($1, 'delete', $2, $3, $4, $5, 'files', $6)",
            )
            .bind(peer)
            .bind(status)
            .bind(sent as i64)
            .bind(error)
            .bind(done)
            .bind(path)
            .execute(&pool)
            .await
            .unwrap();
        }
        let list = |query: &str| format!("/transfers/tasks?peer_id={peer}{query}");
        let waiting = read(&state, &list("")).await;
        let one = read(&state, &list("&limit=1")).await;
        let failed = read(&state, &list("&state=failed")).await;
        let completed = read(&state, &list("&state=completed")).await;
        tdh::remove_test_peer(&pool, peer).await;

        let counts = &of_peer(&waiting["counts"], "peer_id", peer)[0];
        for (field, count) in [
            ("waiting", 2),
            ("waiting_bytes", 0),
            ("running", 0),
            ("failed", 1),
            ("completed_last_day", 1),
            ("completed_last_day_bytes", 70),
        ] {
            assert_eq!(counts[field], count, "{field}");
        }
        assert_eq!(waiting["items"].as_array().unwrap().len(), 2);
        assert_eq!(one["items"].as_array().unwrap().len(), 1);
        assert_eq!(failed["items"][0]["error_message"], "HTTP request failed");
        assert_eq!(failed["items"][0]["repository"], "files");
        let paths: Vec<_> = completed["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, ["d", "e"], "the latest first");
    }
}
