//! Build runs: one build number can carry several runs, told apart by their
//! `started` time (REQ-AF-BUILDS-003, 004). Migration 900 keys
//! `compat_build_info` by `(name, number, started)`; this module owns the
//! statements that depend on that key so the build API in [`super::builds`]
//! only calls into it.

use arsenal_store::StorePool;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use crate::api::SharedState;
use crate::services::repository_service::RepositoryService;

/// The build-info repository a run lands in unless a project names its own.
pub const DEFAULT_BUILD_REPO: &str = "artifactory-build-info";

/// One run to store.
pub struct Run<'a> {
    pub name: &'a str,
    pub number: &'a str,
    pub started: DateTime<Utc>,
    pub body: &'a Value,
    pub build_id: Option<Uuid>,
    pub created_by: Uuid,
}

/// Insert a run, or replace the run with the same name, number and start
/// time (a re-publish of the same run).
pub async fn upsert(db: &StorePool, run: &Run<'_>) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "INSERT INTO compat_build_info (name, number, started, body, build_id, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (name, number, started) DO UPDATE SET body = EXCLUDED.body, \
           build_id = EXCLUDED.build_id, created_at = now()",
    )
    .bind(run.name)
    .bind(run.number)
    .bind(run.started)
    .bind(run.body)
    .bind(run.build_id)
    .bind(run.created_by)
    .execute(db)
    .await
    .map(|_| ())
}

/// `ORDER BY` that makes "the" run of a number the latest one.
pub const LATEST_FIRST: &str = "ORDER BY started DESC, created_at DESC LIMIT 1";

/// The fields the server sets on a published run (REQ-AF-BUILDS-001): the
/// publishing principal, and `durationMillis` when the client sent none.
pub fn stamp(mut body: Value, principal: &str) -> Value {
    if let Some(obj) = body.as_object_mut() {
        obj.insert(
            "artifactoryPrincipal".into(),
            Value::String(principal.to_string()),
        );
        if !obj.get("durationMillis").is_some_and(Value::is_number) {
            obj.insert("durationMillis".into(), Value::from(0));
        }
    }
    body
}

/// Where a run is stored in the build-info repository:
/// `<name>/<number>-<started millis>.json` (REQ-AF-BUILDS-004).
pub fn mirror_path(name: &str, number: &str, started: DateTime<Utc>) -> String {
    format!("{name}/{number}-{}.json", started.timestamp_millis())
}

/// The `buildRepo` query every build URI carries.
pub fn build_repo_query() -> String {
    format!("buildRepo={DEFAULT_BUILD_REPO}")
}

/// `?started=` of a run read, `None` when absent; `Err` names the bad value.
pub fn started_param(query: &[(String, Option<String>)]) -> Result<Option<DateTime<Utc>>, String> {
    let Some(raw) = query
        .iter()
        .find(|(k, _)| k == "started")
        .and_then(|(_, v)| v.as_deref())
    else {
        return Ok(None);
    };
    let raw = urlencoding::decode(raw)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| raw.to_string());
    super::builds::parse_started(raw.trim())
        .map(|t| Some(t.with_timezone(&Utc)))
        .ok_or_else(|| format!("Invalid build start time '{raw}'"))
}

/// One run of `name`/`number`: the one started at `started`, else the latest.
/// Returns `(body, created_by)`.
pub async fn load(
    db: &StorePool,
    name: &str,
    number: &str,
    started: Option<DateTime<Utc>>,
) -> Result<Option<(Value, Option<Uuid>)>, arsenal_store::Error> {
    arsenal_store::query_as(arsenal_store::AssertSqlSafe(format!(
        "SELECT body, created_by FROM compat_build_info WHERE name = $1 AND number = $2 \
           AND ($3::timestamptz IS NULL OR started = $3) {LATEST_FIRST}"
    )))
    .bind(name)
    .bind(number)
    .bind(started)
    .fetch_optional(db)
    .await
}

/// Delete exactly the given runs `(number, started)` of `name` and their
/// native twins; returns the runs that were deleted.
pub async fn delete_runs(
    db: &StorePool,
    name: &str,
    runs: &[(String, DateTime<Utc>)],
) -> Result<Vec<(String, DateTime<Utc>)>, arsenal_store::Error> {
    let numbers: Vec<&str> = runs.iter().map(|(n, _)| n.as_str()).collect();
    let started: Vec<DateTime<Utc>> = runs.iter().map(|(_, t)| *t).collect();
    let mut tx = db.begin().await?;
    let gone: Vec<(String, DateTime<Utc>, Option<Uuid>)> = arsenal_store::query_as(
        "DELETE FROM compat_build_info c USING unnest($2::text[], $3::timestamptz[]) \
           AS u(number, started) \
         WHERE c.name = $1 AND c.number = u.number AND c.started = u.started \
         RETURNING c.number, c.started, c.build_id",
    )
    .bind(name)
    .bind(&numbers)
    .bind(&started)
    .fetch_all(&mut *tx)
    .await?;
    let twins: Vec<Uuid> = gone.iter().filter_map(|(_, _, id)| *id).collect();
    arsenal_store::query("DELETE FROM builds WHERE id = ANY($1)")
        .bind(&twins)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(gone.into_iter().map(|(n, t, _)| (n, t)).collect())
}

/// How many runs are stored under `name`, visible to the caller or not.
pub async fn run_count(db: &StorePool, name: &str) -> Result<i64, arsenal_store::Error> {
    arsenal_store::query_scalar("SELECT count(*) FROM compat_build_info WHERE name = $1")
        .bind(name)
        .fetch_one(db)
        .await
}

/// Rename the runs `runs` (`(number, started)`) of `from` to `to` (record
/// `name` included, native twins too); returns the renamed runs as
/// `(number, started, body, owner)`. Only the listed runs move: the caller
/// checked its permission on exactly those (M3 of the wave-core review). A
/// run that would collide with one already stored under `to` fails the
/// whole rename.
pub async fn rename(
    db: &StorePool,
    from: &str,
    to: &str,
    runs: &[(String, DateTime<Utc>)],
) -> Result<Vec<(String, DateTime<Utc>, Value, Option<Uuid>)>, arsenal_store::Error> {
    let numbers: Vec<&str> = runs.iter().map(|(n, _)| n.as_str()).collect();
    let started: Vec<DateTime<Utc>> = runs.iter().map(|(_, t)| *t).collect();
    let mut tx = db.begin().await?;
    let rows: Vec<(String, DateTime<Utc>, Value, Option<Uuid>)> = arsenal_store::query_as(
        "UPDATE compat_build_info SET name = $2, \
           body = CASE WHEN jsonb_typeof(body) = 'object' \
                  THEN jsonb_set(body, '{name}', to_jsonb($2::text)) ELSE body END \
         WHERE name = $1 AND (number, started) IN \
           (SELECT * FROM unnest($3::text[], $4::timestamptz[])) \
         RETURNING number, started, body, created_by",
    )
    .bind(from)
    .bind(to)
    .bind(&numbers)
    .bind(&started)
    .fetch_all(&mut *tx)
    .await?;
    arsenal_store::query(
        "UPDATE builds SET name = $1 WHERE id IN \
           (SELECT build_id FROM compat_build_info WHERE name = $1 AND build_id IS NOT NULL)",
    )
    .bind(to)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// Replace the record of one run (append, REQ-AF-BUILDS-006).
pub async fn replace_body(
    db: &StorePool,
    name: &str,
    number: &str,
    started: DateTime<Utc>,
    body: &Value,
) -> Result<bool, arsenal_store::Error> {
    arsenal_store::query(
        "UPDATE compat_build_info SET body = $4 \
         WHERE name = $1 AND number = $2 AND started = $3",
    )
    .bind(name)
    .bind(number)
    .bind(started)
    .bind(body)
    .execute(db)
    .await
    .map(|r| r.rows_affected() > 0)
}

/// Store the run as a file in the build-info repository, replacing a former
/// copy of the same run. Best effort: the table row is the source of truth.
pub async fn mirror(state: &SharedState, run: &Run<'_>) {
    if let Err(e) = store(state, DEFAULT_BUILD_REPO, run).await {
        tracing::warn!(error = %e, build = %run.name, "build run not stored in the build repository");
    }
}

/// Store the run as `<name>/<number>-<started ms>.json` in the build-info
/// repository `repo_key`; returns that path.
pub async fn store(
    state: &SharedState,
    repo_key: &str,
    run: &Run<'_>,
) -> crate::error::Result<String> {
    let repo = RepositoryService::new(state.db.clone())
        .get_by_key(repo_key)
        .await?;
    let storage = state.storage_for_repo(&repo.storage_location())?;
    let service = state.create_artifact_service(storage);
    let path = mirror_path(run.name, run.number, run.started);
    let file = path.rsplit('/').next().unwrap_or(&path).to_string();
    let data = serde_json::to_vec(run.body).unwrap_or_default();
    service
        .upload(
            repo.id,
            &path,
            &file,
            None,
            "application/json",
            Bytes::from(data),
            Some(run.created_by),
        )
        .await?;
    Ok(path)
}

/// Remove the stored files of deleted runs (best effort).
pub async fn unmirror(state: &SharedState, name: &str, runs: &[(String, DateTime<Utc>)]) {
    if runs.is_empty() {
        return;
    }
    let paths: Vec<String> = runs
        .iter()
        .map(|(number, started)| mirror_path(name, number, *started))
        .collect();
    let rows: Result<Vec<(Uuid, String, String)>, _> = arsenal_store::query_as(
        "SELECT a.id, r.storage_backend, r.storage_path FROM artifacts a \
         JOIN repositories r ON r.id = a.repository_id \
         WHERE r.key = $1 AND a.path = ANY($2) AND a.is_deleted = false",
    )
    .bind(DEFAULT_BUILD_REPO)
    .bind(&paths)
    .fetch_all(&state.db)
    .await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(error = %e, build = %name, "stored build runs not looked up");
            return;
        }
    };
    for (id, backend, path) in rows {
        let location = crate::storage::StorageLocation { backend, path };
        let deleted = match state.storage_for_repo(&location) {
            Ok(storage) => state.create_artifact_service(storage).delete(id).await,
            Err(e) => Err(e),
        };
        if let Err(e) = deleted {
            tracing::warn!(error = %e, build = %name, "stored build run not deleted");
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    async fn user(db: &StorePool) -> Uuid {
        let id = Uuid::new_v4();
        arsenal_store::query(
            "INSERT INTO users (id, username, email, password_hash, is_admin) \
             VALUES ($1, $2, $3, 'x', false)",
        )
        .bind(id)
        .bind(format!("br-{id}"))
        .bind(format!("br-{id}@example.test"))
        .execute(db)
        .await
        .unwrap();
        id
    }

    #[test]
    fn published_runs_carry_principal_and_duration() {
        let b = stamp(
            json!({"name": "n", "artifactoryPrincipal": "spoof"}),
            "alice",
        );
        assert_eq!(b["artifactoryPrincipal"], "alice");
        assert_eq!(b["durationMillis"], 0);
        let b = stamp(json!({"durationMillis": 1234}), "bob");
        assert_eq!(b["durationMillis"], 1234);
        assert_eq!(stamp(json!([1]), "x"), json!([1]));
    }

    #[test]
    fn runs_are_stored_under_name_number_and_millis() {
        let t = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        assert_eq!(mirror_path("b", "7", t), "b/7-1767225600000.json");
        assert_eq!(build_repo_query(), "buildRepo=artifactory-build-info");
    }

    #[test]
    fn started_selects_a_run() {
        let q = |s: &str| crate::compat::storage::parse_query(Some(s));
        assert_eq!(started_param(&q("buildRepo=x")), Ok(None));
        assert_eq!(
            started_param(&q("started=2026-01-01T00%3A00%3A00.000%2B0000")),
            Ok(Some(Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap()))
        );
        assert!(started_param(&q("started=soon"))
            .unwrap_err()
            .contains("soon"));
    }

    #[test]
    fn latest_first_orders_by_start_time() {
        assert!(LATEST_FIRST.starts_with("ORDER BY started DESC"));
        assert_eq!(DEFAULT_BUILD_REPO, "artifactory-build-info");
    }

    /// Two runs of one number are two rows; publishing a run again replaces it.
    #[tokio::test]
    async fn one_number_holds_several_runs() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let by = user(&db).await;
        let name = format!("runs-{}", Uuid::new_v4());
        let t1 = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let t2 = Utc.with_ymd_and_hms(2026, 1, 2, 0, 0, 0).unwrap();
        let (b1, b2, b3) = (json!({"v": 1}), json!({"v": 2}), json!({"v": 3}));
        for (started, body) in [(t1, &b1), (t2, &b2), (t1, &b3)] {
            let run = Run {
                name: &name,
                number: "7",
                started,
                body,
                build_id: None,
                created_by: by,
            };
            upsert(&db, &run).await.unwrap();
        }
        let rows: Vec<(DateTime<Utc>, Value, String)> = arsenal_store::query_as(
            "SELECT started, body, repo FROM compat_build_info WHERE name = $1 ORDER BY started",
        )
        .bind(&name)
        .fetch_all(&db)
        .await
        .unwrap();
        assert_eq!(
            rows,
            vec![
                (t1, b3.clone(), DEFAULT_BUILD_REPO.to_string()),
                (t2, b2.clone(), DEFAULT_BUILD_REPO.to_string())
            ]
        );
        let picked = load(&db, &name, "7", Some(t1)).await.unwrap().unwrap();
        assert_eq!(picked, (b3.clone(), Some(by)));
        assert_eq!(load(&db, &name, "7", None).await.unwrap().unwrap().0, b2);
        let never = Utc.with_ymd_and_hms(2001, 1, 1, 0, 0, 0).unwrap();
        assert!(load(&db, &name, "7", Some(never)).await.unwrap().is_none());
        let latest: Value = arsenal_store::query_scalar(arsenal_store::AssertSqlSafe(format!(
            "SELECT body FROM compat_build_info WHERE name = $1 AND number = '7' {LATEST_FIRST}"
        )))
        .bind(&name)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(latest, b2);
        assert!(replace_body(&db, &name, "7", t2, &json!({"v": 4}))
            .await
            .unwrap());
        assert!(!replace_body(&db, &name, "8", t2, &b1).await.unwrap());
        let to = format!("{name}-to");
        // M3: only the listed runs move; the others keep their name.
        let first = rename(&db, &name, &to, &[("7".to_string(), t1)])
            .await
            .unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(
            load(&db, &name, "7", None).await.unwrap().unwrap().0,
            json!({"v": 4})
        );
        let rest = rename(&db, &name, &to, &[("7".to_string(), t2)])
            .await
            .unwrap();
        assert_eq!(rest.len(), 1);
        assert!(load(&db, &name, "7", None).await.unwrap().is_none());
        assert_eq!(
            load(&db, &to, "7", None).await.unwrap().unwrap().0,
            json!({"v": 4, "name": to})
        );
        let gone = delete_runs(&db, &to, &[("7".to_string(), t1)])
            .await
            .unwrap();
        assert_eq!(gone, vec![("7".to_string(), t1)]);
        assert_eq!(
            load(&db, &to, "7", Some(t2)).await.unwrap().unwrap().1,
            Some(by)
        );
        assert!(load(&db, &to, "7", Some(t1)).await.unwrap().is_none());
        arsenal_store::query("DELETE FROM compat_build_info WHERE name = $1")
            .bind(&to)
            .execute(&db)
            .await
            .unwrap();
        arsenal_store::query("DELETE FROM compat_build_info WHERE name = $1")
            .bind(&name)
            .execute(&db)
            .await
            .unwrap();
        arsenal_store::query("DELETE FROM users WHERE id = $1")
            .bind(by)
            .execute(&db)
            .await
            .unwrap();
    }
}
