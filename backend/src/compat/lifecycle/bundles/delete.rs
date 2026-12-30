//! Release bundle version delete, trash list and restore (tasks 3.8 and 5.1;
//! REQ-LIFECYCLE-021, 037, 041).
//!
//! `DELETE records/<n>/<v>[?project=&async=]` answers `204` once the version
//! is soft-deleted ([`store::delete_version`]): it then answers `404`
//! everywhere, its promotions, the files they placed and its evidence are
//! gone. `GET records/deleted[?project=&limit=]` lists the trash with
//! `deleted_by`/`deleted_at`; `POST records/<n>/<v>/restore` answers `201`
//! and brings the version back `COMPLETED`/`PRE_RELEASE` without a stage,
//! its bundle-repository rows rebuilt and signed again.

use axum::{
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};

use super::create::{self, CreateQuery};
use super::drafts::{head, live_version, owner, respond, stored_entries, Answer};
use super::model::decode_segment;
use super::query::{self, VersionRow};
use super::store::{self, DeletedRow, Restored};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::authz;
use crate::compat::lifecycle::repo;

/// Default and upper bound of `records/deleted?limit=`.
const DEFAULT_LIMIT: i64 = 1000;

/// `?limit=` of the trash list: a positive number capped at
/// [`DEFAULT_LIMIT`], else the default.
pub fn parse_limit(query: Option<&str>) -> i64 {
    query
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.strip_prefix("limit="))
        .filter_map(|v| v.parse::<i64>().ok())
        .find(|n| *n > 0)
        .map_or(DEFAULT_LIMIT, |n| n.min(DEFAULT_LIMIT))
}

/// The `records/deleted` answer.
pub fn deleted_body(rows: &[DeletedRow]) -> Value {
    let bundles: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "repository_key": r.repository_key,
                "project_key": r.project_key.as_deref().unwrap_or("default"),
                "release_bundle_name": r.name,
                "release_bundle_version": r.version,
                "created": create::iso(r.created_millis),
                "deleted_by": r.deleted_by,
                "deleted_at": create::iso(r.deleted_millis),
            })
        })
        .collect();
    json!({ "release_bundles": bundles, "total": rows.len() })
}

/// The `201` answer of a restore.
pub fn restored_body(row: &VersionRow) -> Value {
    json!({
        "repository_key": row.repository_key,
        "release_bundle_name": row.name,
        "release_bundle_version": row.version,
        "status": "COMPLETED",
        "release_status": "PRE_RELEASE",
    })
}

fn repo_key(uri: &Uri) -> (String, Option<String>) {
    let project = CreateQuery::parse(uri.query()).project;
    (repo::bundle_repo_key(project.as_deref()), project)
}

async fn do_delete(
    state: &SharedState,
    user: &AuthExtension,
    name: &str,
    version: &str,
    uri: &Uri,
) -> Result<(), ArtifactoryError> {
    let (repo_key, project) = repo_key(uri);
    authz::require_bundles(state, user, project.as_deref(), "delete").await?;
    let row = live_version(state, &repo_key, name, version).await?;
    // Deleting a version also removes the files its promotions placed.
    let placed = authz::promoted_repo_ids(state, row.id, None).await?;
    authz::require(state, user, &[], &placed, "delete").await?;
    let manifest = create::manifest_path(&row.name, &row.version);
    if store::delete_version(&state.db, row.id, &manifest, &user.username).await? {
        Ok(())
    } else {
        Err(ArtifactoryError::not_found(format!(
            "Release bundle {name}/{version} not found in {repo_key}"
        )))
    }
}

async fn do_restore(
    state: &SharedState,
    user: &AuthExtension,
    name: &str,
    version: &str,
    uri: &Uri,
) -> Answer {
    let (repo_key, project) = repo_key(uri);
    authz::require_bundles(state, user, project.as_deref(), "write").await?;
    let not_found = || {
        ArtifactoryError::not_found(format!(
            "Deleted release bundle {name}/{version} not found in {repo_key}"
        ))
    };
    let conflict = || {
        ArtifactoryError::new(
            StatusCode::CONFLICT,
            format!("Release bundle {name}/{version} already exists in {repo_key}"),
        )
    };
    if query::version(&state.db, &repo_key, name, version)
        .await?
        .is_some()
    {
        return Err(conflict());
    }
    let row = query::deleted_version(&state.db, &repo_key, name, version)
        .await?
        .ok_or_else(not_found)?;
    let entries = stored_entries(state, &row).await?;
    let source_type = store::source_type(&state.db, row.id).await?;
    let bundle_repo = repo::ensure_bundle_repo(state, project.as_deref()).await?;
    let manifest =
        create::signed_manifest(state, &bundle_repo, &head(&row, &source_type), &entries).await?;
    match store::restore_version(&state.db, owner(&row, bundle_repo.id, user), &manifest).await? {
        Restored::Done => Ok((StatusCode::CREATED, restored_body(&row))),
        Restored::Gone => Err(not_found()),
        Restored::Conflict => Err(conflict()),
    }
}

/// `DELETE records/<n>/<v>[?project=&async=]`: `204`.
pub async fn delete(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    match do_delete(&state, &user, &name, &decode_segment(&version), &uri).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET records/deleted[?project=&limit=]`.
pub async fn deleted(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    uri: Uri,
) -> Response {
    let (repo_key, project) = repo_key(&uri);
    if let Err(e) = authz::require_bundles(&state, &user, project.as_deref(), "read").await {
        return e.into_response();
    }
    match store::deleted_versions(&state.db, &repo_key, parse_limit(uri.query())).await {
        Ok(rows) => axum::Json(deleted_body(&rows)).into_response(),
        Err(e) => ArtifactoryError::from(e).into_response(),
    }
}

/// `POST records/<n>/<v>/restore[?project=]`: `201`.
pub async fn restore(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    respond(do_restore(&state, &user, &name, &decode_segment(&version), &uri).await)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn limit_defaults_and_caps() {
        assert_eq!(parse_limit(None), DEFAULT_LIMIT);
        assert_eq!(parse_limit(Some("limit=5")), 5);
        assert_eq!(parse_limit(Some("project=p&limit=20000")), DEFAULT_LIMIT);
        assert_eq!(parse_limit(Some("limit=0")), DEFAULT_LIMIT);
        assert_eq!(parse_limit(Some("limit=x")), DEFAULT_LIMIT);
    }

    #[test]
    fn deleted_and_restored_bodies() {
        let rows = [DeletedRow {
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: "rb".into(),
            version: "1".into(),
            created_millis: 0,
            deleted_by: "admin".into(),
            deleted_millis: 1_000,
        }];
        let b = deleted_body(&rows);
        let first = &b["release_bundles"][0];
        assert_eq!(first["release_bundle_name"], "rb");
        assert_eq!(first["deleted_by"], "admin");
        assert!(first["deleted_at"].as_str().unwrap().starts_with("1970-"));
        assert_eq!(first["project_key"], "default");
        assert_eq!(b["total"], 1);

        let row = VersionRow {
            id: Uuid::nil(),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: "rb".into(),
            version: "1".into(),
            status: "COMPLETED".into(),
            release_status: "PRE_RELEASE".into(),
            current_stage: None,
            draft: false,
            tag: None,
            created_by: "admin".into(),
            created_millis: 0,
        };
        let r = restored_body(&row);
        assert_eq!(r["status"], "COMPLETED");
        assert_eq!(r["release_bundle_version"], "1");
    }
}
