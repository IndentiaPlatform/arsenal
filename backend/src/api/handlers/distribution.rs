//! Distribution & Edge Nodes API (`/api/v1/distribution`):
//! Edge node registration, health checks, and Release Bundle v2 distribution jobs.

use arsenal_store::FromRow;
use axum::{
    extract::{Extension, Path, State},
    http::StatusCode,
    routing::{get, post},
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
        .route("/edges", get(list_edges).post(create_edge))
        .route(
            "/edges/{id}",
            get(get_edge).patch(update_edge).delete(delete_edge),
        )
        .route("/edges/{id}/health", post(check_edge_health))
        .route("/jobs", get(list_jobs).post(create_distribution_job))
        .route("/jobs/{id}", get(get_job))
}

fn require_admin(auth: &AuthExtension) -> Result<()> {
    if !auth.is_admin {
        return Err(AppError::Unauthorized(
            "Administrator privileges required".to_string(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct EdgeNode {
    pub id: Uuid,
    pub name: String,
    pub display_name: String,
    pub url: String,
    pub region: String,
    pub zone: String,
    pub auth_type: String,
    pub api_key_ref: String,
    pub status: String,
    pub last_heartbeat_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub capabilities: Value,
    pub labels: Value,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateEdgeRequest {
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    pub url: String,
    #[serde(default = "default_region")]
    pub region: String,
    #[serde(default = "default_zone")]
    pub zone: String,
    #[serde(default = "default_auth_type")]
    pub auth_type: String,
    #[serde(default)]
    pub api_key_ref: String,
    #[serde(default = "default_obj")]
    pub labels: Value,
}

#[derive(Debug, Deserialize)]
pub struct UpdateEdgeRequest {
    pub display_name: Option<String>,
    pub url: Option<String>,
    pub region: Option<String>,
    pub zone: Option<String>,
    pub auth_type: Option<String>,
    pub api_key_ref: Option<String>,
    pub labels: Option<Value>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct DistributionJob {
    pub id: Uuid,
    pub release_bundle_name: String,
    pub release_bundle_version: String,
    pub operation: String,
    pub dry_run: bool,
    pub status: String,
    pub target_summary: Value,
    pub initiated_by: String,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct DistributionJobTarget {
    pub id: Uuid,
    pub job_id: Uuid,
    pub edge_node_id: Uuid,
    pub edge_node_name: String,
    pub status: String,
    pub artifact_count: i32,
    pub transferred_bytes: i64,
    pub message: String,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct DistributionJobDetail {
    #[serde(flatten)]
    pub job: DistributionJob,
    pub targets: Vec<DistributionJobTarget>,
}

#[derive(Debug, Deserialize)]
pub struct CreateDistributionJobRequest {
    pub release_bundle_name: String,
    pub release_bundle_version: String,
    #[serde(default = "default_operation")]
    pub operation: String,
    #[serde(default)]
    pub dry_run: bool,
    /// Optional explicit edge node names; if empty, filters by `regions` or all edges.
    #[serde(default)]
    pub edge_names: Vec<String>,
    #[serde(default)]
    pub regions: Vec<String>,
}

fn default_region() -> String {
    "eu-west".to_string()
}
fn default_zone() -> String {
    "default".to_string()
}
fn default_auth_type() -> String {
    "bearer".to_string()
}
fn default_operation() -> String {
    "distribute".to_string()
}
fn default_obj() -> Value {
    json!({})
}

pub(crate) fn select_target_edges<'a>(
    all: &'a [EdgeNode],
    names: &[String],
    regions: &[String],
) -> Vec<&'a EdgeNode> {
    all.iter()
        .filter(|e| {
            let name_ok = names.is_empty() || names.iter().any(|n| n.eq_ignore_ascii_case(&e.name));
            let region_ok =
                regions.is_empty() || regions.iter().any(|r| r.eq_ignore_ascii_case(&e.region));
            name_ok && region_ok
        })
        .collect()
}

pub(crate) fn aggregate_job_status(statuses: &[&str]) -> &'static str {
    if statuses.is_empty() {
        return "completed";
    }
    let failed = statuses.iter().filter(|s| **s == "failed").count();
    let completed = statuses
        .iter()
        .filter(|s| **s == "completed" || **s == "skipped")
        .count();
    if failed == statuses.len() {
        "failed"
    } else if failed > 0 && completed > 0 {
        "partial"
    } else if completed == statuses.len() {
        "completed"
    } else {
        "in_progress"
    }
}

async fn list_edges(State(state): State<SharedState>) -> Result<Json<Vec<EdgeNode>>> {
    let rows = arsenal_store::query_as::<_, EdgeNode>(
        "SELECT * FROM distribution_edge_nodes ORDER BY name ASC",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

async fn get_edge(
    State(state): State<SharedState>,
    Path(id): Path<Uuid>,
) -> Result<Json<EdgeNode>> {
    let edge = arsenal_store::query_as::<_, EdgeNode>(
        "SELECT * FROM distribution_edge_nodes WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Edge node '{id}' not found")))?;
    Ok(Json(edge))
}

fn validate_edge(url: &str) -> Result<()> {
    crate::api::validation::validate_outbound_url(url, "Edge URL")?;
    let parsed =
        reqwest::Url::parse(url).map_err(|_| AppError::Validation("Invalid edge URL".into()))?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(AppError::Validation(
            "Edge URL cannot contain credentials, a query or a fragment".into(),
        ));
    }
    Ok(())
}

async fn create_edge(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Json(req): Json<CreateEdgeRequest>,
) -> Result<(StatusCode, Json<EdgeNode>)> {
    require_admin(&auth)?;
    let name = req.name.trim().to_string();
    let url = req.url.trim().trim_end_matches('/').to_string();
    if name.is_empty() || (!url.starts_with("http://") && !url.starts_with("https://")) {
        return Err(AppError::Validation(
            "name and a valid http(s) url are required".to_string(),
        ));
    }
    validate_edge(&url)?;
    let display_name = if req.display_name.trim().is_empty() {
        name.clone()
    } else {
        req.display_name.trim().to_string()
    };

    let edge = arsenal_store::query_as::<_, EdgeNode>(
        "INSERT INTO distribution_edge_nodes (name, display_name, url, region, zone, auth_type, api_key_ref, labels, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         RETURNING *",
    )
    .bind(&name)
    .bind(&display_name)
    .bind(&url)
    .bind(&req.region)
    .bind(&req.zone)
    .bind(&req.auth_type)
    .bind(&req.api_key_ref)
    .bind(&req.labels)
    .bind(&auth.username)
    .fetch_one(&state.db)
    .await
    .map_err(|e| AppError::Conflict(format!("Could not register edge node '{name}': {e}")))?;

    Ok((StatusCode::CREATED, Json(edge)))
}

async fn update_edge(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateEdgeRequest>,
) -> Result<Json<EdgeNode>> {
    require_admin(&auth)?;
    if let Some(url) = &req.url {
        validate_edge(url.trim())?;
    }
    let edge = arsenal_store::query_as::<_, EdgeNode>(
        "UPDATE distribution_edge_nodes
         SET display_name = COALESCE($2, display_name),
             url = COALESCE($3, url),
             region = COALESCE($4, region),
             zone = COALESCE($5, zone),
             auth_type = COALESCE($6, auth_type),
             api_key_ref = COALESCE($7, api_key_ref),
             labels = COALESCE($8, labels),
             updated_at = NOW()
         WHERE id = $1
         RETURNING *",
    )
    .bind(id)
    .bind(req.display_name)
    .bind(req.url.map(|u| u.trim().trim_end_matches('/').to_string()))
    .bind(req.region)
    .bind(req.zone)
    .bind(req.auth_type)
    .bind(req.api_key_ref)
    .bind(req.labels)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Edge node '{id}' not found")))?;

    Ok(Json(edge))
}

async fn delete_edge(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    require_admin(&auth)?;
    let res = arsenal_store::query("DELETE FROM distribution_edge_nodes WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Edge node '{id}' not found")));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn check_edge_health(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(id): Path<Uuid>,
) -> Result<Json<EdgeNode>> {
    require_admin(&auth)?;
    let edge = arsenal_store::query_as::<_, EdgeNode>(
        "SELECT * FROM distribution_edge_nodes WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Edge node '{id}' not found")))?;

    let ping_url = format!("{}/health", edge.url.trim_end_matches('/'));
    validate_edge(&ping_url)?;
    let client = crate::services::http_client::base_client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|e| AppError::Internal(e.to_string()))?;

    let (status, last_error) = match client.get(&ping_url).send().await {
        Ok(resp) if resp.status().is_success() => ("online".to_string(), None),
        Ok(resp) => (
            "degraded".to_string(),
            Some(format!("HTTP {} from {ping_url}", resp.status().as_u16())),
        ),
        Err(e) => ("offline".to_string(), Some(e.to_string())),
    };

    let updated = arsenal_store::query_as::<_, EdgeNode>(
        "UPDATE distribution_edge_nodes
         SET status = $2,
             last_heartbeat_at = NOW(),
             last_error = $3,
             updated_at = NOW()
         WHERE id = $1
         RETURNING *",
    )
    .bind(id)
    .bind(&status)
    .bind(&last_error)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(updated))
}

async fn list_jobs(State(state): State<SharedState>) -> Result<Json<Vec<DistributionJob>>> {
    let rows = arsenal_store::query_as::<_, DistributionJob>(
        "SELECT * FROM distribution_jobs WHERE operation NOT IN ('registry_push','registry_preheat') ORDER BY created_at DESC LIMIT 100",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

async fn get_job(
    State(state): State<SharedState>,
    Path(id): Path<Uuid>,
) -> Result<Json<DistributionJobDetail>> {
    let job = arsenal_store::query_as::<_, DistributionJob>(
        "SELECT * FROM distribution_jobs WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Distribution job '{id}' not found")))?;

    let targets = arsenal_store::query_as::<_, DistributionJobTarget>(
        "SELECT * FROM distribution_job_targets WHERE job_id = $1 ORDER BY edge_node_name ASC",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;

    Ok(Json(DistributionJobDetail { job, targets }))
}

async fn create_distribution_job(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Json(req): Json<CreateDistributionJobRequest>,
) -> Result<(StatusCode, Json<DistributionJobDetail>)> {
    require_admin(&auth)?;
    if matches!(req.operation.as_str(), "registry_push" | "registry_preheat") {
        return Err(AppError::Validation(
            "Use the registry distribution endpoint".into(),
        ));
    }
    if !req.dry_run {
        return Err(AppError::Validation(
            "Edge transport is unavailable. Use dry_run=true to preview distribution.".into(),
        ));
    }
    if req.release_bundle_name.trim().is_empty() || req.release_bundle_version.trim().is_empty() {
        return Err(AppError::Validation(
            "release_bundle_name and release_bundle_version are required".to_string(),
        ));
    }

    let all_edges = arsenal_store::query_as::<_, EdgeNode>(
        "SELECT * FROM distribution_edge_nodes ORDER BY name ASC",
    )
    .fetch_all(&state.db)
    .await?;
    let selected = select_target_edges(&all_edges, &req.edge_names, &req.regions);
    if selected.is_empty() {
        return Err(AppError::Validation(
            "No matching edge nodes found for distribution".to_string(),
        ));
    }

    let job = arsenal_store::query_as::<_, DistributionJob>(
        "INSERT INTO distribution_jobs (release_bundle_name, release_bundle_version, operation, dry_run, status, initiated_by)
         VALUES ($1, $2, $3, $4, 'in_progress', $5)
         RETURNING *",
    )
    .bind(req.release_bundle_name.trim())
    .bind(req.release_bundle_version.trim())
    .bind(&req.operation)
    .bind(req.dry_run)
    .bind(&auth.username)
    .fetch_one(&state.db)
    .await?;

    let mut targets = Vec::with_capacity(selected.len());
    for edge in selected {
        let msg = format!(
            "Dry run: would {} {}:{} to {}",
            req.operation, req.release_bundle_name, req.release_bundle_version, edge.url
        );
        let target = arsenal_store::query_as::<_, DistributionJobTarget>(
            "INSERT INTO distribution_job_targets
             (job_id, edge_node_id, edge_node_name, status, artifact_count, transferred_bytes, message, started_at, completed_at)
             VALUES ($1, $2, $3, $4, 0, 0, $5, NOW(), NOW())
             RETURNING *",
        )
        .bind(job.id)
        .bind(edge.id)
        .bind(&edge.name)
        .bind("completed")
        .bind(&msg)
        .fetch_one(&state.db)
        .await?;
        targets.push(target);
    }

    let status_refs: Vec<&str> = targets.iter().map(|t| t.status.as_str()).collect();
    let final_status = aggregate_job_status(&status_refs);
    let summary = json!({
        "total": targets.len(),
        "completed": targets.iter().filter(|t| t.status == "completed").count(),
        "failed": targets.iter().filter(|t| t.status == "failed").count(),
    });

    let updated_job = arsenal_store::query_as::<_, DistributionJob>(
        "UPDATE distribution_jobs
         SET status = $2, target_summary = $3, completed_at = NOW()
         WHERE id = $1
         RETURNING *",
    )
    .bind(job.id)
    .bind(final_status)
    .bind(&summary)
    .fetch_one(&state.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(DistributionJobDetail {
            job: updated_job,
            targets,
        }),
    ))
}

#[cfg(ak_test_shard = "handlers-1")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_urls_reject_local_and_embedded_credentials() {
        for url in [
            "http://127.0.0.1",
            "http://169.254.169.254",
            "https://a:b@example.org",
            "https://example.org/?key=x",
        ] {
            assert!(validate_edge(url).is_err());
        }
        assert!(validate_edge("https://edge.example.org").is_ok());
    }

    fn mk_edge(name: &str, region: &str) -> EdgeNode {
        EdgeNode {
            id: Uuid::new_v4(),
            name: name.to_string(),
            display_name: name.to_string(),
            url: format!("https://{name}.example.local"),
            region: region.to_string(),
            zone: "a".to_string(),
            auth_type: "bearer".to_string(),
            api_key_ref: String::new(),
            status: "online".to_string(),
            last_heartbeat_at: None,
            last_error: None,
            capabilities: json!({}),
            labels: json!({}),
            created_by: "admin".to_string(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn target_selection_and_status_aggregation() {
        let edges = vec![mk_edge("edge-nl", "eu-west"), mk_edge("edge-us", "us-east")];
        let eu = select_target_edges(&edges, &[], &["eu-west".to_string()]);
        assert_eq!(eu.len(), 1);
        assert_eq!(eu[0].name, "edge-nl");

        assert_eq!(
            aggregate_job_status(&["completed", "completed"]),
            "completed"
        );
        assert_eq!(aggregate_job_status(&["completed", "failed"]), "partial");
        assert_eq!(aggregate_job_status(&["failed", "failed"]), "failed");
    }
}
