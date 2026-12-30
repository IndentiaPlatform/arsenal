//! Repositories in projects (plan task 3.6, REQ-ACCESS-027, 028, 029):
//!
//! - a repository created with `projectKey` is assigned to that project
//!   (native `repositories.project_id`, hook in `compat/repos/handlers.rs`);
//! - `GET /access/api/v1/projects/_/repositories/<r>` → `{assigned_to,
//!   environments, shared_with_projects, shared_with_all_projects,
//!   share_permissions}`;
//! - `PUT /access/api/v1/projects/_/attach/repositories/<r>/<k>` assigns an
//!   existing repository, `DELETE .../attach/repositories/<r>` unassigns it;
//! - `PUT|DELETE /access/api/v1/projects/_/share/repositories/<r>/<k>` shares
//!   with / unshares from one project, without `<k>` with all projects
//!   (`compat_ax_repo_shares`, migration 1000);
//! - `GET /artifactory/api/admin/projects/<k>/connectableRepos` → `{repos}`,
//!   the repositories no project holds yet.
//!
//! Assignment is the native column, so native project grants follow it. The
//! Artifactory repository document keeps `projectKey` in the compat row; the
//! attach routes keep both in step. Every route is admin-only.

use arsenal_store::StorePool;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::{AccessError, ArtifactoryError};
use crate::compat::repos::model::RepoView;
use crate::error::AppError;

use super::projects::existing_project;

type AccessResult<T> = Result<T, AccessError>;

/// The repository-document field naming the project.
pub const PROJECT_KEY_FIELD: &str = "projectKey";

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

fn bad_request(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

fn repo_not_found(key: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Could not find repository `{key}`"),
    )
}

/// The project key a repository body names: a non-empty `projectKey`
/// string, else none. A non-string value is `400`.
pub fn body_project_key(body: &Map<String, Value>) -> Result<Option<&str>, String> {
    match body.get(PROJECT_KEY_FIELD) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim()).filter(|s| !s.is_empty())),
        Some(_) => Err(format!(
            "Invalid value for '{PROJECT_KEY_FIELD}': expected a string"
        )),
    }
}

/// Before a repository create: the project its `projectKey` names, checked
/// to exist (`400` otherwise, nothing created yet).
pub async fn project_of_body(
    db: &StorePool,
    body: &Map<String, Value>,
) -> Result<Option<Uuid>, ArtifactoryError> {
    let Some(key) = body_project_key(body).map_err(ArtifactoryError::bad_request)? else {
        return Ok(None);
    };
    project_id(db, key)
        .await?
        .map(Some)
        .ok_or_else(|| ArtifactoryError::bad_request(format!("Project '{key}' does not exist")))
}

/// The id of project `key`, if any.
async fn project_id(db: &StorePool, key: &str) -> Result<Option<Uuid>, AppError> {
    arsenal_store::query_scalar("SELECT id FROM projects WHERE key = $1")
        .bind(key)
        .fetch_optional(db)
        .await
        .map_err(db_err)
}

/// After a successful repository create (hook 5): assign it to `project`.
pub async fn assign_on_create(
    state: &SharedState,
    repo_id: Uuid,
    repo_key: &str,
    project: Option<Uuid>,
) -> Result<(), ArtifactoryError> {
    if project.is_some() {
        set_project(state, repo_id, repo_key, project).await?;
    }
    Ok(())
}

/// Set (or clear) the native assignment and drop every cached view of it.
async fn set_project(
    state: &SharedState,
    repo_id: Uuid,
    repo_key: &str,
    project: Option<Uuid>,
) -> Result<(), AppError> {
    let before: Option<Uuid> =
        arsenal_store::query_scalar("SELECT project_id FROM repositories WHERE id = $1")
            .bind(repo_id)
            .fetch_optional(&state.db)
            .await
            .map_err(db_err)?
            .flatten();
    arsenal_store::query(
        "UPDATE repositories SET project_id = $2, updated_at = now() WHERE id = $1",
    )
    .bind(repo_id)
    .bind(project)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    crate::api::invalidate_repo_key(&state.repo_cache, &state.repo_miss_cache, repo_key).await;
    state.permission_service.invalidate_cache();
    // Per-repository member grants (roles narrower than the project's
    // environments) follow the repository (review M4).
    if before != project {
        resync(state, [before, project]).await?;
    }
    Ok(())
}

/// Re-sync the member grants of the projects a repository was or is in.
pub async fn resync(
    state: &SharedState,
    projects: impl IntoIterator<Item = Option<Uuid>>,
) -> Result<(), AppError> {
    super::member_grants::resync_repository(state, projects)
        .await
        .map_err(|_| AppError::Database("could not update project member grants".into()))
}

/// Keep the compat row's `projectKey` in step with the assignment.
async fn set_document_key(
    db: &StorePool,
    repo_id: Uuid,
    key: Option<&str>,
) -> Result<(), AppError> {
    arsenal_store::query(
        "UPDATE compat_repo_config SET updated_at = now(), config = CASE \
           WHEN $2::text IS NULL THEN config - 'projectKey' \
           ELSE jsonb_set(config, '{projectKey}', to_jsonb($2::text)) END \
         WHERE repository_id = $1",
    )
    .bind(repo_id)
    .bind(key)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// A repository as the project routes see it.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRepo {
    pub id: Uuid,
    pub key: String,
    pub project_key: Option<String>,
    pub environments: Vec<String>,
}

/// The repository `key` (hidden `~...` rows never match), or `404`.
async fn existing_repo(db: &StorePool, key: &str) -> AccessResult<ProjectRepo> {
    let row: Option<(Uuid, String, Option<String>, Option<Value>)> = arsenal_store::query_as(
        "SELECT r.id, r.key, p.key, c.config -> 'environments' \
         FROM repositories r \
         LEFT JOIN projects p ON p.id = r.project_id \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = $1 AND r.key NOT LIKE '~%'",
    )
    .bind(key)
    .fetch_optional(db)
    .await
    .map_err(db_err)?;
    let (id, key, project_key, envs) = row.ok_or_else(|| repo_not_found(key))?;
    Ok(ProjectRepo {
        id,
        key,
        project_key,
        environments: environment_names(envs.as_ref()),
    })
}

/// The string entries of a stored `environments` value.
pub fn environment_names(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The shares of one repository: `(target project key or None for "all",
/// read_only)`, the per-project ones sorted by key.
async fn shares_of(db: &StorePool, repo_id: Uuid) -> AccessResult<Vec<(Option<String>, bool)>> {
    let rows: Vec<(Option<String>, bool)> = arsenal_store::query_as(
        "SELECT p.key, s.read_only FROM compat_ax_repo_shares s \
         LEFT JOIN projects p ON p.id = s.target_project_id \
         WHERE s.repository_id = $1 ORDER BY p.key NULLS FIRST",
    )
    .bind(repo_id)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(rows)
}

/// The wire document of a repository's project state.
pub fn repo_document(repo: &ProjectRepo, shares: &[(Option<String>, bool)]) -> Value {
    let projects: Vec<&str> = shares.iter().filter_map(|(k, _)| k.as_deref()).collect();
    let all = shares.iter().any(|(k, _)| k.is_none());
    let permissions: Vec<Value> = shares
        .iter()
        .map(|(k, ro)| {
            json!({
                "target": k.as_deref().unwrap_or("*"),
                "read_only": ro,
            })
        })
        .collect();
    let mut doc = json!({
        "resource_name": repo.key,
        "environments": repo.environments,
        "shared_with_projects": projects,
        "shared_with_all_projects": all,
        "share_permissions": permissions,
        // What the project provider reads back for `read_only` (one flag
        // per repository in the original): set when every share is.
        "shared_read_only": !shares.is_empty() && shares.iter().all(|(_, ro)| *ro),
    });
    if let Some(k) = &repo.project_key {
        doc["assigned_to"] = json!(k);
    }
    doc
}

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/access/api/v1/projects/_/repositories/{repo}",
            get(read_repo),
        )
        .route(
            "/access/api/v1/projects/_/attach/repositories/{repo}/{project}",
            put(attach),
        )
        .route(
            "/access/api/v1/projects/_/attach/repositories/{repo}",
            axum::routing::delete(detach),
        )
        .route(
            "/access/api/v1/projects/_/share/repositories/{repo}/{project}",
            put(share_one).delete(unshare_one),
        )
        .route(
            "/access/api/v1/projects/_/share/repositories/{repo}",
            put(share_all).delete(unshare_all),
        )
        .route(
            "/artifactory/api/admin/projects/{project}/connectableRepos",
            get(connectable),
        )
}

/// `GET /access/api/v1/projects/_/repositories/<r>`.
pub async fn read_repo(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<Json<Value>> {
    let repo = existing_repo(&state.db, &key).await?;
    let shares = shares_of(&state.db, repo.id).await?;
    Ok(Json(repo_document(&repo, &shares)))
}

/// Whether attaching a repository held by `current` to `target` is allowed:
/// unassigned or already in `target`.
pub fn attach_refusal(repo: &str, current: Option<&str>, target: &str) -> Option<AccessError> {
    match current {
        Some(c) if c != target => Some(bad_request(format!(
            "Repository '{repo}' is already assigned to project '{c}'"
        ))),
        _ => None,
    }
}

/// `PUT /access/api/v1/projects/_/attach/repositories/<r>/<k>`.
pub async fn attach(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, project)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    attach_to(&state, &key, &project).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Assign repository `key` to project `project` (unknown repository or
/// project `404`, held by another project `400`). Shared with the
/// `PUT /access/api/v1/projects/<k>/repositories/<r>` helper (task 3.7).
pub async fn attach_to(state: &SharedState, key: &str, project: &str) -> AccessResult<()> {
    let repo = existing_repo(&state.db, key).await?;
    let project = existing_project(&state.db, project).await?;
    if let Some(refusal) = attach_refusal(&repo.key, repo.project_key.as_deref(), &project.key) {
        return Err(refusal);
    }
    set_project(state, repo.id, &repo.key, Some(project.id)).await?;
    set_document_key(&state.db, repo.id, Some(&project.key)).await?;
    Ok(())
}

/// Replace the `environments` of repository `key`'s compat row (task 3.7).
/// The repository must exist (`404`).
pub async fn set_environments(
    db: &StorePool,
    key: &str,
    environments: &[String],
) -> AccessResult<()> {
    let repo = existing_repo(db, key).await?;
    arsenal_store::query(
        "UPDATE compat_repo_config SET updated_at = now(), \
           config = jsonb_set(config, '{environments}', to_jsonb($2::text[])) \
         WHERE repository_id = $1",
    )
    .bind(repo.id)
    .bind(environments)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// The keys of the (visible) repositories a project holds.
pub async fn repositories_of(db: &StorePool, project_id: Uuid) -> AccessResult<Vec<String>> {
    let keys: Vec<String> = arsenal_store::query_scalar(
        "SELECT key FROM repositories WHERE project_id = $1 AND key NOT LIKE '~%' ORDER BY key",
    )
    .bind(project_id)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(keys)
}

/// Unassign every repository of a project and drop their shares (task 3.7,
/// `DELETE /access/api/v1/projects/<k>/resources`).
pub async fn detach_all(state: &SharedState, project_id: Uuid) -> AccessResult<()> {
    for key in repositories_of(&state.db, project_id).await? {
        detach_key(state, &key).await?;
    }
    Ok(())
}

/// `DELETE /access/api/v1/projects/_/attach/repositories/<r>`: unassign and
/// drop the shares (they belong to the project that held it).
pub async fn detach(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<StatusCode> {
    detach_key(&state, &key).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn detach_key(state: &SharedState, key: &str) -> AccessResult<()> {
    let repo = existing_repo(&state.db, key).await?;
    arsenal_store::query("DELETE FROM compat_ax_repo_shares WHERE repository_id = $1")
        .bind(repo.id)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    set_project(state, repo.id, &repo.key, None).await?;
    set_document_key(&state.db, repo.id, None).await?;
    Ok(())
}

/// A share needs a repository that a project holds, and a target other than
/// that project.
pub fn share_refusal(repo: &ProjectRepo, target: Option<&str>) -> Option<AccessError> {
    match (&repo.project_key, target) {
        (None, _) => Some(bad_request(format!(
            "Repository '{}' is not assigned to a project",
            repo.key
        ))),
        (Some(owner), Some(t)) if owner == t => Some(bad_request(format!(
            "Repository '{}' cannot be shared with its own project '{owner}'",
            repo.key
        ))),
        _ => None,
    }
}

/// `?readOnly=` / `?read_only=` of a share request.
#[derive(Debug, Default, Deserialize)]
pub struct ShareQuery {
    #[serde(rename = "readOnly")]
    pub read_only_camel: Option<bool>,
    pub read_only: Option<bool>,
}

impl ShareQuery {
    pub fn read_only(&self) -> bool {
        self.read_only_camel.or(self.read_only).unwrap_or(false)
    }
}

async fn share(
    state: &SharedState,
    key: &str,
    target: Option<&str>,
    read_only: bool,
) -> AccessResult<StatusCode> {
    let repo = existing_repo(&state.db, key).await?;
    let target_id = match target {
        Some(t) => Some(existing_project(&state.db, t).await?.id),
        None => None,
    };
    if let Some(refusal) = share_refusal(&repo, target) {
        return Err(refusal);
    }
    let sql = if target_id.is_some() {
        "INSERT INTO compat_ax_repo_shares (repository_id, target_project_id, read_only) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (repository_id, target_project_id) WHERE target_project_id IS NOT NULL \
         DO UPDATE SET read_only = EXCLUDED.read_only"
    } else {
        "INSERT INTO compat_ax_repo_shares (repository_id, target_project_id, read_only) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (repository_id) WHERE target_project_id IS NULL \
         DO UPDATE SET read_only = EXCLUDED.read_only"
    };
    arsenal_store::query(sql)
        .bind(repo.id)
        .bind(target_id)
        .bind(read_only)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    state.permission_service.invalidate_cache();
    Ok(StatusCode::NO_CONTENT)
}

async fn unshare(state: &SharedState, key: &str, target: Option<&str>) -> AccessResult<StatusCode> {
    let repo = existing_repo(&state.db, key).await?;
    let target_id = match target {
        Some(t) => Some(existing_project(&state.db, t).await?.id),
        None => None,
    };
    arsenal_store::query(
        "DELETE FROM compat_ax_repo_shares WHERE repository_id = $1 \
           AND target_project_id IS NOT DISTINCT FROM $2",
    )
    .bind(repo.id)
    .bind(target_id)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    state.permission_service.invalidate_cache();
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /access/api/v1/projects/_/share/repositories/<r>/<k>`.
pub async fn share_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, project)): Path<(String, String)>,
    Query(q): Query<ShareQuery>,
) -> AccessResult<StatusCode> {
    share(&state, &key, Some(&project), q.read_only()).await
}

/// `DELETE /access/api/v1/projects/_/share/repositories/<r>/<k>`.
pub async fn unshare_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path((key, project)): Path<(String, String)>,
) -> AccessResult<StatusCode> {
    unshare(&state, &key, Some(&project)).await
}

/// `PUT /access/api/v1/projects/_/share/repositories/<r>`: all projects.
pub async fn share_all(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
    Query(q): Query<ShareQuery>,
) -> AccessResult<StatusCode> {
    share(&state, &key, None, q.read_only()).await
}

/// `DELETE /access/api/v1/projects/_/share/repositories/<r>`.
pub async fn unshare_all(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(key): Path<String>,
) -> AccessResult<StatusCode> {
    unshare(&state, &key, None).await
}

/// `GET /artifactory/api/admin/projects/<k>/connectableRepos`: the
/// repositories no project holds, which can be attached to `<k>`.
pub async fn connectable(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(project): Path<String>,
) -> Result<Json<Value>, ArtifactoryError> {
    if project_id(&state.db, &project).await?.is_none() {
        return Err(ArtifactoryError::not_found(format!(
            "Project '{project}' does not exist"
        )));
    }
    let keys: Vec<String> = arsenal_store::query_scalar(
        "SELECT key FROM repositories WHERE project_id IS NULL AND key NOT LIKE '~%' ORDER BY key",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Json(json!({ "repos": keys })))
}

/// Hook of `compat/repos/handlers.rs::list` (tools wave, REQ-TF-124): with
/// `?project=<k>`, only the repositories `<k>` holds or that are shared with
/// it (directly or with all projects). An unknown project lists nothing.
pub async fn filter_by_project(
    db: &StorePool,
    views: Vec<RepoView>,
    project: Option<&str>,
) -> Result<Vec<RepoView>, AppError> {
    let Some(project) = project.map(str::trim).filter(|p| !p.is_empty()) else {
        return Ok(views);
    };
    let shared: Vec<String> = arsenal_store::query_scalar(
        "SELECT r.key FROM compat_ax_repo_shares s JOIN repositories r ON r.id = s.repository_id \
         WHERE s.target_project_id IS NULL \
            OR s.target_project_id = (SELECT id FROM projects WHERE key = $1)",
    )
    .bind(project)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    Ok(in_project(views, project, &shared.into_iter().collect()))
}

/// The views held by `project` (by their `projectKey`) or in `shared`.
pub fn in_project(
    views: Vec<RepoView>,
    project: &str,
    shared: &std::collections::HashSet<String>,
) -> Vec<RepoView> {
    views
        .into_iter()
        .filter(|v| {
            shared.contains(&v.key)
                || v.config.get(PROJECT_KEY_FIELD).and_then(Value::as_str) == Some(project)
        })
        .collect()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn view(key: &str, project: Option<&str>) -> RepoView {
        let mut config = Map::new();
        if let Some(p) = project {
            config.insert(PROJECT_KEY_FIELD.into(), json!(p));
        }
        RepoView {
            key: key.into(),
            rclass: crate::compat::repos::model::RClass::Local,
            package_type: crate::compat::repos::model::PackageType::parse("generic").unwrap(),
            description: None,
            url: None,
            username: None,
            has_password: false,
            members: vec![],
            config,
        }
    }

    #[test]
    fn project_filter_keeps_held_and_shared_repositories() {
        let views = vec![
            view("own", Some("p")),
            view("other", Some("q")),
            view("free", None),
        ];
        let shared: std::collections::HashSet<String> = ["other".to_string()].into_iter().collect();
        let keys: Vec<String> = in_project(views.clone(), "p", &shared)
            .into_iter()
            .map(|v| v.key)
            .collect();
        assert_eq!(keys, vec!["own", "other"]);
        let keys: Vec<String> = in_project(views, "z", &Default::default())
            .into_iter()
            .map(|v| v.key)
            .collect();
        assert!(keys.is_empty());
    }

    fn repo(project: Option<&str>) -> ProjectRepo {
        ProjectRepo {
            id: Uuid::nil(),
            key: "r1".into(),
            project_key: project.map(str::to_string),
            environments: vec!["DEV".into()],
        }
    }

    #[test]
    fn body_project_key_reads_strings_only() {
        let b = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(body_project_key(&b(json!({}))).unwrap(), None);
        assert_eq!(
            body_project_key(&b(json!({"projectKey": null}))).unwrap(),
            None
        );
        assert_eq!(
            body_project_key(&b(json!({"projectKey": " "}))).unwrap(),
            None
        );
        assert_eq!(
            body_project_key(&b(json!({"projectKey": "ab"}))).unwrap(),
            Some("ab")
        );
        assert!(body_project_key(&b(json!({"projectKey": 1}))).is_err());
    }

    #[test]
    fn environments_keep_the_strings() {
        assert!(environment_names(None).is_empty());
        assert!(environment_names(Some(&json!("DEV"))).is_empty());
        assert_eq!(
            environment_names(Some(&json!(["DEV", 3, "PROD"]))),
            vec!["DEV".to_string(), "PROD".to_string()]
        );
    }

    #[test]
    fn the_document_names_owner_and_shares() {
        let doc = repo_document(
            &repo(Some("ab")),
            &[(None, false), (Some("cd".into()), true)],
        );
        assert_eq!(doc["assigned_to"], "ab");
        assert_eq!(doc["environments"], json!(["DEV"]));
        assert_eq!(doc["shared_with_projects"], json!(["cd"]));
        assert_eq!(doc["shared_with_all_projects"], true);
        assert_eq!(doc["share_permissions"][0]["target"], "*");
        assert_eq!(doc["share_permissions"][1]["read_only"], true);
        assert_eq!(doc["shared_read_only"], false);
        let doc = repo_document(&repo(Some("ab")), &[(Some("cd".into()), true)]);
        assert_eq!(doc["shared_read_only"], true);

        let doc = repo_document(&repo(None), &[]);
        assert!(doc.get("assigned_to").is_none());
        assert_eq!(doc["shared_with_projects"], json!([]));
        assert_eq!(doc["shared_with_all_projects"], false);
        assert_eq!(doc["shared_read_only"], false);
    }

    #[test]
    fn share_query_reads_both_spellings() {
        assert!(!ShareQuery::default().read_only());
        let q: ShareQuery = serde_json::from_value(json!({"readOnly": true})).unwrap();
        assert!(q.read_only());
        let q: ShareQuery = serde_json::from_value(json!({"read_only": true})).unwrap();
        assert!(q.read_only());
        let q: ShareQuery = serde_json::from_value(json!({"readOnly": false})).unwrap();
        assert!(!q.read_only());
    }

    #[test]
    fn attach_moves_only_unassigned_repositories() {
        assert!(attach_refusal("r", None, "ab").is_none());
        assert!(attach_refusal("r", Some("ab"), "ab").is_none());
        let err = attach_refusal("r", Some("cd"), "ab").unwrap();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn shares_need_an_owner_and_another_target() {
        assert!(share_refusal(&repo(None), Some("cd")).is_some());
        assert!(share_refusal(&repo(None), None).is_some());
        assert!(share_refusal(&repo(Some("ab")), Some("ab")).is_some());
        assert!(share_refusal(&repo(Some("ab")), Some("cd")).is_none());
        assert!(share_refusal(&repo(Some("ab")), None).is_none());
    }
}
