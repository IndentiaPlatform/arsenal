//! Generated metadata as real repository items: written through the fork's
//! artifact service (storage backend + `artifacts` row, the rows the compat
//! storage API, plain content reads and copy/move see), marked
//! [`props::GENERATED`].

use std::sync::Arc;

use axum::http::Method;
use bytes::Bytes;
use futures::stream::BoxStream;
use uuid::Uuid;

use crate::compat::lifecycle::guard;

use crate::api::SharedState;
use crate::services::artifact_service::ArtifactService;
use crate::storage::StorageBackend;

use super::props;

fn clean(path: &str) -> &str {
    path.trim_start_matches('/')
}

/// The file name of a repository path.
pub fn file_name(path: &str) -> &str {
    clean(path).rsplit('/').next().unwrap_or_default()
}

/// The generated paths that are no longer produced.
pub fn stale<'a>(generated: &'a [String], keep: &[String]) -> Vec<&'a str> {
    generated
        .iter()
        .filter(|g| !keep.iter().any(|k| clean(k) == g.as_str()))
        .map(String::as_str)
        .collect()
}

async fn service(state: &SharedState, key: &str) -> Result<(Uuid, ArtifactService), String> {
    let repo = state
        .create_repository_service()
        .get_by_key(key)
        .await
        .map_err(|e| e.to_string())?;
    let storage = state
        .storage_for_repo(&repo.storage_location())
        .map_err(|e| e.to_string())?;
    Ok((repo.id, state.create_artifact_service(storage)))
}

async fn live(state: &SharedState, repo_id: Uuid, path: &str) -> Option<(Uuid, String)> {
    arsenal_store::query_as(
        "SELECT id, checksum_sha256::text FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repo_id)
    .bind(clean(path))
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

/// Write `data` at `path` of repository `key` as a generated file. Content
/// equal to what is stored is left alone (no new row, no event).
pub async fn write(
    state: &SharedState,
    key: &str,
    path: &str,
    data: Bytes,
    content_type: &str,
) -> Result<(), String> {
    let repo_id = put(state, key, path, data, content_type).await?;
    props::mark_generated(state, repo_id, clean(path)).await
}

/// Store `data` at `path` of repository `key` as a plain (not generated)
/// file, unless the same content is already there. Returns the repository id.
pub async fn put(
    state: &SharedState,
    key: &str,
    path: &str,
    data: Bytes,
    content_type: &str,
) -> Result<Uuid, String> {
    let path = clean(path);
    let (repo_id, svc) = service(state, key).await?;
    let sha256 = ArtifactService::calculate_sha256(&data);
    let current = live(state, repo_id, path).await;
    let unchanged = current
        .as_ref()
        .is_some_and(|(_, current)| current.trim().eq_ignore_ascii_case(&sha256));
    if !unchanged {
        // Promoted files and bundle repositories are guarded on every write
        // path, not only the Artifactory content dispatch.
        if let Some(refused) = guard::refusal_text(&state.db, key, path, &Method::PUT).await {
            return Err(refused);
        }
        // The artifact service refuses to overwrite a live version-less row
        // (the immutability rule); a generated or replaced file is a new
        // write, so the old row goes first.
        if let Some((id, _)) = current {
            svc.delete(id).await.map_err(|e| e.to_string())?;
        }
        svc.upload(
            repo_id,
            path,
            file_name(path),
            None,
            content_type,
            data,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(repo_id)
}

/// The content of the live file at `path` of repository `key` (`None` when
/// nothing is stored there).
pub async fn read(state: &SharedState, key: &str, path: &str) -> Result<Option<Bytes>, String> {
    let Some((storage, storage_key, _)) = locate(state, key, path).await? else {
        return Ok(None);
    };
    storage
        .get(&storage_key)
        .await
        .map(Some)
        .map_err(|e| e.to_string())
}

/// [`read`] for a file of any size: its length and a stream of its content.
pub async fn open(
    state: &SharedState,
    key: &str,
    path: &str,
) -> Result<Option<(u64, BoxStream<'static, crate::error::Result<Bytes>>)>, String> {
    let Some((storage, storage_key, size)) = locate(state, key, path).await? else {
        return Ok(None);
    };
    let stream = storage
        .get_stream(&storage_key)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some((size, stream)))
}

/// The backend, storage key and size of the live file at `path`.
async fn locate(
    state: &SharedState,
    key: &str,
    path: &str,
) -> Result<Option<(Arc<dyn StorageBackend>, String, u64)>, String> {
    let repo = state
        .create_repository_service()
        .get_by_key(key)
        .await
        .map_err(|e| e.to_string())?;
    let row: Option<(String, i64)> = arsenal_store::query_as(
        "SELECT storage_key, size_bytes FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repo.id)
    .bind(clean(path))
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((storage_key, size)) = row else {
        return Ok(None);
    };
    let storage = state
        .storage_for_repo(&repo.storage_location())
        .map_err(|e| e.to_string())?;
    let size = u64::try_from(size).map_err(|e| e.to_string())?;
    Ok(Some((storage, storage_key, size)))
}

/// Merge `block` into the `artifact_metadata` of the live file at `path`
/// (created with `format` when absent). `Err` when nothing is stored there.
pub async fn merge_metadata(
    state: &SharedState,
    repo_id: Uuid,
    path: &str,
    format: &str,
    block: &serde_json::Value,
) -> Result<(), String> {
    let Some((id, _)) = live(state, repo_id, path).await else {
        return Err(format!("{} is not stored", clean(path)));
    };
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, $2, $3) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = artifact_metadata.metadata || $3",
    )
    .bind(id)
    .bind(format)
    .bind(block)
    .execute(&state.db)
    .await
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Register the stored file at `path` as package `name` `version` for the
/// native routes: the row's coordinates and its `format` metadata document.
/// A document the same format already wrote (a native publish's cargo
/// `deps`/`features`, nuget push metadata) is merged into, the new keys
/// winning, not replaced (review finding 8). Returns the artifact id.
pub async fn register(
    state: &SharedState,
    repo_id: Uuid,
    path: &str,
    name: &str,
    version: &str,
    format: &str,
    metadata: &serde_json::Value,
) -> Result<Uuid, String> {
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo_id)
    .bind(clean(path))
    .bind(name)
    .bind(version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((id,)) = row else {
        return Err(format!("{} is not stored", clean(path)));
    };
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, $2, $3) \
         ON CONFLICT (artifact_id) DO UPDATE SET format = $2, metadata = CASE \
           WHEN artifact_metadata.format = $2 \
            AND jsonb_typeof(artifact_metadata.metadata) = 'object' \
            AND jsonb_typeof($3) = 'object' \
           THEN artifact_metadata.metadata || $3 ELSE $3 END",
    )
    .bind(id)
    .bind(format)
    .bind(metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(id)
}

/// Delete a stored file (generated or not) and its properties.
pub async fn remove(state: &SharedState, key: &str, path: &str) -> Result<(), String> {
    let (repo_id, svc) = service(state, key).await?;
    if let Some((id, _)) = live(state, repo_id, path).await {
        if guard::delete_refused(&state.db, key, path).await {
            return Err(format!(
                "'{key}/{}' is protected by a release bundle and cannot be deleted",
                clean(path)
            ));
        }
        svc.delete(id).await.map_err(|e| e.to_string())?;
    }
    props::clear(state, repo_id, path).await
}

/// Delete the generated files under `prefix` that are not in `keep` (the
/// files the last build wrote).
pub async fn prune(
    state: &SharedState,
    key: &str,
    repo_id: Uuid,
    prefix: &str,
    keep: &[String],
) -> Result<(), String> {
    let generated = props::generated_under(state, repo_id, prefix).await?;
    for path in stale(&generated, keep) {
        remove(state, key, path).await?;
    }
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(file_name("dists/x/Release"), "Release");
        assert_eq!(file_name("/index.yaml"), "index.yaml");
        assert_eq!(file_name(""), "");
    }

    #[test]
    fn stale_files_are_those_not_rewritten() {
        let generated = vec![
            "dists/a/Release".to_string(),
            "dists/a/InRelease".to_string(),
            "dists/b/Release".to_string(),
        ];
        let keep = vec![
            "/dists/a/Release".to_string(),
            "dists/b/Release".to_string(),
        ];
        assert_eq!(stale(&generated, &keep), vec!["dists/a/InRelease"]);
        assert!(stale(&generated, &generated).is_empty());
        assert_eq!(stale(&generated, &[]).len(), 3);
    }

    /// Merge review finding 5: the formats store helpers honour the lifecycle
    /// guard, so a file a promotion placed is neither overwritten nor deleted
    /// through a formats route.
    #[tokio::test]
    async fn promoted_files_are_guarded_on_the_formats_write_path() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(fx) = tdh::Fixture::setup("local", "generic").await else {
            return;
        };
        let (state, key) = (fx.state.clone(), fx.repo_key.clone());
        put(
            &state,
            &key,
            "a/imm.txt",
            Bytes::from_static(b"v1"),
            "text/plain",
        )
        .await
        .expect("first write");

        let bundle: Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_lc_bundles (repository_key, name, version, created_by, created_millis) \
             VALUES ($1, $2, '1', 'admin', 0) RETURNING id",
        )
        .bind(&key)
        .bind(format!("rb-{}", fx.repo_id.simple()))
        .fetch_one(&fx.pool)
        .await
        .unwrap();
        let promotion: Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_lc_promotions (bundle_id, environment, created_by, created_millis) \
             VALUES ($1, 'PROD', 'admin', 0) RETURNING id",
        )
        .bind(bundle)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO compat_lc_promoted_files (promotion_id, repository_id, repository_key, path, sha256) \
             VALUES ($1, $2, $3, 'a/imm.txt', 'x')",
        )
        .bind(promotion)
        .bind(fx.repo_id)
        .bind(&key)
        .execute(&fx.pool)
        .await
        .unwrap();

        let overwrite = put(
            &state,
            &key,
            "/a/imm.txt",
            Bytes::from_static(b"v2"),
            "text/plain",
        )
        .await;
        let removed = remove(&state, &key, "a/imm.txt").await;
        let elsewhere = put(
            &state,
            &key,
            "a/other.txt",
            Bytes::from_static(b"o"),
            "text/plain",
        )
        .await;
        let content = read(&state, &key, "a/imm.txt").await;

        arsenal_store::query("DELETE FROM compat_lc_bundles WHERE id = $1")
            .bind(bundle)
            .execute(&fx.pool)
            .await
            .unwrap();
        fx.teardown().await;

        assert!(
            overwrite
                .as_ref()
                .is_err_and(|e| e.contains("release bundle")),
            "{overwrite:?}"
        );
        assert!(removed.is_err(), "{removed:?}");
        assert!(elsewhere.is_ok(), "{elsewhere:?}");
        assert_eq!(content.unwrap().as_deref(), Some(&b"v1"[..]));
    }
}
