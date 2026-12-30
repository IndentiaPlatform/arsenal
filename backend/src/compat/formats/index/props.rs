//! Package properties (`deb.*`, `chart.*`, `rpm.metadata.*`, ...) in the
//! compat property store (`compat_properties`, migration 402), the same rows
//! the storage API reads.

use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::content::deploy::{self, Properties};

/// Marks a file the indexer wrote. A deploy hook never indexes such a path.
pub const GENERATED: &str = "compat.generated";

fn clean(path: &str) -> &str {
    path.trim_start_matches('/')
}

/// Set (replace) properties on `path` of repository `key`.
pub async fn set(
    state: &SharedState,
    key: &str,
    path: &str,
    props: &Properties,
) -> Result<(), String> {
    deploy::set_properties(&state.db, key, path, props)
        .await
        .map_err(|e| e.to_string())
}

/// Every property of `path`, keys in name order, values sorted.
pub async fn get(state: &SharedState, repo_id: Uuid, path: &str) -> Result<Properties, String> {
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT key, value FROM compat_properties \
         WHERE repository_id = $1 AND path = $2 ORDER BY key, value",
    )
    .bind(repo_id)
    .bind(clean(path))
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(group(rows))
}

/// `(key, value)` rows, sorted by key, as [`Properties`].
pub fn group(rows: Vec<(String, String)>) -> Properties {
    let mut out: Properties = Vec::new();
    for (k, v) in rows {
        match out.last_mut() {
            Some((last, values)) if *last == k => values.push(v),
            _ => out.push((k, vec![v])),
        }
    }
    out
}

/// Whether the indexer wrote `path`.
pub async fn is_generated(state: &SharedState, repo_id: Uuid, path: &str) -> bool {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM compat_properties \
         WHERE repository_id = $1 AND path = $2 AND key = $3 AND value = 'true')",
    )
    .bind(repo_id)
    .bind(clean(path))
    .bind(GENERATED)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false)
}

/// Mark `path` as written by the indexer.
pub async fn mark_generated(state: &SharedState, repo_id: Uuid, path: &str) -> Result<(), String> {
    arsenal_store::query(
        "INSERT INTO compat_properties (repository_id, path, key, value) \
         VALUES ($1, $2, $3, 'true') ON CONFLICT DO NOTHING",
    )
    .bind(repo_id)
    .bind(clean(path))
    .bind(GENERATED)
    .execute(&state.db)
    .await
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Drop every property of `path`.
pub async fn clear(state: &SharedState, repo_id: Uuid, path: &str) -> Result<(), String> {
    arsenal_store::query("DELETE FROM compat_properties WHERE repository_id = $1 AND path = $2")
        .bind(repo_id)
        .bind(clean(path))
        .execute(&state.db)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The generated files of a repository under `prefix` (`""` = all).
pub async fn generated_under(
    state: &SharedState,
    repo_id: Uuid,
    prefix: &str,
) -> Result<Vec<String>, String> {
    arsenal_store::query_scalar(
        "SELECT path FROM compat_properties \
         WHERE repository_id = $1 AND key = $2 AND value = 'true' \
           AND starts_with(path, $3) ORDER BY path",
    )
    .bind(repo_id)
    .bind(GENERATED)
    .bind(clean(prefix))
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_group_by_key() {
        let rows = vec![
            ("a".to_string(), "1".to_string()),
            ("a".to_string(), "2".to_string()),
            ("b".to_string(), "x".to_string()),
        ];
        assert_eq!(
            group(rows),
            vec![
                ("a".to_string(), vec!["1".to_string(), "2".to_string()]),
                ("b".to_string(), vec!["x".to_string()]),
            ]
        );
        assert!(group(Vec::new()).is_empty());
    }

    #[test]
    fn paths_lose_their_leading_slash() {
        assert_eq!(clean("/dists/x/Release"), "dists/x/Release");
        assert_eq!(clean("a"), "a");
    }
}
