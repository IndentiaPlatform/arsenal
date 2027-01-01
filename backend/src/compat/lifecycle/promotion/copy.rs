//! `POST $RB/records/<n>/<v>/copy {"target_repositories":[...]}` (task 4.7,
//! REQ-LIFECYCLE-053).
//!
//! Copies every file of the version into each target repository at its
//! original source path, as plain native artifacts. Unlike a promotion it
//! leaves no record and sets no stage: the version stays where it was.
//! A live file with another checksum at a target path refuses the copy
//! (`409`) before anything is written; the same file is kept.

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::Response,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::apply::{self, Placement, Resolved};
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::bundles::{
    create::CreateQuery,
    model::decode_segment,
    query::{self, VersionRow},
    store,
};
use crate::compat::lifecycle::repo::{bundle_repo_key, BUNDLE_PACKAGE_TYPE};
use crate::error::AppError;

/// The body: snake_case only, so the internal camelCase name is refused.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyRequest {
    pub target_repositories: Vec<String>,
}

/// Parse a copy body: `400` on invalid JSON (unknown fields included) and on
/// an empty list. Keys are trimmed and de-duplicated, first one wins.
pub fn parse_copy(body: &[u8]) -> Result<Vec<String>, ArtifactoryError> {
    let req: CopyRequest = serde_json::from_slice(body).map_err(|e| {
        ArtifactoryError::bad_request(format!("Failed to parse the sent JSON: {e}"))
    })?;
    let mut keys: Vec<String> = Vec::new();
    for k in req.target_repositories.iter().map(|k| k.trim()) {
        if !k.is_empty() && !keys.iter().any(|x| x == k) {
            keys.push(k.to_string());
        }
    }
    if keys.is_empty() {
        return Err(ArtifactoryError::bad_request(
            "target_repositories must not be empty",
        ));
    }
    Ok(keys)
}

/// Check each requested target against what exists (`key` → package type):
/// the first unknown key, then the first bundle repository, is a `400`.
pub fn check_targets(
    keys: &[String],
    known: &std::collections::HashMap<String, String>,
) -> Result<(), ArtifactoryError> {
    for k in keys {
        match known.get(k) {
            None => {
                return Err(ArtifactoryError::bad_request(format!(
                    "Target repository does not exist: {k}"
                )))
            }
            Some(t) if t.eq_ignore_ascii_case(BUNDLE_PACKAGE_TYPE) => {
                return Err(ArtifactoryError::bad_request(format!(
                    "Target repository {k} has an unsupported package type: {t}"
                )))
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// The `404` of an unknown version, naming repository, bundle and version.
pub fn record_not_found(repo_key: &str, name: &str, version: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!(
        "Record not found, repository: {repo_key}, name: {name}, version: {version}"
    ))
}

/// The `200` answer.
pub fn copied_body(v: &VersionRow, targets: &[String]) -> Value {
    json!({
        "source_repository_key": v.repository_key,
        "source_release_bundle_name": v.name,
        "source_release_bundle_version": v.version,
        "target_repositories": targets,
    })
}

/// The package type of each local repository named in `keys`.
async fn package_types(
    db: &StorePool,
    keys: &[String],
) -> Result<std::collections::HashMap<String, String>, AppError> {
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT r.key, COALESCE(c.package_type, r.format::text) FROM repositories r \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = ANY($1) AND r.repo_type::text = 'local'",
    )
    .bind(keys)
    .fetch_all(db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(rows.into_iter().collect())
}

/// Write the artifact rows of the copies in one transaction, re-checking
/// each path. `Err(Some((repo, path)))` is a conflict.
async fn write_rows(
    db: &StorePool,
    uploaded_by: uuid::Uuid,
    files: &[Resolved<'_>],
) -> Result<Option<(String, String)>, AppError> {
    let db_err = |e: arsenal_store::Error| AppError::Database(e.to_string());
    let mut tx = db.begin().await.map_err(db_err)?;
    for r in files {
        let path = r.placement.path();
        let live = apply::live_sha256(&mut *tx, r.repo.id, path).await?;
        if apply::existing(live.as_deref(), &r.placement.file.sha256) == apply::Existing::Conflict {
            return Ok(Some((r.placement.repository_key.clone(), path.to_string())));
        }
        let Some(key) = &r.copy_key else { continue };
        if live.is_some() {
            continue;
        }
        arsenal_store::query(
            "DELETE FROM artifacts WHERE repository_id = $1 AND path = $2 AND is_deleted = true",
        )
        .bind(r.repo.id)
        .bind(path)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        let f = r.placement.file;
        if let Err(e) = store::insert_artifact_row(
            &mut tx,
            r.repo.id,
            path,
            &f.sha256,
            f.sha1.as_deref(),
            f.md5.as_deref(),
            f.size_bytes,
            f.content_type
                .as_deref()
                .unwrap_or("application/octet-stream"),
            key,
            uploaded_by,
        )
        .await
        {
            if matches!(&e, AppError::Database(m) if m.contains("23505") || m.contains("duplicate key"))
            {
                return Ok(Some((r.placement.repository_key.clone(), path.to_string())));
            }
            return Err(e);
        }
    }
    tx.commit().await.map_err(db_err)?;
    Ok(None)
}

async fn do_copy(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    name: &str,
    version: &str,
    project: Option<&str>,
    body: &[u8],
) -> Result<(StatusCode, Value), ArtifactoryError> {
    let targets = parse_copy(body)?;
    let repo_key = bundle_repo_key(project);
    crate::compat::lifecycle::authz::require_bundles(state, user, project, "read").await?;
    let row = query::version(&state.db, &repo_key, name, version)
        .await?
        .ok_or_else(|| record_not_found(&repo_key, name, version))?;
    check_targets(&targets, &package_types(&state.db, &targets).await?)?;
    // A copy places files in every target: `write` on each, before any byte
    // is copied (finding 2 of the wave review).
    crate::compat::lifecycle::authz::require(state, user, &targets, &[], "write").await?;
    let files = apply::bundle_files(&state.db, row.id).await?;
    let mut keys = targets.clone();
    keys.push(row.repository_key.clone());
    let repos = apply::repositories(&state.db, &keys).await?;
    let bundle_repo = repos.get(&row.repository_key).cloned().ok_or_else(|| {
        ArtifactoryError::not_found(format!("Repository '{}' not found", row.repository_key))
    })?;
    let placements: Vec<Placement<'_>> = targets
        .iter()
        .flat_map(|t| {
            files.iter().map(move |f| Placement {
                repository_key: t.clone(),
                file: f,
            })
        })
        .collect();
    let resolved = super::prepare(state, &bundle_repo.storage, placements, &repos).await?;
    if let Some((repo, path)) = write_rows(&state.db, user.user_id, &resolved).await? {
        return Err(ArtifactoryError::new(
            StatusCode::CONFLICT,
            format!(
                "Copy failed: the target '{repo}/{path}' already exists with a different checksum"
            ),
        ));
    }
    Ok((StatusCode::OK, copied_body(&row, &targets)))
}

/// `POST $RB/records/<n>/<v>/copy[?project=]`.
pub async fn copy(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let q = CreateQuery::parse(uri.query());
    let version = decode_segment(&version);
    super::respond(do_copy(&state, &user, &name, &version, q.project.as_deref(), &body).await)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn msg(e: &ArtifactoryError) -> String {
        e.messages.join(" ")
    }

    #[test]
    fn body_is_snake_case_and_not_empty() {
        assert_eq!(
            parse_copy(br#"{"target_repositories":["a"," b ","a",""]}"#).unwrap(),
            vec!["a".to_string(), "b".to_string()]
        );
        let camel = parse_copy(br#"{"targetRepositories":["a"]}"#).unwrap_err();
        assert_eq!(camel.status, StatusCode::BAD_REQUEST);
        assert!(msg(&camel).contains("parse the sent JSON"));
        let empty = parse_copy(br#"{"target_repositories":[]}"#).unwrap_err();
        assert!(msg(&empty).contains("must not be empty"));
        assert!(msg(&parse_copy(b"nope").unwrap_err()).contains("parse the sent JSON"));
    }

    #[test]
    fn targets_must_exist_and_not_hold_bundles() {
        let known: HashMap<String, String> = [
            ("g".to_string(), "generic".to_string()),
            ("rb".to_string(), "releasebundles".to_string()),
        ]
        .into_iter()
        .collect();
        assert!(check_targets(&["g".into()], &known).is_ok());
        assert_eq!(
            msg(&check_targets(&["g".into(), "x".into()], &known).unwrap_err()),
            "Target repository does not exist: x"
        );
        assert!(msg(&check_targets(&["rb".into()], &known).unwrap_err())
            .contains("unsupported package type"));
    }

    #[test]
    fn answers_name_source_and_targets() {
        let e = record_not_found("release-bundles-v2", "n", "9");
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        let m = msg(&e);
        assert!(m.starts_with("Record not found"));
        assert!(m.contains("release-bundles-v2") && m.contains("n") && m.contains("9"));
        let v = VersionRow {
            id: uuid::Uuid::nil(),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: "n".into(),
            version: "1".into(),
            status: "COMPLETED".into(),
            release_status: "PRE_RELEASE".into(),
            current_stage: None,
            draft: false,
            tag: None,
            created_by: "admin".into(),
            created_millis: 0,
        };
        let b = copied_body(&v, &["a".into(), "b".into()]);
        assert_eq!(b["source_repository_key"], "release-bundles-v2");
        assert_eq!(b["source_release_bundle_version"], "1");
        assert_eq!(b["target_repositories"][1], "b");
    }

    /// DB-backed: unknown keys have no package type.
    #[tokio::test]
    async fn package_types_skip_unknown_keys() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let m = package_types(&db, &["no-such-repo-xyz-53".to_string()])
            .await
            .unwrap();
        assert!(m.is_empty());
    }
}
