//! Persistence of replication targets (`compat_af_replications`, migrations 901 and 907).

use arsenal_store::StorePool;
use uuid::Uuid;

use crate::error::{AppError, Result};

use super::model::Target;

macro_rules! columns {
    ($p:literal) => {
        concat!(
            $p,
            "id, ",
            $p,
            "repository_id, ",
            $p,
            "url, ",
            $p,
            "username, ",
            $p,
            "password_enc, ",
            $p,
            "enabled, ",
            $p,
            "cron_exp, ",
            $p,
            "sync_deletes, ",
            $p,
            "sync_properties, ",
            $p,
            "sync_statistics, ",
            $p,
            "socket_timeout_millis, ",
            $p,
            "replication_key, ",
            $p,
            "enable_event_replication, ",
            $p,
            "path_prefix, ",
            $p,
            "include_path_prefix_pattern, ",
            $p,
            "exclude_path_prefix_pattern, ",
            $p,
            "disable_proxy, ",
            $p,
            "check_binary_existence, ",
            $p,
            "last_status, ",
            $p,
            "last_completed, ",
            $p,
            "target_status"
        )
    };
}

fn db_err(e: arsenal_store::Error) -> AppError {
    match &e {
        arsenal_store::Error::Database(d) if d.is_unique_violation() => AppError::Conflict(
            "A replication with this url or replicationKey already exists".into(),
        ),
        _ => AppError::Database(e.to_string()),
    }
}

/// The targets of one repository, oldest first.
pub async fn list(db: &StorePool, repo_id: Uuid) -> Result<Vec<Target>> {
    arsenal_store::query_as::<_, Target>(concat!(
        "SELECT ",
        columns!(""),
        " FROM compat_af_replications WHERE repository_id = $1 ORDER BY created_at, id"
    ))
    .bind(repo_id)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// A stored target with its repository key, class and declared upstream.
#[derive(Debug, arsenal_store::FromRow)]
pub struct Listed {
    pub repo_key: String,
    pub upstream: Option<String>,
    pub self_source: Option<String>,
    #[store(flatten)]
    pub target: Target,
}

/// Every target of the instance, by repository key.
pub async fn list_all(db: &StorePool) -> Result<Vec<Listed>> {
    arsenal_store::query_as::<_, Listed>(concat!(
        "SELECT r.key AS repo_key, \
                COALESCE(cfg.config->>'url', r.upstream_url) AS upstream, \
                cfg.config->'selfUpstream'->>'key' AS self_source, ",
        columns!("c."),
        " FROM compat_af_replications c \
           JOIN repositories r ON r.id = c.repository_id \
           LEFT JOIN compat_repo_config cfg ON cfg.repository_id = c.repository_id \
          ORDER BY r.key, c.created_at, c.id"
    ))
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// Replace every target of a repository by `targets` (one transaction).
pub async fn replace(db: &StorePool, repo_id: Uuid, targets: &[Target]) -> Result<()> {
    let mut tx = db.begin().await.map_err(db_err)?;
    arsenal_store::query("DELETE FROM compat_af_replications WHERE repository_id = $1")
        .bind(repo_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    for t in targets {
        insert(&mut tx, t).await?;
    }
    tx.commit().await.map_err(db_err)
}

/// Write the configuration fields of existing targets (run state untouched).
pub async fn update(db: &StorePool, targets: &[Target]) -> Result<()> {
    let mut tx = db.begin().await.map_err(db_err)?;
    for t in targets {
        arsenal_store::query(
            "UPDATE compat_af_replications SET url = $2, username = $3, password_enc = $4, \
                    enabled = $5, cron_exp = $6, sync_deletes = $7, sync_properties = $8, \
                    sync_statistics = $9, socket_timeout_millis = $10, replication_key = $11, \
                    enable_event_replication = $12, path_prefix = $13, \
                    include_path_prefix_pattern = $14, exclude_path_prefix_pattern = $15, \
                    disable_proxy = $16, check_binary_existence = $17, updated_at = now() \
              WHERE id = $1",
        )
        .bind(t.id)
        .bind(&t.url)
        .bind(&t.username)
        .bind(&t.password_enc)
        .bind(t.enabled)
        .bind(&t.cron_exp)
        .bind(t.sync_deletes)
        .bind(t.sync_properties)
        .bind(t.sync_statistics)
        .bind(t.socket_timeout_millis)
        .bind(&t.replication_key)
        .bind(t.enable_event_replication)
        .bind(&t.path_prefix)
        .bind(&t.include_path_prefix_pattern)
        .bind(&t.exclude_path_prefix_pattern)
        .bind(t.disable_proxy)
        .bind(t.check_binary_existence)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    }
    tx.commit().await.map_err(db_err)
}

async fn insert(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
    t: &Target,
) -> Result<()> {
    arsenal_store::query(
        "INSERT INTO compat_af_replications (id, repository_id, url, username, password_enc, \
                enabled, cron_exp, sync_deletes, sync_properties, sync_statistics, \
                socket_timeout_millis, replication_key, enable_event_replication, path_prefix, \
                include_path_prefix_pattern, exclude_path_prefix_pattern, disable_proxy, \
                check_binary_existence, last_status, last_completed, target_status) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21)",
    )
    .bind(t.id)
    .bind(t.repository_id)
    .bind(&t.url)
    .bind(&t.username)
    .bind(&t.password_enc)
    .bind(t.enabled)
    .bind(&t.cron_exp)
    .bind(t.sync_deletes)
    .bind(t.sync_properties)
    .bind(t.sync_statistics)
    .bind(t.socket_timeout_millis)
    .bind(&t.replication_key)
    .bind(t.enable_event_replication)
    .bind(&t.path_prefix)
    .bind(&t.include_path_prefix_pattern)
    .bind(&t.exclude_path_prefix_pattern)
    .bind(t.disable_proxy)
    .bind(t.check_binary_existence)
    .bind(&t.last_status)
    .bind(t.last_completed)
    .bind(&t.target_status)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Delete the targets of a repository (only `url` when given); the number
/// of rows removed.
pub async fn delete(db: &StorePool, repo_id: Uuid, url: Option<&str>) -> Result<u64> {
    let r = match url {
        Some(u) => arsenal_store::query(
            "DELETE FROM compat_af_replications WHERE repository_id = $1 \
               AND rtrim(url, '/') = rtrim($2, '/')",
        )
        .bind(repo_id)
        .bind(u),
        None => arsenal_store::query("DELETE FROM compat_af_replications WHERE repository_id = $1")
            .bind(repo_id),
    };
    Ok(r.execute(db).await.map_err(db_err)?.rows_affected())
}

/// Store the outcome of a run of target `id`.
pub async fn record_run(
    db: &StorePool,
    id: Uuid,
    status: &str,
    completed: chrono::DateTime<chrono::Utc>,
    detail: &serde_json::Value,
) -> Result<()> {
    arsenal_store::query(
        "UPDATE compat_af_replications SET last_status = $2, last_completed = $3, \
                target_status = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(completed)
    .bind(detail)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Set `enabled` of every push target whose URL is in `include` and not in
/// `exclude`; the number of rows changed.
pub async fn set_enabled(
    db: &StorePool,
    include: &[String],
    exclude: &[String],
    enabled: bool,
) -> Result<u64> {
    let norm = |v: &[String]| -> Vec<String> {
        v.iter()
            .map(|u| u.trim_end_matches('/').to_string())
            .collect()
    };
    let r = arsenal_store::query(
        "UPDATE compat_af_replications SET enabled = $3, updated_at = now() \
          WHERE url IS NOT NULL AND rtrim(url, '/') = ANY($1) \
            AND NOT (rtrim(url, '/') = ANY($2))",
    )
    .bind(norm(include))
    .bind(norm(exclude))
    .bind(enabled)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(r.rows_affected())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::replication::model::{render_status, NEVER_RUN};

    async fn pool() -> Option<StorePool> {
        crate::testing::try_pool_with(2).await
    }

    async fn repo(db: &StorePool) -> Uuid {
        let key = format!("repl-store-{}", Uuid::new_v4().simple());
        arsenal_store::query_scalar(
            "INSERT INTO repositories (key, name, format, repo_type, storage_path) \
             VALUES ($1, $1, 'generic', 'local', $1) RETURNING id",
        )
        .bind(&key)
        .fetch_one(db)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn replace_update_enable_and_delete_round_trip() {
        let Some(db) = pool().await else { return };
        let id = repo(&db).await;
        let mut a = Target::new(id);
        a.url = Some(format!("http://h/artifactory/a-{id}"));
        a.cron_exp = Some("0 0 12 * * ?".into());
        let mut b = Target::new(id);
        b.url = Some(format!("http://h/artifactory/b-{id}"));
        replace(&db, id, &[a.clone(), b.clone()]).await.unwrap();
        let got = list(&db, id).await.unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(render_status(&got)["status"], serde_json::json!(NEVER_RUN));

        let n = set_enabled(&db, &[format!("{}/", b.url.clone().unwrap())], &[], false)
            .await
            .unwrap();
        assert_eq!(n, 1);
        let got = list(&db, id).await.unwrap();
        assert!(got.iter().find(|t| t.url == a.url).unwrap().enabled);
        assert!(!got.iter().find(|t| t.url == b.url).unwrap().enabled);

        let mut a2 = got.iter().find(|t| t.url == a.url).unwrap().clone();
        a2.sync_deletes = true;
        update(&db, &[a2]).await.unwrap();
        assert!(list(&db, id).await.unwrap().iter().any(|t| t.sync_deletes));
        assert!(list_all(&db)
            .await
            .unwrap()
            .iter()
            .any(|l| l.target.repository_id == id));

        assert_eq!(delete(&db, id, b.url.as_deref()).await.unwrap(), 1);
        assert_eq!(list(&db, id).await.unwrap().len(), 1);
        assert_eq!(delete(&db, id, None).await.unwrap(), 1);
        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(id)
            .execute(&db)
            .await
            .unwrap();
    }
}
