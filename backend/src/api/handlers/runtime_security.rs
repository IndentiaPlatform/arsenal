//! Runtime Security API (`/api/v1/runtime`):
//! Kubernetes/OKD cluster inventory, workload snapshot ingestion, and live
//! image assessment against Arsenal's artifact store and governance posture.

use arsenal_store::FromRow;
use axum::{
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::error::{AppError, Result};

pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/overview", get(runtime_overview))
        .route("/clusters", get(list_clusters).post(register_cluster))
        .route("/clusters/{id}", get(get_cluster).delete(delete_cluster))
        .route(
            "/clusters/{id}/snapshots",
            get(list_snapshots).post(ingest_snapshot),
        )
        .route("/clusters/{id}/workloads", get(list_workloads))
}

fn require_admin(auth: &AuthExtension) -> Result<()> {
    if !auth.is_admin {
        return Err(AppError::Unauthorized(
            "Administrator privileges required".to_string(),
        ));
    }
    Ok(())
}

#[derive(Debug, Serialize, FromRow)]
pub struct RuntimeCluster {
    pub id: Uuid,
    pub name: String,
    pub display_name: String,
    pub provider: String,
    pub api_url: String,
    pub region: String,
    pub environment: String,
    pub status: String,
    pub agent_version: String,
    pub last_snapshot_at: Option<DateTime<Utc>>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct RegisterClusterRequest {
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default)]
    pub api_url: String,
    #[serde(default = "default_region")]
    pub region: String,
    #[serde(default = "default_env")]
    pub environment: String,
    #[serde(default)]
    pub agent_version: String,
}

#[derive(Debug, Serialize, FromRow)]
pub struct RuntimeWorkload {
    pub id: Uuid,
    pub cluster_id: Uuid,
    pub namespace: String,
    pub workload_kind: String,
    pub workload_name: String,
    pub pod_name: String,
    pub container_name: String,
    pub image_ref: String,
    pub image_digest: String,
    pub running_since: Option<DateTime<Utc>>,
    pub last_seen_at: DateTime<Utc>,
    pub matched_artifact_id: Option<Uuid>,
    pub matched_repo_key: Option<String>,
    pub is_verified: bool,
    pub vuln_summary: Value,
    pub governance_status: String,
}

#[derive(Debug, Serialize, FromRow)]
pub struct RuntimeSnapshot {
    pub id: Uuid,
    pub cluster_id: Uuid,
    pub workload_count: i32,
    pub verified_count: i32,
    pub unverified_count: i32,
    pub vulnerable_count: i32,
    pub captured_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct IngestWorkloadItem {
    pub namespace: String,
    #[serde(default = "default_kind")]
    pub workload_kind: String,
    pub workload_name: String,
    pub pod_name: String,
    pub container_name: String,
    pub image_ref: String,
    #[serde(default)]
    pub image_digest: String,
    pub running_since: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct IngestSnapshotRequest {
    #[serde(default)]
    pub agent_version: String,
    pub workloads: Vec<IngestWorkloadItem>,
}

#[derive(Debug, Deserialize, Default)]
pub struct WorkloadQuery {
    pub namespace: Option<String>,
    pub unverified_only: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct RuntimeOverview {
    pub total_clusters: i64,
    pub connected_clusters: i64,
    pub total_workloads: i64,
    pub verified_workloads: i64,
    pub shadow_workloads: i64,
    pub vulnerable_workloads: i64,
}

fn default_provider() -> String {
    "okd".to_string()
}
fn default_region() -> String {
    "eu-west".to_string()
}
fn default_env() -> String {
    "prod".to_string()
}
fn default_kind() -> String {
    "Deployment".to_string()
}

/// Extract a normalized bare hex SHA-256 digest from either `sha256:<hex>`,
/// `docker-pullable://...sha256:<hex>`, or `<hex>`.
pub(crate) fn normalize_sha256_digest(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = if let Some((_, after)) = trimmed.rsplit_once("sha256:") {
        after
    } else {
        trimmed
    };
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

async fn runtime_overview(State(state): State<SharedState>) -> Result<Json<RuntimeOverview>> {
    let total_clusters: i64 = arsenal_store::query_scalar("SELECT COUNT(*) FROM runtime_clusters")
        .fetch_one(&state.db)
        .await?;
    let connected_clusters: i64 = arsenal_store::query_scalar(
        "SELECT COUNT(*) FROM runtime_clusters WHERE status = 'connected'",
    )
    .fetch_one(&state.db)
    .await?;
    let total_workloads: i64 =
        arsenal_store::query_scalar("SELECT COUNT(*) FROM runtime_workloads")
            .fetch_one(&state.db)
            .await?;
    let verified_workloads: i64 = arsenal_store::query_scalar(
        "SELECT COUNT(*) FROM runtime_workloads WHERE is_verified = TRUE",
    )
    .fetch_one(&state.db)
    .await?;
    let vulnerable_workloads: i64 = arsenal_store::query_scalar(
        "SELECT COUNT(*) FROM runtime_workloads
         WHERE COALESCE((vuln_summary->>'critical')::int, 0) > 0
            OR COALESCE((vuln_summary->>'high')::int, 0) > 0",
    )
    .fetch_one(&state.db)
    .await?;

    Ok(Json(RuntimeOverview {
        total_clusters,
        connected_clusters,
        total_workloads,
        verified_workloads,
        shadow_workloads: (total_workloads - verified_workloads).max(0),
        vulnerable_workloads,
    }))
}

async fn list_clusters(State(state): State<SharedState>) -> Result<Json<Vec<RuntimeCluster>>> {
    let rows = arsenal_store::query_as::<_, RuntimeCluster>(
        "SELECT * FROM runtime_clusters ORDER BY name ASC",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

async fn get_cluster(
    State(state): State<SharedState>,
    Path(id): Path<Uuid>,
) -> Result<Json<RuntimeCluster>> {
    let row = arsenal_store::query_as::<_, RuntimeCluster>(
        "SELECT * FROM runtime_clusters WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Runtime cluster '{id}' not found")))?;
    Ok(Json(row))
}

async fn register_cluster(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Json(req): Json<RegisterClusterRequest>,
) -> Result<(StatusCode, Json<RuntimeCluster>)> {
    require_admin(&auth)?;
    let name = req.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::Validation("name is required".to_string()));
    }
    let display_name = if req.display_name.trim().is_empty() {
        name.clone()
    } else {
        req.display_name.trim().to_string()
    };

    let cluster = arsenal_store::query_as::<_, RuntimeCluster>(
        "INSERT INTO runtime_clusters (name, display_name, provider, api_url, region, environment, agent_version, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING *",
    )
    .bind(&name)
    .bind(&display_name)
    .bind(&req.provider)
    .bind(&req.api_url)
    .bind(&req.region)
    .bind(&req.environment)
    .bind(&req.agent_version)
    .bind(&auth.username)
    .fetch_one(&state.db)
    .await
    .map_err(|e| AppError::Conflict(format!("Could not register cluster '{name}': {e}")))?;

    Ok((StatusCode::CREATED, Json(cluster)))
}

async fn delete_cluster(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    require_admin(&auth)?;
    let res = arsenal_store::query("DELETE FROM runtime_clusters WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Runtime cluster '{id}' not found"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn ingest_snapshot(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(cluster_id): Path<Uuid>,
    Json(req): Json<IngestSnapshotRequest>,
) -> Result<(StatusCode, Json<RuntimeSnapshot>)> {
    require_admin(&auth)?;
    let mut tx = state.db.begin().await?;
    if arsenal_store::query("SELECT id FROM runtime_clusters WHERE id = $1 FOR UPDATE")
        .bind(cluster_id)
        .fetch_optional(&mut *tx)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound(format!(
            "Runtime cluster '{cluster_id}' not found"
        )));
    }

    // Replace current snapshot inventory for this cluster.
    arsenal_store::query("DELETE FROM runtime_workloads WHERE cluster_id = $1")
        .bind(cluster_id)
        .execute(&mut *tx)
        .await?;

    let mut verified_count: i32 = 0;
    let mut unverified_count: i32 = 0;
    let mut vulnerable_count: i32 = 0;

    for w in &req.workloads {
        let bare_sha = normalize_sha256_digest(&w.image_digest)
            .or_else(|| normalize_sha256_digest(&w.image_ref));

        let matched: Option<(Uuid, String)> = if let Some(ref sha) = bare_sha {
            arsenal_store::query_as::<_, (Uuid, String)>(
                "SELECT a.id, r.key FROM artifacts a
                 JOIN repositories r ON r.id = a.repository_id
                 WHERE a.is_deleted = FALSE AND LOWER(a.checksum_sha256) = $1
                 LIMIT 1",
            )
            .bind(sha)
            .fetch_optional(&mut *tx)
            .await?
        } else {
            None
        };

        let (matched_id, matched_repo, is_verified, gov_status) = match matched {
            Some((aid, rkey)) => {
                verified_count += 1;
                (Some(aid), Some(rkey), true, "verified".to_string())
            }
            None => {
                unverified_count += 1;
                (None, None, false, "shadow".to_string())
            }
        };

        // Check if scan_results exist for the matched artifact.
        let vuln_summary = if let Some(aid) = matched_id {
            let counts: Option<(i32, i32, i32, i32)> = arsenal_store::query_as(
                "SELECT COALESCE(critical_count,0), COALESCE(high_count,0), COALESCE(medium_count,0), COALESCE(low_count,0)
                 FROM scan_results
                 WHERE artifact_id = $1 AND status = 'completed' AND origin = 'local_scan'
                   AND scan_completeness = 'complete' AND checksum_sha256 = $2
                 ORDER BY completed_at DESC NULLS LAST, created_at DESC
                 LIMIT 1",
            )
            .bind(aid)
            .bind(&bare_sha)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((c, h, m, l)) = counts {
                if c > 0 || h > 0 {
                    vulnerable_count += 1;
                }
                json!({"scanned": true, "critical": c, "high": h, "medium": m, "low": l})
            } else {
                json!({"scanned": false})
            }
        } else {
            json!({"scanned": false})
        };

        let _ = arsenal_store::query(
            "INSERT INTO runtime_workloads
             (cluster_id, namespace, workload_kind, workload_name, pod_name, container_name, image_ref, image_digest, running_since, last_seen_at, matched_artifact_id, matched_repo_key, is_verified, vuln_summary, governance_status)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, NOW(), $10, $11, $12, $13, $14)
             ON CONFLICT (cluster_id, namespace, pod_name, container_name) DO UPDATE SET
               image_ref = EXCLUDED.image_ref,
               image_digest = EXCLUDED.image_digest,
               last_seen_at = NOW(),
               matched_artifact_id = EXCLUDED.matched_artifact_id,
               matched_repo_key = EXCLUDED.matched_repo_key,
               is_verified = EXCLUDED.is_verified,
               vuln_summary = EXCLUDED.vuln_summary,
               governance_status = EXCLUDED.governance_status",
        )
        .bind(cluster_id)
        .bind(&w.namespace)
        .bind(&w.workload_kind)
        .bind(&w.workload_name)
        .bind(&w.pod_name)
        .bind(&w.container_name)
        .bind(&w.image_ref)
        .bind(&w.image_digest)
        .bind(w.running_since)
        .bind(matched_id)
        .bind(matched_repo)
        .bind(is_verified)
        .bind(&vuln_summary)
        .bind(&gov_status)
        .execute(&mut *tx)
        .await?;
    }

    let snapshot = arsenal_store::query_as::<_, RuntimeSnapshot>(
        "INSERT INTO runtime_snapshots (cluster_id, workload_count, verified_count, unverified_count, vulnerable_count)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING *",
    )
    .bind(cluster_id)
    .bind(req.workloads.len() as i32)
    .bind(verified_count)
    .bind(unverified_count)
    .bind(vulnerable_count)
    .fetch_one(&mut *tx)
    .await?;

    let _ = arsenal_store::query(
        "UPDATE runtime_clusters
         SET status = 'connected',
             agent_version = CASE WHEN $2 <> '' THEN $2 ELSE agent_version END,
             last_snapshot_at = NOW(),
             updated_at = NOW()
         WHERE id = $1",
    )
    .bind(cluster_id)
    .bind(&req.agent_version)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(snapshot)))
}

async fn list_snapshots(
    State(state): State<SharedState>,
    Path(cluster_id): Path<Uuid>,
) -> Result<Json<Vec<RuntimeSnapshot>>> {
    let rows = arsenal_store::query_as::<_, RuntimeSnapshot>(
        "SELECT * FROM runtime_snapshots WHERE cluster_id = $1 ORDER BY captured_at DESC LIMIT 50",
    )
    .bind(cluster_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

async fn list_workloads(
    State(state): State<SharedState>,
    Path(cluster_id): Path<Uuid>,
    Query(q): Query<WorkloadQuery>,
) -> Result<Json<Vec<RuntimeWorkload>>> {
    let rows = match (q.namespace.filter(|s| !s.is_empty()), q.unverified_only) {
        (Some(ns), Some(true)) => {
            arsenal_store::query_as::<_, RuntimeWorkload>(
                "SELECT * FROM runtime_workloads WHERE cluster_id = $1 AND namespace = $2 AND is_verified = FALSE ORDER BY namespace, workload_name",
            )
            .bind(cluster_id)
            .bind(ns)
            .fetch_all(&state.db)
            .await?
        }
        (Some(ns), _) => {
            arsenal_store::query_as::<_, RuntimeWorkload>(
                "SELECT * FROM runtime_workloads WHERE cluster_id = $1 AND namespace = $2 ORDER BY namespace, workload_name",
            )
            .bind(cluster_id)
            .bind(ns)
            .fetch_all(&state.db)
            .await?
        }
        (None, Some(true)) => {
            arsenal_store::query_as::<_, RuntimeWorkload>(
                "SELECT * FROM runtime_workloads WHERE cluster_id = $1 AND is_verified = FALSE ORDER BY namespace, workload_name",
            )
            .bind(cluster_id)
            .fetch_all(&state.db)
            .await?
        }
        (None, _) => {
            arsenal_store::query_as::<_, RuntimeWorkload>(
                "SELECT * FROM runtime_workloads WHERE cluster_id = $1 ORDER BY namespace, workload_name",
            )
            .bind(cluster_id)
            .fetch_all(&state.db)
            .await?
        }
    };
    Ok(Json(rows))
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_image_digests_from_kube_image_ids() {
        let hex = "a".repeat(64);
        assert_eq!(
            normalize_sha256_digest(&format!(
                "docker-pullable://registry.example.org/team/app@sha256:{hex}"
            )),
            Some(hex.clone())
        );
        assert_eq!(
            normalize_sha256_digest(&format!("sha256:{}", hex.to_uppercase())),
            Some(hex)
        );
        assert_eq!(normalize_sha256_digest("not-a-digest"), None);
    }
}
