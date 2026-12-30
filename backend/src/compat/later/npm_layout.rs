//! npm strict layout (REQ-LATER-MISC-018, 048; plan task 3.12).
//!
//! - `POST /artifactory/api/v1/migrations/npm/repositories/<r>/migrate`
//!   starts the strict-layout conversion job of an npm local: `202 {jobId,
//!   packageType:"npm", status}`. An empty repository completes at once;
//!   otherwise the job is `IN_PROGRESS` and a background task completes it. A
//!   second `migrate` answers the existing job.
//! - `POST .../resume` answers `409 {"error":"Cannot resume migration with
//!   status: <S>. Only CANCELED or FAILED migrations can be resumed"}` unless
//!   the job is `CANCELED` or `FAILED`, which it restarts (`202`).
//! - Indexing (hook H15 in `api/handlers/repositories.rs`
//!   `stage_generic_native_finalize`): while a repository's `enforceLayout`
//!   is on (the default), a tarball deployed outside the canonical
//!   `<name>/-/<name>-<version>.tgz` (or the fork's native
//!   `<name>/<version>/<name>-<version>.tgz`) is stored as a plain file and
//!   never becomes a package version, so a reindex does not list it either.
//!
//! The migration API answers in its own `{"error"}` body.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde_json::json;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::models::repository::{Repository, RepositoryFormat};

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/artifactory/api/v1/migrations/npm/repositories/{repo}/migrate",
            post(migrate_handler),
        )
        .route(
            "/artifactory/api/v1/migrations/npm/repositories/{repo}/resume",
            post(resume_handler),
        )
}

pub const COMPLETED: &str = "COMPLETED";
pub const IN_PROGRESS: &str = "IN_PROGRESS";

/// Whether a job in `status` may be resumed.
pub fn resumable(status: &str) -> bool {
    matches!(status, "CANCELED" | "FAILED")
}

pub fn resume_refusal(status: &str) -> String {
    format!(
        "Cannot resume migration with status: {status}. Only CANCELED or FAILED migrations can be resumed"
    )
}

/// The status a fresh job starts in: an empty repository has nothing to move.
pub fn initial_status(has_content: bool) -> &'static str {
    if has_content {
        IN_PROGRESS
    } else {
        COMPLETED
    }
}

/// The last path segment of an npm package name (`@s/n` -> `n`).
fn base_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// Whether `file` is `<base>-<version>.tgz` for a non-empty version
/// (`Some(version)` must match exactly when given).
fn tarball_named(file: &str, base: &str, version: Option<&str>) -> bool {
    let Some(v) = file
        .strip_suffix(".tgz")
        .and_then(|f| f.strip_prefix(base))
        .and_then(|f| f.strip_prefix('-'))
    else {
        return false;
    };
    !v.is_empty() && version.is_none_or(|want| want == v)
}

/// Whether `name` is a package name in path form: `n` or `@s/n`.
fn package_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    match parts.as_slice() {
        [n] => !n.is_empty() && !n.starts_with('@'),
        [s, n] => s.len() > 1 && s.starts_with('@') && !n.is_empty(),
        _ => false,
    }
}

/// Whether `path` is a canonical npm tarball location: `<name>/-/<base>-<v>.tgz`
/// or the native publish layout `<name>/<v>/<base>-<v>.tgz`.
pub fn canonical_tarball_path(path: &str) -> bool {
    let path = path.trim_start_matches('/');
    if let Some((name, file)) = path.rsplit_once("/-/") {
        return package_name(name)
            && !file.contains('/')
            && tarball_named(file, base_name(name), None);
    }
    let Some((dir, file)) = path.rsplit_once('/') else {
        return false;
    };
    let Some((name, version)) = dir.rsplit_once('/') else {
        return false;
    };
    package_name(name) && tarball_named(file, base_name(name), Some(version))
}

/// Whether the configured `enforceLayout` (absent: on) keeps `path` out of
/// the index.
pub fn layout_excludes(enforce_layout: Option<bool>, path: &str) -> bool {
    enforce_layout.unwrap_or(true) && path.ends_with(".tgz") && !canonical_tarball_path(path)
}

/// Hook H13: whether a generic upload of `path` into `repo` must stay a plain
/// file instead of an npm package version.
pub async fn skips_native_index(state: &SharedState, repo: &Repository, path: &str) -> bool {
    if repo.format != RepositoryFormat::Npm || canonical_tarball_path(path) {
        return false;
    }
    let enforce: Option<bool> = arsenal_store::query_scalar(
        "SELECT (config->>'enforceLayout')::boolean FROM compat_repo_config WHERE repository_id = $1",
    )
    .bind(repo.id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
    .flatten();
    layout_excludes(enforce, path)
}

fn error(status: StatusCode, message: String) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn job_body(job_id: &str, status: &str) -> Response {
    (
        StatusCode::ACCEPTED,
        Json(json!({ "jobId": job_id, "packageType": "npm", "status": status })),
    )
        .into_response()
}

/// The npm local `key`, or the error answer.
async fn npm_local(state: &SharedState, key: &str) -> Result<Uuid, Response> {
    let row: Option<(Uuid, String, String)> = arsenal_store::query_as(
        "SELECT id, format::text, repo_type::text FROM repositories \
         WHERE key = $1 AND key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    match row {
        None => Err(error(
            StatusCode::NOT_FOUND,
            format!("Repository {key} not found"),
        )),
        Some((id, format, class)) if format == "npm" && class == "local" => Ok(id),
        Some(_) => Err(error(
            StatusCode::BAD_REQUEST,
            format!("Repository {key} is not an npm local repository"),
        )),
    }
}

async fn current_job(state: &SharedState, id: Uuid) -> Result<Option<(String, String)>, Response> {
    arsenal_store::query_as(
        "SELECT job_id, status FROM compat_lt_npm_migrations WHERE repository_id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

/// Run the job of repository `id` to completion in the background. The
/// conversion itself has nothing to move: tarballs outside the layout were
/// never indexed, and canonical ones already are.
fn complete_later(state: &SharedState, id: Uuid) {
    let db = state.db.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let _ = arsenal_store::query(
            "UPDATE compat_lt_npm_migrations SET status = $2, updated_at = now() \
             WHERE repository_id = $1 AND status = $3",
        )
        .bind(id)
        .bind(COMPLETED)
        .bind(IN_PROGRESS)
        .execute(&db)
        .await;
    });
}

async fn start(state: &SharedState, id: Uuid, job_id: &str) -> Result<&'static str, Response> {
    let has_content: bool = arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM artifacts WHERE repository_id = $1 AND is_deleted = false)",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let status = initial_status(has_content);
    arsenal_store::query(
        "INSERT INTO compat_lt_npm_migrations (repository_id, job_id, status) VALUES ($1, $2, $3) \
         ON CONFLICT (repository_id) DO UPDATE SET job_id = $2, status = $3, updated_at = now()",
    )
    .bind(id)
    .bind(job_id)
    .bind(status)
    .execute(&state.db)
    .await
    .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if status == IN_PROGRESS {
        complete_later(state, id);
    }
    Ok(status)
}

async fn migrate_handler(
    State(state): State<SharedState>,
    _admin: CompatAdmin,
    Path(key): Path<String>,
) -> Response {
    let id = match npm_local(&state, &key).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match current_job(&state, id).await {
        Err(r) => r,
        Ok(Some((job_id, status))) if !resumable(&status) => job_body(&job_id, &status),
        Ok(_) => {
            let job_id = Uuid::new_v4().to_string();
            match start(&state, id, &job_id).await {
                Ok(status) => job_body(&job_id, status),
                Err(r) => r,
            }
        }
    }
}

async fn resume_handler(
    State(state): State<SharedState>,
    _admin: CompatAdmin,
    Path(key): Path<String>,
) -> Response {
    let id = match npm_local(&state, &key).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match current_job(&state, id).await {
        Err(r) => r,
        // No strict-layout job: the migration-jobs API's answer (REQ-AF-STORAGE-025),
        // whose `:ptype` route this static `npm` one shadows.
        Ok(None) => crate::compat::storage_ext::migrations::resume_refusal(&state, "npm", &key)
            .await
            .into_response(),
        Ok(Some((_, status))) if !resumable(&status) => {
            error(StatusCode::CONFLICT, resume_refusal(&status))
        }
        Ok(Some((job_id, _))) => match start(&state, id, &job_id).await {
            Ok(status) => job_body(&job_id, status),
            Err(r) => r,
        },
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_paths() {
        assert!(canonical_tarball_path("pkg/-/pkg-1.0.0.tgz"));
        assert!(canonical_tarball_path("/pkg/-/pkg-1.0.0-rc.1.tgz"));
        assert!(canonical_tarball_path("@s/pkg/-/pkg-2.0.0.tgz"));
        assert!(canonical_tarball_path("pkg/1.0.0/pkg-1.0.0.tgz"));
        assert!(canonical_tarball_path("@s/pkg/1.0.0/pkg-1.0.0.tgz"));
        assert!(!canonical_tarball_path("odd/place/lmlayz.tgz"));
        assert!(!canonical_tarball_path("pkg/-/other-1.0.0.tgz"));
        assert!(!canonical_tarball_path("pkg/-/pkg-.tgz"));
        assert!(!canonical_tarball_path("a/b/-/b-1.0.0.tgz"));
        assert!(!canonical_tarball_path("pkg/1.0.0/pkg-1.0.1.tgz"));
        assert!(!canonical_tarball_path("pkg.tgz"));
        assert!(!canonical_tarball_path("pkg/-/sub/pkg-1.0.0.tgz"));
    }

    #[test]
    fn enforce_layout_defaults_on() {
        assert!(layout_excludes(None, "odd/place/x.tgz"));
        assert!(layout_excludes(Some(true), "odd/place/x.tgz"));
        assert!(!layout_excludes(Some(false), "odd/place/x.tgz"));
        assert!(!layout_excludes(None, "pkg/-/pkg-1.0.0.tgz"));
        assert!(!layout_excludes(None, "pkg/README.md"));
    }

    #[test]
    fn job_states() {
        assert_eq!(initial_status(false), COMPLETED);
        assert_eq!(initial_status(true), IN_PROGRESS);
        assert!(resumable("CANCELED") && resumable("FAILED"));
        assert!(!resumable(COMPLETED) && !resumable(IN_PROGRESS) && !resumable("ACCEPTED"));
        assert_eq!(
            resume_refusal("COMPLETED"),
            "Cannot resume migration with status: COMPLETED. Only CANCELED or FAILED migrations can be resumed"
        );
    }
}
