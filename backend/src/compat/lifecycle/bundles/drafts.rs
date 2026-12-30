//! Draft release bundle versions (task 3.6; REQ-LIFECYCLE-013, 042).
//!
//! - `POST $RB` with `draft: true` creates a mutable version (`status:
//!   DRAFT`, `draft: true`) whose files are copied as usual but which is not
//!   signed yet.
//! - `PATCH $RB` with `add_sources[]` (the shape of `sources[]`) adds files
//!   and answers `200` with `added_artifacts_count`. Without `add_sources` it
//!   is `400`; on a version that is not a draft `403`.
//! - `POST $RB/<n>/<v>/finalize` signs the version (the manifest and its
//!   creation evidence, as at a normal create) and makes it `COMPLETED`.
//! - `GET $RB/internal/draft_manifest/<n>/<v>` answers the unsigned manifest
//!   of a draft in camelCase, and `404` for any other version.
//!
//! `?project=<key>` selects the project's bundle repository throughout.

use axum::{
    body::Bytes,
    extract::{FromRequestParts, Path, Request, State},
    http::{Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

use super::create::{self, CreateQuery, ManifestEntry, ManifestHead};
use super::model;
use super::query::{self, VersionRow};
use super::sign;
use super::store::{self, DraftChange, Owner};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::authz;
use crate::compat::lifecycle::repo;

pub(super) type Answer = Result<(StatusCode, Value), ArtifactoryError>;

pub(super) fn respond(answer: Answer) -> Response {
    match answer {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

fn not_a_draft_update(name: &str, version: &str) -> ArtifactoryError {
    ArtifactoryError::forbidden(format!(
        "Release bundle {name}/{version}: only draft release bundle versions can be updated"
    ))
}

/// The live version `(repo_key, name, version)`, else `404`.
pub(super) async fn live_version(
    state: &SharedState,
    repo_key: &str,
    name: &str,
    version: &str,
) -> Result<VersionRow, ArtifactoryError> {
    query::version(&state.db, repo_key, name, version)
        .await?
        .ok_or_else(|| {
            ArtifactoryError::not_found(format!(
                "Release bundle {name}/{version} not found in {repo_key}"
            ))
        })
}

/// The manifest entries of a stored version, in creation order.
pub(super) async fn stored_entries(
    state: &SharedState,
    row: &VersionRow,
) -> Result<Vec<ManifestEntry>, ArtifactoryError> {
    Ok(query::files(&state.db, row.id)
        .await?
        .iter()
        .map(|f| ManifestEntry::from_row(&row.name, &row.version, f))
        .collect())
}

/// The manifest head of a stored version (its creator and creation time).
pub(super) fn head<'a>(row: &'a VersionRow, source_type: &'a str) -> ManifestHead<'a> {
    ManifestHead {
        repository_key: &row.repository_key,
        name: &row.name,
        version: &row.version,
        source_type,
        created_by: &row.created_by,
        created_millis: row.created_millis,
    }
}

pub(super) fn owner<'a>(
    row: &'a VersionRow,
    repository_id: uuid::Uuid,
    user: &AuthExtension,
) -> Owner<'a> {
    Owner {
        bundle_id: row.id,
        repository_id,
        repository_key: &row.repository_key,
        created_by: &row.created_by,
        created_by_id: user.user_id,
    }
}

/// The `200` answer of a `PATCH`.
pub fn updated_body(row: &VersionRow, added: usize) -> Value {
    json!({
        "repository_key": row.repository_key,
        "release_bundle_name": row.name,
        "release_bundle_version": row.version,
        "draft": true,
        "status": row.status,
        "added_artifacts_count": added,
    })
}

/// The `200` answer of a finalize.
pub fn finalized_body(row: &VersionRow) -> Value {
    json!({
        "repository_key": row.repository_key,
        "release_bundle_name": row.name,
        "release_bundle_version": row.version,
        "status": "COMPLETED",
        "draft": false,
        "created": create::iso(row.created_millis),
        "created_millis": row.created_millis,
    })
}

/// The camelCase draft manifest of the UI.
pub fn draft_manifest_body(row: &VersionRow, entries: &[ManifestEntry], statement: Value) -> Value {
    let artifacts: Vec<Value> = entries
        .iter()
        .map(|e| {
            json!({
                "path": e.bundle_path,
                "sourceRepoPath": format!("{}/{}", e.repository_key, e.path),
                "sha256": e.sha256,
                "size": e.size,
                "packageType": e.package_type,
            })
        })
        .collect();
    json!({
        "repositoryKey": row.repository_key,
        "releaseBundleName": row.name,
        "releaseBundleVersion": row.version,
        "projectKey": row.project_key.as_deref().unwrap_or("default"),
        "draft": true,
        "createdBy": row.created_by,
        "created": create::iso(row.created_millis),
        "createdMillis": row.created_millis,
        "statement": statement,
        "artifacts": artifacts,
    })
}

async fn do_update(state: &SharedState, user: &AuthExtension, uri: &Uri, body: &[u8]) -> Answer {
    let add = model::parse_update(body)?;
    let q = CreateQuery::parse(uri.query());
    let repo_key = repo::bundle_repo_key(q.project.as_deref());
    authz::require_bundles(state, user, q.project.as_deref(), "write").await?;
    let row = live_version(state, &repo_key, &add.name, &add.version).await?;
    if !row.draft {
        return Err(not_a_draft_update(&row.name, &row.version));
    }
    let resolved = super::sources::resolve_paths(state, user, &add).await?;
    let sources = create::resolve(state, user, &resolved.paths).await?;
    let bundle_repo = repo::ensure_bundle_repo(state, q.project.as_deref()).await?;
    let files = create::copy_files(state, &bundle_repo, &add, &resolved, sources).await?;
    match store::add_files(&state.db, owner(&row, bundle_repo.id, user), &files).await? {
        (DraftChange::Done, added) => Ok((StatusCode::OK, updated_body(&row, added))),
        (DraftChange::NotDraft, _) => Err(not_a_draft_update(&row.name, &row.version)),
    }
}

async fn do_finalize(
    state: &SharedState,
    user: &AuthExtension,
    name: &str,
    version: &str,
    uri: &Uri,
) -> Answer {
    let q = CreateQuery::parse(uri.query());
    let repo_key = repo::bundle_repo_key(q.project.as_deref());
    authz::require_bundles(state, user, q.project.as_deref(), "write").await?;
    let row = live_version(state, &repo_key, name, version).await?;
    let not_draft = || {
        ArtifactoryError::bad_request(format!(
            "Release bundle {name}/{version} is not a draft and cannot be finalized"
        ))
    };
    if !row.draft {
        return Err(not_draft());
    }
    let entries = stored_entries(state, &row).await?;
    let source_type = store::source_type(&state.db, row.id).await?;
    let bundle_repo = repo::ensure_bundle_repo(state, q.project.as_deref()).await?;
    let manifest =
        create::signed_manifest(state, &bundle_repo, &head(&row, &source_type), &entries).await?;
    match store::finalize(&state.db, owner(&row, bundle_repo.id, user), &manifest).await? {
        DraftChange::Done => Ok((StatusCode::OK, finalized_body(&row))),
        DraftChange::NotDraft => Err(not_draft()),
    }
}

async fn do_draft_manifest(
    state: &SharedState,
    user: &AuthExtension,
    name: &str,
    version: &str,
    uri: &Uri,
) -> Answer {
    let q = CreateQuery::parse(uri.query());
    let repo_key = repo::bundle_repo_key(q.project.as_deref());
    authz::require_bundles(state, user, q.project.as_deref(), "read").await?;
    let row = live_version(state, &repo_key, name, version).await?;
    if !row.draft {
        return Err(ArtifactoryError::not_found(format!(
            "Release bundle {name}/{version} is not a draft"
        )));
    }
    let entries = stored_entries(state, &row).await?;
    let source_type = store::source_type(&state.db, row.id).await?;
    let document = create::manifest_document(&head(&row, &source_type), &entries);
    let statement = sign::statement(&entries, &document);
    Ok((
        StatusCode::OK,
        draft_manifest_body(&row, &entries, statement),
    ))
}

/// `PATCH $RB[?project=]`: add sources to a draft version.
pub async fn update(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    uri: Uri,
    body: Bytes,
) -> Response {
    respond(do_update(&state, &user, &uri, &body).await)
}

/// `(name, version)` of a `POST $RB/<n>/<v>/finalize` path, under either
/// prefix; `None` for anything else.
pub fn finalize_target(method: &Method, path: &str) -> Option<(String, String)> {
    if method != Method::POST {
        return None;
    }
    let tail = super::PREFIXES
        .iter()
        .find_map(|p| path.strip_prefix(p)?.strip_prefix('/'))?;
    match tail.split('/').collect::<Vec<_>>()[..] {
        [name, version, "finalize"] if !name.is_empty() && !version.is_empty() => {
            Some((name.to_string(), model::decode_segment(version)))
        }
        _ => None,
    }
}

/// `{prefix}/*rest`: `POST <n>/<v>/finalize[?project=]` finalizes a draft
/// (a `:name` route cannot sit beside the catch-all); every other path
/// below the bundle API answers `501`.
pub async fn rest(State(state): State<SharedState>, req: Request) -> Response {
    let (mut parts, _) = req.into_parts();
    let Some((name, version)) = finalize_target(&parts.method, parts.uri.path()) else {
        return crate::compat::lifecycle::not_implemented(parts.uri).await;
    };
    let user = match CompatUser::from_request_parts(&mut parts, &state).await {
        Ok(CompatUser(user)) => user,
        Err(e) => return e.into_response(),
    };
    respond(do_finalize(&state, &user, &name, &version, &parts.uri).await)
}

/// `GET $RB/internal/draft_manifest/<n>/<v>[?project=]`.
pub async fn draft_manifest(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let version = model::decode_segment(&version);
    respond(do_draft_manifest(&state, &user, &name, &version, &uri).await)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn row(draft: bool) -> VersionRow {
        VersionRow {
            id: Uuid::nil(),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: "rb".into(),
            version: "1".into(),
            status: if draft { "DRAFT" } else { "COMPLETED" }.into(),
            release_status: "PRE_RELEASE".into(),
            current_stage: None,
            draft,
            tag: None,
            created_by: "admin".into(),
            created_millis: 1_700_000_000_123,
        }
    }

    fn entry() -> ManifestEntry {
        ManifestEntry {
            repository_key: "src".into(),
            path: "a/f.txt".into(),
            sha256: "ab".into(),
            size: 2,
            package_type: "generic".into(),
            bundle_path: "rb/1/artifacts/generic/a/f.txt".into(),
        }
    }

    #[test]
    fn update_and_finalize_bodies() {
        let u = updated_body(&row(true), 3);
        assert_eq!(u["added_artifacts_count"], 3);
        assert_eq!(u["draft"], true);
        assert_eq!(u["status"], "DRAFT");
        let f = finalized_body(&row(true));
        assert_eq!(f["status"], "COMPLETED");
        assert_eq!(f["draft"], false);
        assert_eq!(f["created"], "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn draft_manifest_is_camel_case() {
        let entries = [entry()];
        let draft = row(true);
        let doc = create::manifest_document(&head(&draft, "artifacts"), &entries);
        let body = draft_manifest_body(&draft, &entries, sign::statement(&entries, &doc));
        assert_eq!(body["draft"], true);
        assert_eq!(body["createdBy"], "admin");
        assert_eq!(body["createdMillis"], 1_700_000_000_123_i64);
        assert_eq!(body["created"], "2023-11-14T22:13:20.123Z");
        assert_eq!(body["projectKey"], "default");
        assert_eq!(body["artifacts"][0]["sourceRepoPath"], "src/a/f.txt");
        assert_eq!(body["artifacts"][0]["packageType"], "generic");
        assert_eq!(body["statement"]["predicateType"], sign::PREDICATE_TYPE);
        assert_eq!(body["statement"]["subject"][0]["uri"], "src/a/f.txt");
        assert_eq!(body["statement"]["predicate"]["source_type"], "artifacts");
    }

    #[test]
    fn finalize_paths_under_both_prefixes() {
        let post = Method::POST;
        for prefix in super::super::PREFIXES {
            assert_eq!(
                finalize_target(&post, &format!("{prefix}/rb/2.0.0%2Bb/finalize")),
                Some(("rb".into(), "2.0.0+b".into()))
            );
        }
        let p = "/artifactory/api/v2/release_bundle";
        assert_eq!(
            finalize_target(&Method::GET, &format!("{p}/rb/1/finalize")),
            None
        );
        for other in ["rb/finalize", "rb/1/x", "rb//finalize", "a/rb/1/finalize"] {
            assert_eq!(
                finalize_target(&post, &format!("{p}/{other}")),
                None,
                "{other}"
            );
        }
        assert_eq!(finalize_target(&post, "/other/rb/1/finalize"), None);
    }

    #[test]
    fn updating_a_completed_version_is_forbidden() {
        let e = not_a_draft_update("rb", "1");
        assert_eq!(e.status, StatusCode::FORBIDDEN);
    }
}
