//! The trash can (plan 3.8, REQ-AF-STORAGE-014), mapped onto the fork's soft
//! delete: a deleted file keeps its `artifacts` row (`is_deleted = true`,
//! `deleted_at` stamped by trigger), which is what the pseudo-repository
//! `auto-trashcan/<repo>/<path>` shows. At delete time the file's properties
//! move to `compat_trash_properties` together with the `trash.*` keys
//! ([`on_delete`]); `POST api/trash/restore` puts the row and its properties
//! back, `DELETE api/trash/clean` purges the row.

use std::collections::BTreeMap;

use axum::{
    extract::{OriginalUri, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, post},
    Json, Router,
};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

use super::super::auth::CompatUser;
use super::super::content::deploy::Item;
use super::super::error::ArtifactoryError;
use super::super::storage::{self, Target};
use super::super::system_repos::TRASH_REPO;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

const RESTORE_PREFIX: &str = "/artifactory/api/trash/restore/";
const CLEAN_PREFIX: &str = "/artifactory/api/trash/clean/";

/// Prefix of the keys the trash adds; dropped again on restore.
pub const TRASH_KEY_PREFIX: &str = "trash.";

/// The trash routes, mounted next to the storage API.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/artifactory/api/trash/restore/{*rest}",
            post(handle_restore),
        )
        .route("/artifactory/api/trash/clean/{*rest}", delete(handle_clean))
}

/// `<repo>/<path>` split into the decoded key and the path without leading
/// or trailing slashes; `None` without a file path.
pub fn split(raw: &str) -> Option<(String, String)> {
    storage::split_target(raw).filter(|(k, p)| !k.is_empty() && !p.is_empty())
}

/// The `trash.*` properties of a file of repository `repo` (of type
/// `repo_type`) deleted by `user` at `millis`.
pub fn trash_properties(
    repo: &str,
    repo_type: &str,
    path: &str,
    user: &str,
    millis: i64,
) -> Vec<(String, String)> {
    [
        ("deletedBy", user.to_string()),
        ("originalPath", path.to_string()),
        ("originalRepository", repo.to_string()),
        ("originalRepositoryType", repo_type.to_string()),
        ("time", millis.to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (format!("{TRASH_KEY_PREFIX}{k}"), v))
    .collect()
}

/// Whether the restore target `to` (`<repo>/<path>`, leading slash allowed)
/// is the item's own place. An absent or empty `to` restores in place.
pub fn restores_in_place(to: Option<&str>, repo: &str, path: &str) -> bool {
    match to.map(|t| t.trim_matches('/')).filter(|t| !t.is_empty()) {
        None => true,
        Some(t) => split(t).is_some_and(|(k, p)| k == repo && p == path),
    }
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    storage::db_err(e)
}

/// The trashed row of `path` in repository `repo_id`.
async fn trashed_id(state: &SharedState, repo_id: Uuid, path: &str) -> ApiResult<Option<Uuid>> {
    arsenal_store::query_scalar(
        "SELECT id FROM artifacts WHERE repository_id = $1 AND path = $2 AND is_deleted = true",
    )
    .bind(repo_id)
    .bind(path)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)
}

/// After a successful compat delete of `path` in local repository `key`:
/// moves its properties into the trash and adds the `trash.*` keys.
/// Best-effort: the delete itself is already done.
pub async fn on_delete(
    state: &SharedState,
    key: &str,
    repo_type: &str,
    path: &str,
    user: Option<&AuthExtension>,
) {
    if let Err(e) = move_to_trash(state, key, repo_type, path, user).await {
        tracing::warn!(error = %e, key, path, "Trash properties could not be recorded");
    }
}

async fn move_to_trash(
    state: &SharedState,
    key: &str,
    repo_type: &str,
    path: &str,
    user: Option<&AuthExtension>,
) -> Result<(), arsenal_store::Error> {
    let path = path.trim_matches('/');
    let row: Option<(Uuid, Uuid)> = arsenal_store::query_as(
        "SELECT a.id, a.repository_id FROM artifacts a JOIN repositories r \
         ON r.id = a.repository_id WHERE r.key = $1 AND a.path = $2 AND a.is_deleted = true",
    )
    .bind(key)
    .bind(path)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, repo_id)) = row else {
        return Ok(());
    };
    let who = user.map_or("anonymous", |u| u.username.as_str());
    let millis = chrono::Utc::now().timestamp_millis();
    let mut tx = state.db.begin().await?;
    arsenal_store::query("DELETE FROM compat_trash_properties WHERE artifact_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    arsenal_store::query(
        "INSERT INTO compat_trash_properties (artifact_id, key, value) \
         SELECT $1, key, value FROM compat_properties \
         WHERE repository_id = $2 AND path = $3 AND NOT starts_with(key, $4) \
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(repo_id)
    .bind(path)
    .bind(TRASH_KEY_PREFIX)
    .execute(&mut *tx)
    .await?;
    arsenal_store::query("DELETE FROM compat_properties WHERE repository_id = $1 AND path = $2")
        .bind(repo_id)
        .bind(path)
        .execute(&mut *tx)
        .await?;
    for (k, v) in trash_properties(key, repo_type, path, who, millis) {
        arsenal_store::query(
            "INSERT INTO compat_trash_properties (artifact_id, key, value) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(k)
        .bind(v)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// The trashed item of `path`, as the storage API renders it: its path is
/// `<repo>/<path>` inside `auto-trashcan`.
async fn trashed_item(state: &SharedState, id: Uuid, shown: &str) -> ApiResult<Item> {
    type Row = (
        i64,
        Option<String>,
        Option<String>,
        String,
        String,
        chrono::DateTime<chrono::Utc>,
        Option<String>,
    );
    let (size, sha1, md5, sha256, mime_type, created, created_by): Row = arsenal_store::query_as(
        "SELECT a.size_bytes, a.checksum_sha1::text, a.checksum_md5::text, \
                a.checksum_sha256::text, a.content_type, \
                COALESCE(a.deleted_at, a.updated_at), u.username \
         FROM artifacts a LEFT JOIN users u ON u.id = a.uploaded_by WHERE a.id = $1",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(db_err)?;
    Ok(Item {
        path: shown.to_string(),
        size,
        sha1,
        md5,
        sha256,
        mime_type,
        created,
        created_by,
    })
}

async fn trashed_properties(
    state: &SharedState,
    id: Uuid,
) -> ApiResult<BTreeMap<String, Vec<String>>> {
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT key, value FROM compat_trash_properties WHERE artifact_id = $1 \
         ORDER BY key, created_at, value",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (k, v) in rows {
        out.entry(k).or_default().push(v);
    }
    Ok(out)
}

/// The original repository (read-checked) and the trashed row of
/// `auto-trashcan/<path>`, where `path` is `<repo>/<file path>`.
async fn locate(
    state: &SharedState,
    user: &AuthExtension,
    path: &str,
) -> ApiResult<(Target, String, Uuid)> {
    let missing = || storage::missing(TRASH_REPO, path);
    // The trash can is the native admin trash (`/api/v1/admin/trash`): only
    // an admin reads, restores or purges it (M5 of the wave-core review).
    if !user.is_admin {
        return Err(missing());
    }
    let (key, file) = split(path).ok_or_else(missing)?;
    let target = storage::resolve(state, user, &key)
        .await
        .map_err(|_| missing())?;
    let id = trashed_id(state, target.repo_id, &file)
        .await?
        .ok_or_else(missing)?;
    Ok((target, file, id))
}

/// Most trashed files a folder listing reads.
const FOLDER_CAP: i64 = 100_000;

/// The trash can laid out as `<repo>/<path>` folders: the root (always there
/// for an admin, empty or not), a repository with trashed files, or a folder
/// inside one. `None` when `path` is not such a folder (a trashed file, or
/// nothing), so the caller resolves it as a file.
async fn folder(
    state: &SharedState,
    user: &AuthExtension,
    base: &str,
    path: &str,
) -> ApiResult<Option<serde_json::Value>> {
    if !user.is_admin {
        return Err(storage::missing(TRASH_REPO, path));
    }
    let rows: Vec<(String, String, chrono::DateTime<chrono::Utc>)> = arsenal_store::query_as(
        "SELECT r.key, a.path, COALESCE(a.deleted_at, a.updated_at) \
         FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         WHERE a.is_deleted = true ORDER BY r.key, a.path LIMIT $1",
    )
    .bind(FOLDER_CAP)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let shown: Vec<String> = rows
        .iter()
        .map(|(key, p, _)| format!("{key}/{}", p.trim_start_matches('/')))
        .collect();
    Ok(trash_folder(base, path, &shown, rows.iter().map(|r| r.2)))
}

/// The folder body of `path` among the trashed `shown` paths
/// (`<repo>/<path>`), dated by the newest deletion; `None` when `path` is
/// not a folder of them. The root is always a folder.
fn trash_folder(
    base: &str,
    path: &str,
    shown: &[String],
    deleted: impl Iterator<Item = chrono::DateTime<chrono::Utc>>,
) -> Option<serde_json::Value> {
    let children = storage::children_of(path, shown.iter().map(String::as_str));
    if !path.is_empty() && children.is_empty() {
        return None;
    }
    let created = deleted.max().unwrap_or_else(chrono::Utc::now);
    Some(storage::folder_info(
        base, TRASH_REPO, path, created, &children,
    ))
}

/// `GET api/storage/auto-trashcan/<repo>/<path>[?properties]`: the trashed
/// file's info or properties. Only reads; anything else `405`.
pub(in crate::compat) async fn storage(
    state: &SharedState,
    user: &AuthExtension,
    method: &Method,
    base: &str,
    path: &str,
    query: &[(String, Option<String>)],
) -> ApiResult<Response> {
    if *method != Method::GET {
        return Err(ArtifactoryError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "The trash can is read-only through the storage API",
        ));
    }
    let path = path.trim_matches('/');
    if let Some(body) = folder(state, user, base, path).await? {
        return Ok(Json(body).into_response());
    }
    let (_, _, id) = locate(state, user, path).await?;
    if let Some((_, raw)) = query.iter().find(|(k, _)| k == "properties") {
        let props = trashed_properties(state, id).await?;
        let only = storage::parse_keys(raw.as_deref());
        let body = storage::properties_body(base, TRASH_REPO, path, props, &only)
            .ok_or_else(|| ArtifactoryError::not_found("No properties could be found."))?;
        return Ok(Json(body).into_response());
    }
    let item = trashed_item(state, id, path).await?;
    Ok(Json(storage::file_info(base, TRASH_REPO, &item, None)).into_response())
}

/// Restoring or purging is the native admin action: an admin whose token
/// reaches the original repository with the `delete:artifacts` scope.
async fn require_delete(_state: &SharedState, user: &AuthExtension, t: &Target) -> ApiResult<()> {
    let allowed = user.is_admin
        && super::super::auth::token_allows(user, "delete:artifacts", Some(t.repo_id));
    if allowed {
        Ok(())
    } else {
        Err(ArtifactoryError::forbidden(format!(
            "You do not have permission to manage the trash of repository '{}'",
            t.key
        )))
    }
}

async fn handle_restore(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    OriginalUri(uri): OriginalUri,
) -> Response {
    let rest = uri.path().strip_prefix(RESTORE_PREFIX).unwrap_or_default();
    let query = storage::parse_query(uri.query());
    let to = query
        .iter()
        .find(|(k, _)| k == "to")
        .and_then(|(_, v)| v.as_deref());
    match restore(&state, &user, rest, to).await {
        Ok(()) => (
            StatusCode::ACCEPTED,
            format!("Successfully restored trash item '{rest}'"),
        )
            .into_response(),
        Err(e) => e.into_response(),
    }
}

async fn restore(
    state: &SharedState,
    user: &AuthExtension,
    rest: &str,
    to: Option<&str>,
) -> ApiResult<()> {
    let (target, file, id) = locate(state, user, rest).await?;
    require_delete(state, user, &target).await?;
    if !restores_in_place(to, &target.key, &file) {
        return Err(ArtifactoryError::bad_request(
            "Restoring a trash item to another location is not supported",
        ));
    }
    let restored = crate::api::handlers::trash::trash_service(state)
        .restore(id)
        .await?;
    crate::api::handlers::trash::invalidate_restored_packument(state, &restored).await;
    crate::api::handlers::trash::audit_restore(state, user, &restored).await;
    let mut tx = state.db.begin().await.map_err(db_err)?;
    arsenal_store::query(
        "INSERT INTO compat_properties (repository_id, path, key, value) \
         SELECT $2, $3, key, value FROM compat_trash_properties \
         WHERE artifact_id = $1 AND NOT starts_with(key, $4) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(target.repo_id)
    .bind(&file)
    .bind(TRASH_KEY_PREFIX)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    arsenal_store::query("DELETE FROM compat_trash_properties WHERE artifact_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    tx.commit().await.map_err(db_err)
}

async fn handle_clean(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    OriginalUri(uri): OriginalUri,
) -> Response {
    let rest = uri.path().strip_prefix(CLEAN_PREFIX).unwrap_or_default();
    match clean(&state, &user, rest).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => e.into_response(),
    }
}

async fn clean(state: &SharedState, user: &AuthExtension, rest: &str) -> ApiResult<()> {
    let (target, _, id) = locate(state, user, rest).await?;
    require_delete(state, user, &target).await?;
    // The row's trash properties go with it (`ON DELETE CASCADE`).
    let purged = crate::api::handlers::trash::trash_service(state)
        .purge(id)
        .await?;
    crate::api::handlers::trash::audit_purge(state, user, &purged).await;
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_properties_carry_origin_user_and_time() {
        let props = trash_properties("r", "local", "t/f.txt", "admin", 1_700_000_000_000);
        let get = |k: &str| {
            props
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("trash.originalRepository"), Some("r"));
        assert_eq!(get("trash.originalRepositoryType"), Some("local"));
        assert_eq!(get("trash.originalPath"), Some("t/f.txt"));
        assert_eq!(get("trash.deletedBy"), Some("admin"));
        assert_eq!(get("trash.time"), Some("1700000000000"));
        assert!(props.iter().all(|(k, _)| k.starts_with(TRASH_KEY_PREFIX)));
    }

    #[test]
    fn trash_folders_list_repositories_then_paths() {
        let shown = vec![
            "libs/a/x.jar".to_string(),
            "libs/b.txt".to_string(),
            "npm/p.tgz".to_string(),
        ];
        let none = || std::iter::empty();
        let root = trash_folder("http://h/artifactory", "", &shown, none()).unwrap();
        assert_eq!(root["repo"], "auto-trashcan");
        assert_eq!(root["path"], "/");
        assert_eq!(
            root["children"],
            serde_json::json!([{"uri": "/libs", "folder": true}, {"uri": "/npm", "folder": true}])
        );
        let libs = trash_folder("http://h/artifactory", "libs", &shown, none()).unwrap();
        assert_eq!(
            libs["children"],
            serde_json::json!([{"uri": "/a", "folder": true}, {"uri": "/b.txt", "folder": false}])
        );
        // A trashed file or an unknown path is not a folder.
        assert!(trash_folder("http://h/artifactory", "libs/b.txt", &shown, none()).is_none());
        assert!(trash_folder("http://h/artifactory", "gone", &shown, none()).is_none());
        // An empty trash can still has its root.
        let empty = trash_folder("http://h/artifactory", "", &[], none()).unwrap();
        assert_eq!(empty["children"], serde_json::json!([]));
    }

    #[test]
    fn split_needs_a_repo_and_a_file_path() {
        assert_eq!(
            split("r/t/f.txt"),
            Some(("r".to_string(), "t/f.txt".to_string()))
        );
        assert_eq!(split("r"), None);
        assert_eq!(split("r/"), None);
    }

    #[test]
    fn restore_target_in_place_or_elsewhere() {
        assert!(restores_in_place(None, "r", "t/f.txt"));
        assert!(restores_in_place(Some(""), "r", "t/f.txt"));
        assert!(restores_in_place(Some("r/t/f.txt"), "r", "t/f.txt"));
        assert!(restores_in_place(Some("/r/t/f.txt/"), "r", "t/f.txt"));
        assert!(!restores_in_place(Some("r/t/g.txt"), "r", "t/f.txt"));
        assert!(!restores_in_place(Some("s/t/f.txt"), "r", "t/f.txt"));
    }
}
