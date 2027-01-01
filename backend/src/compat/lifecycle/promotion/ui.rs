//! UI promotion helpers under `$RB/internal/` (task 4.5, REQ-LIFECYCLE-043):
//!
//! - `GET promotion/current_env/<n>/<v>` answers the version's stage (`""`
//!   when it was never promoted);
//! - `POST artifact_in_current_stage {"full_path"}` takes a path of the form
//!   `<bundle repo>/<n>/<v>/artifacts/<type>/<path>` (else `400`) and answers
//!   the file's `sha256` and the copies the current stage holds;
//! - `POST latest_released_versions {"release_bundle_names"}` lists the
//!   newest released version of each name (`400` without the list).

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::bundles::{model::decode_segment, query, read::ReadQuery};
use crate::compat::lifecycle::repo::BUNDLE_REPO;
use crate::error::AppError;

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

fn respond(answer: Result<Value, ArtifactoryError>) -> Response {
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

fn not_found(repo_key: &str, name: &str, version: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!(
        "Release bundle {name}/{version} not found in {repo_key}"
    ))
}

/// `<bundle repo>/<n>/<v>/artifacts/<type>/<path>`, split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestPath {
    pub repository_key: String,
    pub name: String,
    pub version: String,
    pub package_type: String,
    pub path: String,
}

/// Is `key` a bundle repository key (`release-bundles-v2` or
/// `<project>-release-bundles-v2`)?
pub fn is_bundle_repo(key: &str) -> bool {
    key == BUNDLE_REPO
        || key
            .strip_suffix(BUNDLE_REPO)
            .is_some_and(|p| p.len() > 1 && p.ends_with('-'))
}

/// Parse a bundle-manifest path; `None` when it is not in that form.
pub fn parse_manifest_path(full: &str) -> Option<ManifestPath> {
    let parts: Vec<&str> = full.trim_matches('/').splitn(6, '/').collect();
    let [repo, name, version, "artifacts", package_type, path] = parts.as_slice() else {
        return None;
    };
    let path = path.trim_matches('/');
    let ok = is_bundle_repo(repo)
        && [name, version, package_type].iter().all(|s| !s.is_empty())
        && !path.is_empty();
    ok.then(|| ManifestPath {
        repository_key: repo.to_string(),
        name: name.to_string(),
        version: version.to_string(),
        package_type: package_type.to_string(),
        path: path.to_string(),
    })
}

/// `GET $RB/internal/promotion/current_env/<n>/<v>[?project=]`.
pub async fn current_env(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let version = decode_segment(&version);
    let answer = async {
        let repo_key = q.repo_key();
        let row = query::version(&state.db, &repo_key, &name, &version)
            .await?
            .ok_or_else(|| not_found(&repo_key, &name, &version))?;
        Ok(json!({
            "current_promotion_environment": row.current_stage.unwrap_or_default()
        }))
    }
    .await;
    respond(answer)
}

#[derive(Debug, Deserialize)]
struct FullPath {
    full_path: Option<String>,
}

/// The sha256 of the version's file `(type, path)`.
async fn file_sha256(
    db: &StorePool,
    bundle_id: Uuid,
    package_type: &str,
    path: &str,
) -> Result<Option<String>, AppError> {
    arsenal_store::query_scalar(
        "SELECT sha256 FROM compat_lc_bundle_artifacts WHERE bundle_id = $1 \
         AND lower(package_type) = lower($2) AND trim(leading '/' from source_path) = $3 \
         ORDER BY position LIMIT 1",
    )
    .bind(bundle_id)
    .bind(package_type)
    .bind(path)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// The `<repo>/<path>` copies of `path` that completed promotions of the
/// version into `stage` placed.
async fn stage_copies(
    db: &StorePool,
    bundle_id: Uuid,
    stage: &str,
    path: &str,
) -> Result<Vec<String>, AppError> {
    arsenal_store::query_scalar(
        "SELECT DISTINCT f.repository_key || '/' || f.path FROM compat_lc_promoted_files f \
         JOIN compat_lc_promotions p ON p.id = f.promotion_id \
         WHERE p.bundle_id = $1 AND p.status = 'COMPLETED' \
           AND lower(p.environment) = lower($2) AND f.path = $3 ORDER BY 1",
    )
    .bind(bundle_id)
    .bind(stage)
    .bind(path)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// `POST $RB/internal/artifact_in_current_stage {"full_path"}`.
pub async fn artifact_in_current_stage(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    body: Bytes,
) -> Response {
    let answer = async {
        let full = serde_json::from_slice::<FullPath>(&body)
            .ok()
            .and_then(|b| b.full_path)
            .unwrap_or_default();
        let m = parse_manifest_path(&full).ok_or_else(|| {
            ArtifactoryError::bad_request(format!(
                "Invalid path '{full}': expected <repository>/<name>/<version>/artifacts/<type>/<path>"
            ))
        })?;
        let row = query::version(&state.db, &m.repository_key, &m.name, &m.version)
            .await?
            .ok_or_else(|| not_found(&m.repository_key, &m.name, &m.version))?;
        let sha256 = file_sha256(&state.db, row.id, &m.package_type, &m.path)
            .await?
            .ok_or_else(|| {
                ArtifactoryError::not_found(format!("Artifact '{full}' not found in the bundle"))
            })?;
        let copies = match row.current_stage.as_deref() {
            Some(stage) => stage_copies(&state.db, row.id, stage, &m.path).await?,
            None => Vec::new(),
        };
        Ok(json!({
            "sha256": sha256,
            "current_stage": row.current_stage.unwrap_or_default(),
            "promoted_repo_paths": copies,
        }))
    }
    .await;
    respond(answer)
}

#[derive(Debug, Deserialize)]
struct Names {
    release_bundle_names: Option<Vec<String>>,
}

/// Parse the body of `latest_released_versions`: `400` without the list.
pub fn parse_names(body: &[u8]) -> Result<Vec<String>, ArtifactoryError> {
    serde_json::from_slice::<Names>(body)
        .ok()
        .and_then(|n| n.release_bundle_names)
        .ok_or_else(|| ArtifactoryError::bad_request("release_bundle_names is required"))
}

/// The newest released version of each name in `repo_key`, as
/// `(name, version)`, in name order.
async fn latest_released(
    db: &StorePool,
    repo_key: &str,
    names: &[String],
) -> Result<Vec<(String, String)>, AppError> {
    arsenal_store::query_as(
        "SELECT DISTINCT ON (name) name, version FROM compat_lc_bundles \
         WHERE repository_key = $1 AND name = ANY($2) AND deleted_at IS NULL \
           AND release_status = 'RELEASED' \
         ORDER BY name, created_millis DESC",
    )
    .bind(repo_key)
    .bind(names)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The `latest_released_versions` answer.
pub fn released_body(repo_key: &str, rows: &[(String, String)]) -> Value {
    let list: Vec<Value> = rows
        .iter()
        .map(|(n, v)| json!({ "bundle_name": n, "bundle_version": v, "repository_key": repo_key }))
        .collect();
    json!({ "total": list.len(), "latest_released_bundle_versions": list })
}

/// `POST $RB/internal/latest_released_versions[?project=]`.
pub async fn latest_released_versions(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    uri: Uri,
    body: Bytes,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let answer = async {
        let names = parse_names(&body)?;
        let repo_key = q.repo_key();
        let rows = latest_released(&state.db, &repo_key, &names).await?;
        Ok(released_body(&repo_key, &rows))
    }
    .await;
    respond(answer)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_repos_are_recognised() {
        assert!(is_bundle_repo("release-bundles-v2"));
        assert!(is_bundle_repo("proj-release-bundles-v2"));
        assert!(!is_bundle_repo("-release-bundles-v2"));
        assert!(!is_bundle_repo("generic-local"));
        assert!(!is_bundle_repo("xrelease-bundles-v2"));
    }

    #[test]
    fn manifest_paths_need_the_artifacts_form() {
        let m = parse_manifest_path("release-bundles-v2/rb/1/artifacts/generic/a/f.txt").unwrap();
        assert_eq!(m.repository_key, "release-bundles-v2");
        assert_eq!(m.name, "rb");
        assert_eq!(m.version, "1");
        assert_eq!(m.package_type, "generic");
        assert_eq!(m.path, "a/f.txt");
        for bad in [
            "src-repo/a/f.txt",
            "release-bundles-v2/rb/1/files/generic/a.txt",
            "release-bundles-v2/rb/1/artifacts/generic/",
            "generic-local/rb/1/artifacts/generic/a.txt",
            "",
        ] {
            assert!(parse_manifest_path(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn names_are_required() {
        assert_eq!(
            parse_names(br#"{"release_bundle_names":["a"]}"#).unwrap(),
            vec!["a".to_string()]
        );
        for bad in [&b"{}"[..], b"nope", br#"{"release_bundle_names":null}"#] {
            assert_eq!(
                parse_names(bad).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn released_body_lists_name_version_and_repo() {
        let b = released_body("release-bundles-v2", &[("a".into(), "2".into())]);
        assert_eq!(b["total"], 1);
        let e = &b["latest_released_bundle_versions"][0];
        assert_eq!(e["bundle_name"], "a");
        assert_eq!(e["bundle_version"], "2");
        assert_eq!(e["repository_key"], "release-bundles-v2");
        assert_eq!(released_body("r", &[])["total"], 0);
    }

    /// DB-backed: the lookups are valid SQL and find nothing for unknowns.
    #[tokio::test]
    async fn ui_queries_run() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        assert!(file_sha256(&db, Uuid::nil(), "generic", "a")
            .await
            .unwrap()
            .is_none());
        assert!(stage_copies(&db, Uuid::nil(), "PROD", "a")
            .await
            .unwrap()
            .is_empty());
        assert!(
            latest_released(&db, "release-bundles-v2", &["no-such-xyz".into()])
                .await
                .unwrap()
                .is_empty()
        );
    }
}
