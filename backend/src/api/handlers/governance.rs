//! AppTrust-compatible Governance API (`/api/v1/governance`):
//! Applications, Policies & Rules, Evaluations, Waivers, and Activity Log.

use arsenal_store::FromRow;
use axum::{
    extract::{Extension, Path, Query, State},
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
        .route(
            "/applications",
            get(list_applications).post(create_application),
        )
        .route(
            "/applications/{key}",
            get(get_application)
                .patch(update_application)
                .delete(delete_application),
        )
        .route(
            "/applications/{key}/evaluations",
            get(list_evaluations).post(run_evaluation),
        )
        .route("/policies", get(list_policies).post(create_policy))
        .route(
            "/policies/{key}",
            get(get_policy).patch(update_policy).delete(delete_policy),
        )
        .route("/waivers", get(list_waivers).post(create_waiver))
        .route("/waivers/{id}/approve", post(approve_waiver))
        .route("/waivers/{id}/reject", post(reject_waiver))
        .route("/waivers/{id}/revoke", post(revoke_waiver))
        .route("/activity", get(list_activity))
}

fn require_admin(auth: &AuthExtension) -> Result<()> {
    if !auth.is_admin {
        return Err(AppError::Unauthorized(
            "Administrator privileges required".to_string(),
        ));
    }
    Ok(())
}

async fn log_activity(
    state: &SharedState,
    application_id: Option<Uuid>,
    actor: &str,
    action: &str,
    resource_type: &str,
    resource_id: &str,
    details: Value,
) {
    let _ = arsenal_store::query(
        "INSERT INTO governance_activity_log (application_id, actor, action, resource_type, resource_id, details)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(application_id)
    .bind(actor)
    .bind(action)
    .bind(resource_type)
    .bind(resource_id)
    .bind(details)
    .execute(&state.db)
    .await;
}

#[derive(Debug, Serialize, FromRow)]
pub struct GovernanceApplication {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    pub description: String,
    pub project_key: String,
    pub criticality: String,
    pub owner: String,
    pub labels: Value,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateApplicationRequest {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_project")]
    pub project_key: String,
    #[serde(default = "default_criticality")]
    pub criticality: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default = "default_obj")]
    pub labels: Value,
}

#[derive(Debug, Deserialize)]
pub struct UpdateApplicationRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub criticality: Option<String>,
    pub owner: Option<String>,
    pub labels: Option<Value>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct GovernancePolicy {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    pub description: String,
    pub policy_type: String,
    pub enforcement: String,
    pub rules: Value,
    pub rego_source: String,
    pub stage_scope: Vec<String>,
    pub enabled: bool,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreatePolicyRequest {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_policy_type")]
    pub policy_type: String,
    #[serde(default = "default_enforcement")]
    pub enforcement: String,
    #[serde(default = "default_arr")]
    pub rules: Value,
    #[serde(default)]
    pub rego_source: String,
    #[serde(default)]
    pub stage_scope: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct UpdatePolicyRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub enforcement: Option<String>,
    pub rules: Option<Value>,
    pub rego_source: Option<String>,
    pub stage_scope: Option<Vec<String>>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct GovernanceEvaluation {
    pub id: Uuid,
    pub application_id: Uuid,
    pub release_bundle_name: String,
    pub release_bundle_version: String,
    pub stage: String,
    pub status: String,
    pub summary: Value,
    pub verdicts: Value,
    pub evaluated_by: String,
    pub evaluated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct RunEvaluationRequest {
    #[serde(default)]
    pub release_bundle_name: String,
    #[serde(default)]
    pub release_bundle_version: String,
    #[serde(default = "default_stage")]
    pub stage: String,
    #[serde(default)]
    pub facts: EvaluationFacts,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvaluationFacts {
    #[serde(default)]
    pub critical_vulns: u64,
    #[serde(default)]
    pub high_vulns: u64,
    #[serde(default)]
    pub medium_vulns: u64,
    #[serde(default)]
    pub licenses: Vec<String>,
    #[serde(default)]
    pub evidence_types: Vec<String>,
    #[serde(default)]
    pub signed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolicyVerdict {
    pub policy_key: String,
    pub policy_name: String,
    pub enforcement: String,
    pub status: String,
    pub reasons: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiver_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct GovernanceWaiver {
    pub id: Uuid,
    pub application_id: Uuid,
    pub policy_key: String,
    pub rule_id: String,
    pub scope_ref: String,
    pub reason: String,
    pub status: String,
    pub requested_by: String,
    pub approved_by: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateWaiverRequest {
    pub application_key: String,
    pub policy_key: String,
    #[serde(default = "default_star")]
    pub rule_id: String,
    #[serde(default = "default_star")]
    pub scope_ref: String,
    pub reason: String,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct GovernanceActivity {
    pub id: Uuid,
    pub application_id: Option<Uuid>,
    pub actor: String,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub details: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Default)]
pub struct AppQuery {
    pub project_key: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct WaiverQuery {
    pub application_key: Option<String>,
    pub status: Option<String>,
}

fn default_project() -> String {
    "default".to_string()
}
fn default_criticality() -> String {
    "medium".to_string()
}
fn default_policy_type() -> String {
    "security".to_string()
}
fn default_enforcement() -> String {
    "enforce".to_string()
}
fn default_stage() -> String {
    "prod".to_string()
}
fn default_star() -> String {
    "*".to_string()
}
fn default_true() -> bool {
    true
}
fn default_obj() -> Value {
    json!({})
}
fn default_arr() -> Value {
    json!([])
}

pub(crate) fn evaluate_policy(
    policy: &GovernancePolicy,
    facts: &EvaluationFacts,
    active_waivers: &[GovernanceWaiver],
    now: DateTime<Utc>,
) -> PolicyVerdict {
    let mut violations: Vec<String> = Vec::new();
    if !policy.rego_source.trim().is_empty() || policy.rules.as_array().is_none_or(Vec::is_empty) {
        violations
            .push("A non-empty list of supported rules is required. Rego is unavailable.".into());
    }
    if let Some(rules) = policy.rules.as_array() {
        for rule in rules {
            let kind = rule.get("type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "max_critical_vulns" => {
                    let max = rule.get("max").and_then(Value::as_u64).unwrap_or(0);
                    if facts.critical_vulns > max {
                        violations.push(format!(
                            "critical vulnerabilities {} exceed max {}",
                            facts.critical_vulns, max
                        ));
                    }
                }
                "max_high_vulns" => {
                    let max = rule.get("max").and_then(Value::as_u64).unwrap_or(0);
                    if facts.high_vulns > max {
                        violations.push(format!(
                            "high vulnerabilities {} exceed max {}",
                            facts.high_vulns, max
                        ));
                    }
                }
                "deny_licenses" => {
                    if let Some(denied) = rule.get("licenses").and_then(Value::as_array) {
                        for d in denied.iter().filter_map(Value::as_str) {
                            if facts.licenses.iter().any(|l| l.eq_ignore_ascii_case(d)) {
                                violations.push(format!("denied license detected: {d}"));
                            }
                        }
                    }
                }
                "require_evidence" => {
                    if let Some(req_types) = rule.get("evidence_types").and_then(Value::as_array) {
                        for et in req_types.iter().filter_map(Value::as_str) {
                            if !facts
                                .evidence_types
                                .iter()
                                .any(|e| e.eq_ignore_ascii_case(et))
                            {
                                violations.push(format!("missing required evidence: {et}"));
                            }
                        }
                    }
                }
                "require_signature" => {
                    let required = rule
                        .get("required")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    if required && !facts.signed {
                        violations.push("artifact/release bundle is not signed".to_string());
                    }
                }
                _ => violations.push(format!("unsupported rule: {kind}")),
            }
        }
    }

    if violations.is_empty() {
        return PolicyVerdict {
            policy_key: policy.key.clone(),
            policy_name: policy.name.clone(),
            enforcement: policy.enforcement.clone(),
            status: "passed".to_string(),
            reasons: vec![],
            waiver_id: None,
        };
    }

    if let Some(w) = active_waivers.iter().find(|w| {
        w.status == "approved"
            && w.policy_key == policy.key
            && w.rule_id == "*"
            && w.scope_ref == "*"
            && w.expires_at.is_none_or(|exp| exp > now)
    }) {
        return PolicyVerdict {
            policy_key: policy.key.clone(),
            policy_name: policy.name.clone(),
            enforcement: policy.enforcement.clone(),
            status: "waived".to_string(),
            reasons: violations,
            waiver_id: Some(w.id),
        };
    }

    let status = if policy.enforcement == "warn" {
        "warned"
    } else {
        "failed"
    };
    PolicyVerdict {
        policy_key: policy.key.clone(),
        policy_name: policy.name.clone(),
        enforcement: policy.enforcement.clone(),
        status: status.to_string(),
        reasons: violations,
        waiver_id: None,
    }
}

pub(crate) fn aggregate_evaluation_status(verdicts: &[PolicyVerdict]) -> &'static str {
    if verdicts.iter().any(|v| v.status == "failed") {
        "failed"
    } else if verdicts.iter().any(|v| v.status == "warned") {
        "warned"
    } else if verdicts.iter().any(|v| v.status == "waived") {
        "waived"
    } else {
        "passed"
    }
}

async fn list_applications(
    State(state): State<SharedState>,
    Query(q): Query<AppQuery>,
) -> Result<Json<Vec<GovernanceApplication>>> {
    let rows = if let Some(project) = q.project_key.filter(|s| !s.is_empty()) {
        arsenal_store::query_as::<_, GovernanceApplication>(
            "SELECT * FROM governance_applications WHERE project_key = $1 ORDER BY name ASC",
        )
        .bind(project)
        .fetch_all(&state.db)
        .await?
    } else {
        arsenal_store::query_as::<_, GovernanceApplication>(
            "SELECT * FROM governance_applications ORDER BY name ASC",
        )
        .fetch_all(&state.db)
        .await?
    };
    Ok(Json(rows))
}

async fn get_application(
    State(state): State<SharedState>,
    Path(key): Path<String>,
) -> Result<Json<GovernanceApplication>> {
    let app = arsenal_store::query_as::<_, GovernanceApplication>(
        "SELECT * FROM governance_applications WHERE key = $1",
    )
    .bind(&key)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Governance application '{key}' not found")))?;
    Ok(Json(app))
}

async fn create_application(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Json(req): Json<CreateApplicationRequest>,
) -> Result<(StatusCode, Json<GovernanceApplication>)> {
    require_admin(&auth)?;
    let key = req.key.trim().to_string();
    if key.is_empty() || req.name.trim().is_empty() {
        return Err(AppError::Validation(
            "key and name are required".to_string(),
        ));
    }
    let app = arsenal_store::query_as::<_, GovernanceApplication>(
        "INSERT INTO governance_applications (key, name, description, project_key, criticality, owner, labels, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING *",
    )
    .bind(&key)
    .bind(req.name.trim())
    .bind(&req.description)
    .bind(&req.project_key)
    .bind(&req.criticality)
    .bind(&req.owner)
    .bind(&req.labels)
    .bind(&auth.username)
    .fetch_one(&state.db)
    .await
    .map_err(|e| AppError::Conflict(format!("Could not create application '{key}': {e}")))?;

    log_activity(
        &state,
        Some(app.id),
        &auth.username,
        "application.created",
        "application",
        &app.key,
        json!({"name": app.name, "criticality": app.criticality}),
    )
    .await;

    Ok((StatusCode::CREATED, Json(app)))
}

async fn update_application(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(key): Path<String>,
    Json(req): Json<UpdateApplicationRequest>,
) -> Result<Json<GovernanceApplication>> {
    require_admin(&auth)?;
    let app = arsenal_store::query_as::<_, GovernanceApplication>(
        "UPDATE governance_applications
         SET name = COALESCE($2, name),
             description = COALESCE($3, description),
             criticality = COALESCE($4, criticality),
             owner = COALESCE($5, owner),
             labels = COALESCE($6, labels),
             updated_at = NOW()
         WHERE key = $1
         RETURNING *",
    )
    .bind(&key)
    .bind(req.name)
    .bind(req.description)
    .bind(req.criticality)
    .bind(req.owner)
    .bind(req.labels)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Governance application '{key}' not found")))?;

    log_activity(
        &state,
        Some(app.id),
        &auth.username,
        "application.updated",
        "application",
        &app.key,
        json!({"criticality": app.criticality}),
    )
    .await;

    Ok(Json(app))
}

async fn delete_application(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(key): Path<String>,
) -> Result<StatusCode> {
    require_admin(&auth)?;
    let res = arsenal_store::query("DELETE FROM governance_applications WHERE key = $1")
        .bind(&key)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Governance application '{key}' not found"
        )));
    }
    log_activity(
        &state,
        None,
        &auth.username,
        "application.deleted",
        "application",
        &key,
        json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_policies(State(state): State<SharedState>) -> Result<Json<Vec<GovernancePolicy>>> {
    let rows = arsenal_store::query_as::<_, GovernancePolicy>(
        "SELECT * FROM governance_policies ORDER BY name ASC",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

async fn get_policy(
    State(state): State<SharedState>,
    Path(key): Path<String>,
) -> Result<Json<GovernancePolicy>> {
    let policy = arsenal_store::query_as::<_, GovernancePolicy>(
        "SELECT * FROM governance_policies WHERE key = $1",
    )
    .bind(&key)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Governance policy '{key}' not found")))?;
    Ok(Json(policy))
}

async fn create_policy(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Json(req): Json<CreatePolicyRequest>,
) -> Result<(StatusCode, Json<GovernancePolicy>)> {
    require_admin(&auth)?;
    let key = req.key.trim().to_string();
    if key.is_empty() || req.name.trim().is_empty() {
        return Err(AppError::Validation(
            "key and name are required".to_string(),
        ));
    }
    let policy = arsenal_store::query_as::<_, GovernancePolicy>(
        "INSERT INTO governance_policies (key, name, description, policy_type, enforcement, rules, rego_source, stage_scope, enabled, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         RETURNING *",
    )
    .bind(&key)
    .bind(req.name.trim())
    .bind(&req.description)
    .bind(&req.policy_type)
    .bind(&req.enforcement)
    .bind(&req.rules)
    .bind(&req.rego_source)
    .bind(&req.stage_scope)
    .bind(req.enabled)
    .bind(&auth.username)
    .fetch_one(&state.db)
    .await
    .map_err(|e| AppError::Conflict(format!("Could not create policy '{key}': {e}")))?;

    log_activity(
        &state,
        None,
        &auth.username,
        "policy.created",
        "policy",
        &policy.key,
        json!({"type": policy.policy_type, "enforcement": policy.enforcement}),
    )
    .await;

    Ok((StatusCode::CREATED, Json(policy)))
}

async fn update_policy(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(key): Path<String>,
    Json(req): Json<UpdatePolicyRequest>,
) -> Result<Json<GovernancePolicy>> {
    require_admin(&auth)?;
    let policy = arsenal_store::query_as::<_, GovernancePolicy>(
        "UPDATE governance_policies
         SET name = COALESCE($2, name),
             description = COALESCE($3, description),
             enforcement = COALESCE($4, enforcement),
             rules = COALESCE($5, rules),
             rego_source = COALESCE($6, rego_source),
             stage_scope = COALESCE($7, stage_scope),
             enabled = COALESCE($8, enabled),
             updated_at = NOW()
         WHERE key = $1
         RETURNING *",
    )
    .bind(&key)
    .bind(req.name)
    .bind(req.description)
    .bind(req.enforcement)
    .bind(req.rules)
    .bind(req.rego_source)
    .bind(req.stage_scope)
    .bind(req.enabled)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Governance policy '{key}' not found")))?;

    log_activity(
        &state,
        None,
        &auth.username,
        "policy.updated",
        "policy",
        &policy.key,
        json!({"enabled": policy.enabled, "enforcement": policy.enforcement}),
    )
    .await;

    Ok(Json(policy))
}

async fn delete_policy(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(key): Path<String>,
) -> Result<StatusCode> {
    require_admin(&auth)?;
    let res = arsenal_store::query("DELETE FROM governance_policies WHERE key = $1")
        .bind(&key)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Governance policy '{key}' not found"
        )));
    }
    log_activity(
        &state,
        None,
        &auth.username,
        "policy.deleted",
        "policy",
        &key,
        json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_evaluations(
    State(state): State<SharedState>,
    Path(key): Path<String>,
) -> Result<Json<Vec<GovernanceEvaluation>>> {
    let app = arsenal_store::query_as::<_, GovernanceApplication>(
        "SELECT * FROM governance_applications WHERE key = $1",
    )
    .bind(&key)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Governance application '{key}' not found")))?;

    let evals = arsenal_store::query_as::<_, GovernanceEvaluation>(
        "SELECT * FROM governance_evaluations WHERE application_id = $1 ORDER BY evaluated_at DESC LIMIT 100",
    )
    .bind(app.id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(evals))
}

async fn run_evaluation(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(key): Path<String>,
    Json(req): Json<RunEvaluationRequest>,
) -> Result<(StatusCode, Json<GovernanceEvaluation>)> {
    let app = arsenal_store::query_as::<_, GovernanceApplication>(
        "SELECT * FROM governance_applications WHERE key = $1",
    )
    .bind(&key)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Governance application '{key}' not found")))?;

    let policies = arsenal_store::query_as::<_, GovernancePolicy>(
        "SELECT * FROM governance_policies WHERE enabled = TRUE ORDER BY key ASC",
    )
    .fetch_all(&state.db)
    .await?;

    let waivers = arsenal_store::query_as::<_, GovernanceWaiver>(
        "SELECT * FROM governance_waivers WHERE application_id = $1 AND status = 'approved'",
    )
    .bind(app.id)
    .fetch_all(&state.db)
    .await?;

    let now = Utc::now();
    let verdicts: Vec<PolicyVerdict> = policies
        .iter()
        .filter(|p| {
            p.stage_scope.is_empty()
                || p.stage_scope
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&req.stage))
        })
        .map(|p| evaluate_policy(p, &req.facts, &waivers, now))
        .collect();

    let overall = aggregate_evaluation_status(&verdicts);
    let summary = json!({
        "total_policies": verdicts.len(),
        "passed": verdicts.iter().filter(|v| v.status == "passed").count(),
        "failed": verdicts.iter().filter(|v| v.status == "failed").count(),
        "warned": verdicts.iter().filter(|v| v.status == "warned").count(),
        "waived": verdicts.iter().filter(|v| v.status == "waived").count(),
    });
    let verdicts_json = serde_json::to_value(&verdicts).unwrap_or_else(|_| json!([]));

    let eval = arsenal_store::query_as::<_, GovernanceEvaluation>(
        "INSERT INTO governance_evaluations
         (application_id, release_bundle_name, release_bundle_version, stage, status, summary, verdicts, evaluated_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING *",
    )
    .bind(app.id)
    .bind(&req.release_bundle_name)
    .bind(&req.release_bundle_version)
    .bind(&req.stage)
    .bind(overall)
    .bind(&summary)
    .bind(&verdicts_json)
    .bind(&auth.username)
    .fetch_one(&state.db)
    .await?;

    log_activity(
        &state,
        Some(app.id),
        &auth.username,
        "evaluation.completed",
        "evaluation",
        &eval.id.to_string(),
        json!({"stage": eval.stage, "status": eval.status, "summary": summary}),
    )
    .await;

    Ok((StatusCode::CREATED, Json(eval)))
}

async fn list_waivers(
    State(state): State<SharedState>,
    Query(q): Query<WaiverQuery>,
) -> Result<Json<Vec<GovernanceWaiver>>> {
    let rows = if let Some(app_key) = q.application_key.filter(|s| !s.is_empty()) {
        arsenal_store::query_as::<_, GovernanceWaiver>(
            "SELECT w.* FROM governance_waivers w
             JOIN governance_applications a ON a.id = w.application_id
             WHERE a.key = $1
             ORDER BY w.created_at DESC",
        )
        .bind(app_key)
        .fetch_all(&state.db)
        .await?
    } else if let Some(st) = q.status.filter(|s| !s.is_empty()) {
        arsenal_store::query_as::<_, GovernanceWaiver>(
            "SELECT * FROM governance_waivers WHERE status = $1 ORDER BY created_at DESC",
        )
        .bind(st)
        .fetch_all(&state.db)
        .await?
    } else {
        arsenal_store::query_as::<_, GovernanceWaiver>(
            "SELECT * FROM governance_waivers ORDER BY created_at DESC LIMIT 200",
        )
        .fetch_all(&state.db)
        .await?
    };
    Ok(Json(rows))
}

async fn create_waiver(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Json(req): Json<CreateWaiverRequest>,
) -> Result<(StatusCode, Json<GovernanceWaiver>)> {
    if req.rule_id != "*" || req.scope_ref != "*" {
        return Err(AppError::Validation(
            "Only policy-wide waivers are supported".into(),
        ));
    }
    if req.reason.trim().is_empty() {
        return Err(AppError::Validation("reason is required".to_string()));
    }
    let app = arsenal_store::query_as::<_, GovernanceApplication>(
        "SELECT * FROM governance_applications WHERE key = $1",
    )
    .bind(&req.application_key)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| {
        AppError::NotFound(format!(
            "Governance application '{}' not found",
            req.application_key
        ))
    })?;

    let waiver = arsenal_store::query_as::<_, GovernanceWaiver>(
        "INSERT INTO governance_waivers (application_id, policy_key, rule_id, scope_ref, reason, status, requested_by, expires_at)
         VALUES ($1, $2, $3, $4, $5, 'pending', $6, $7)
         RETURNING *",
    )
    .bind(app.id)
    .bind(&req.policy_key)
    .bind(&req.rule_id)
    .bind(&req.scope_ref)
    .bind(req.reason.trim())
    .bind(&auth.username)
    .bind(req.expires_at)
    .fetch_one(&state.db)
    .await?;

    log_activity(
        &state,
        Some(app.id),
        &auth.username,
        "waiver.requested",
        "waiver",
        &waiver.id.to_string(),
        json!({"policy_key": waiver.policy_key, "reason": waiver.reason}),
    )
    .await;

    Ok((StatusCode::CREATED, Json(waiver)))
}

async fn transition_waiver(
    state: &SharedState,
    auth: &AuthExtension,
    id: Uuid,
    new_status: &str,
) -> Result<Json<GovernanceWaiver>> {
    require_admin(auth)?;
    let waiver = arsenal_store::query_as::<_, GovernanceWaiver>(
        "UPDATE governance_waivers
         SET status = $2,
             approved_by = CASE WHEN $2 = 'approved' THEN $3 ELSE approved_by END,
             updated_at = NOW()
         WHERE id = $1
         RETURNING *",
    )
    .bind(id)
    .bind(new_status)
    .bind(&auth.username)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Waiver '{id}' not found")))?;

    log_activity(
        state,
        Some(waiver.application_id),
        &auth.username,
        &format!("waiver.{new_status}"),
        "waiver",
        &waiver.id.to_string(),
        json!({"policy_key": waiver.policy_key}),
    )
    .await;

    Ok(Json(waiver))
}

async fn approve_waiver(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(id): Path<Uuid>,
) -> Result<Json<GovernanceWaiver>> {
    transition_waiver(&state, &auth, id, "approved").await
}

async fn reject_waiver(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(id): Path<Uuid>,
) -> Result<Json<GovernanceWaiver>> {
    transition_waiver(&state, &auth, id, "rejected").await
}

async fn revoke_waiver(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(id): Path<Uuid>,
) -> Result<Json<GovernanceWaiver>> {
    transition_waiver(&state, &auth, id, "revoked").await
}

async fn list_activity(State(state): State<SharedState>) -> Result<Json<Vec<GovernanceActivity>>> {
    let rows = arsenal_store::query_as::<_, GovernanceActivity>(
        "SELECT * FROM governance_activity_log ORDER BY created_at DESC LIMIT 200",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

#[cfg(ak_test_shard = "handlers-1")]
#[cfg(test)]
mod tests {
    use super::*;

    fn sample_policy(enforcement: &str, rules: Value) -> GovernancePolicy {
        GovernancePolicy {
            id: Uuid::new_v4(),
            key: "prod-gate".to_string(),
            name: "Production Gate".to_string(),
            description: String::new(),
            policy_type: "security".to_string(),
            enforcement: enforcement.to_string(),
            rules,
            rego_source: String::new(),
            stage_scope: vec!["prod".to_string()],
            enabled: true,
            created_by: "admin".to_string(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn policy_fails_on_vulns_and_missing_signature_and_waiver_overrides() {
        let policy = sample_policy(
            "enforce",
            json!([
                {"type": "max_critical_vulns", "max": 0},
                {"type": "deny_licenses", "licenses": ["AGPL-3.0"]},
                {"type": "require_signature", "required": true}
            ]),
        );
        let facts = EvaluationFacts {
            critical_vulns: 1,
            licenses: vec!["AGPL-3.0".to_string()],
            signed: false,
            ..Default::default()
        };
        let now = Utc::now();
        let verdict = evaluate_policy(&policy, &facts, &[], now);
        assert_eq!(verdict.status, "failed");
        assert_eq!(verdict.reasons.len(), 3);

        let waiver = GovernanceWaiver {
            id: Uuid::new_v4(),
            application_id: Uuid::new_v4(),
            policy_key: "prod-gate".to_string(),
            rule_id: "*".to_string(),
            scope_ref: "*".to_string(),
            reason: "Temporary exception".to_string(),
            status: "approved".to_string(),
            requested_by: "dev".to_string(),
            approved_by: Some("admin".to_string()),
            expires_at: Some(now + chrono::Duration::days(7)),
            created_at: now,
            updated_at: now,
        };
        let mut narrow = waiver.clone();
        narrow.scope_ref = "elsewhere".into();
        assert_eq!(
            evaluate_policy(&policy, &facts, &[narrow], now).status,
            "failed"
        );
        let unknown = sample_policy("enforce", json!([{"type":"unknown"}]));
        assert_eq!(evaluate_policy(&unknown, &facts, &[], now).status, "failed");
        let waived = evaluate_policy(&policy, &facts, std::slice::from_ref(&waiver), now);
        assert_eq!(waived.status, "waived");
        assert_eq!(waived.waiver_id, Some(waiver.id));
        assert_eq!(aggregate_evaluation_status(&[waived]), "waived");
    }

    #[test]
    fn warn_policy_does_not_fail_evaluation() {
        let policy = sample_policy("warn", json!([{"type": "max_high_vulns", "max": 2}]));
        let facts = EvaluationFacts {
            high_vulns: 5,
            ..Default::default()
        };
        let v = evaluate_policy(&policy, &facts, &[], Utc::now());
        assert_eq!(v.status, "warned");
        assert_eq!(aggregate_evaluation_status(&[v]), "warned");
    }
}
