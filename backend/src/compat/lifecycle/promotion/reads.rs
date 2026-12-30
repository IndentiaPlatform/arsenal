//! Promotion reads (task 4.3, REQ-LIFECYCLE-017): the records of a bundle,
//! one record with the files it placed, its status, the versions in a stage
//! and the promotions that placed one file (`$PR/<repo>/<path>`).

use std::collections::HashMap;

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::{Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::{record_json, RecordRow};
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::bundles::{
    model::decode_segment,
    query::{self, VersionRow},
    read::{ReadQuery, DEFAULT_LIMIT},
};
use crate::compat::lifecycle::repo::bundle_repo_key;
use crate::error::AppError;

/// One promotion with the ids that tie it to its version and its files.
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct PromoRow {
    pub id: Uuid,
    pub bundle_id: Uuid,
    #[store(flatten)]
    pub record: RecordRow,
}

/// One file a promotion placed.
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct PlacedFile {
    pub repository_key: String,
    pub path: String,
    pub sha256: String,
}

/// `SELECT <promotion columns> FROM promotions JOIN live bundles WHERE <rest>`.
macro_rules! select_promos {
    ($rest:literal) => {
        concat!(
            "SELECT p.id, p.bundle_id, p.environment, p.source_environment, p.status, \
             p.included_repository_keys, p.excluded_repository_keys, p.created_by, \
             p.created_millis FROM compat_lc_promotions p \
             JOIN compat_lc_bundles b ON b.id = p.bundle_id \
             WHERE b.deleted_at IS NULL AND ",
            $rest
        )
    };
}

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

/// The promotions of every live version of bundle `name` in `repo_key`.
async fn by_name(db: &StorePool, repo_key: &str, name: &str) -> Result<Vec<PromoRow>, AppError> {
    arsenal_store::query_as(select_promos!(
        "b.repository_key = $1 AND b.name = $2 ORDER BY p.created_millis DESC"
    ))
    .bind(repo_key)
    .bind(name)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The promotion of version `bundle_id` made at `millis`.
async fn by_millis(
    db: &StorePool,
    bundle_id: Uuid,
    millis: i64,
) -> Result<Option<PromoRow>, AppError> {
    arsenal_store::query_as(select_promos!(
        "p.bundle_id = $1 AND p.created_millis = $2 ORDER BY p.created_at DESC LIMIT 1"
    ))
    .bind(bundle_id)
    .bind(millis)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// The completed promotions into `stage` (ignoring case), in `repo_key` when
/// given, newest first.
async fn by_stage(
    db: &StorePool,
    stage: &str,
    repo_key: Option<&str>,
) -> Result<Vec<PromoRow>, AppError> {
    arsenal_store::query_as(select_promos!(
        "lower(p.environment) = lower($1) AND p.status = 'COMPLETED' \
         AND ($2::text IS NULL OR b.repository_key = $2) ORDER BY p.created_millis DESC"
    ))
    .bind(stage)
    .bind(repo_key)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The promotions that placed `<repo_key>/<path>`, newest first.
async fn by_file(db: &StorePool, repo_key: &str, path: &str) -> Result<Vec<PromoRow>, AppError> {
    arsenal_store::query_as(select_promos!(
        "p.id IN (SELECT promotion_id FROM compat_lc_promoted_files \
                  WHERE repository_key = $1 AND path = $2) \
         ORDER BY p.created_millis DESC"
    ))
    .bind(repo_key)
    .bind(path)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// The files promotion `id` placed.
async fn placed_files(db: &StorePool, id: Uuid) -> Result<Vec<PlacedFile>, AppError> {
    arsenal_store::query_as(
        "SELECT repository_key, path, sha256 FROM compat_lc_promoted_files \
         WHERE promotion_id = $1 ORDER BY repository_key, path",
    )
    .bind(id)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// Keep the newest promotion of each version (the input is newest first).
pub fn latest_per_version(rows: Vec<PromoRow>) -> Vec<PromoRow> {
    let mut seen = std::collections::HashSet::new();
    rows.into_iter()
        .filter(|r| seen.insert(r.bundle_id))
        .collect()
}

/// A page of promotions as `{promotions, total, offset, limit}`; promotions
/// whose version is not among `versions` are left out.
pub fn list_body(
    rows: &[PromoRow],
    versions: &HashMap<Uuid, VersionRow>,
    offset: usize,
    limit: usize,
) -> Value {
    let all: Vec<Value> = rows
        .iter()
        .filter_map(|p| {
            versions
                .get(&p.bundle_id)
                .map(|v| record_json(v, &p.record))
        })
        .collect();
    let total = all.len();
    let page: Vec<Value> = all.into_iter().skip(offset).take(limit).collect();
    json!({ "promotions": page, "total": total, "offset": offset, "limit": limit })
}

/// One record with the files it placed (`artifacts[]`, `path` = `repo/path`).
pub fn details_json(v: &VersionRow, r: &RecordRow, files: &[PlacedFile]) -> Value {
    let mut body = record_json(v, r);
    body["artifacts"] = files
        .iter()
        .map(|f| {
            json!({
                "path": format!("{}/{}", f.repository_key, f.path),
                "repository_key": f.repository_key,
                "checksum": f.sha256,
                "sha256": f.sha256,
            })
        })
        .collect();
    body
}

/// Split `<repo>/<path>` (a `*rest` capture); `None` without a path.
pub fn split_repo_path(rest: &str) -> Option<(String, String)> {
    let rest = rest.trim_start_matches('/');
    let (repo, path) = rest.split_once('/')?;
    let path = path.trim_matches('/');
    (!repo.is_empty() && !path.is_empty()).then(|| (decode_segment(repo), decode_path(path)))
}

fn decode_path(path: &str) -> String {
    path.split('/')
        .map(decode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

async fn with_versions(
    db: &StorePool,
    rows: Vec<PromoRow>,
    q: &ReadQuery,
) -> Result<(StatusCode, Value), ArtifactoryError> {
    let mut ids: Vec<Uuid> = rows.iter().map(|r| r.bundle_id).collect();
    ids.sort();
    ids.dedup();
    let versions: HashMap<Uuid, VersionRow> = query::versions_by_ids(db, &ids)
        .await?
        .into_iter()
        .map(|v| (v.id, v))
        .collect();
    Ok((
        StatusCode::OK,
        list_body(&rows, &versions, q.offset, q.limit_or(DEFAULT_LIMIT)),
    ))
}

fn respond(answer: Result<(StatusCode, Value), ArtifactoryError>) -> Response {
    match answer {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

fn version_not_found(repo_key: &str, name: &str, version: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!(
        "Release bundle {name}/{version} not found in {repo_key}"
    ))
}

/// The version and its promotion made at `millis` (`404` for either).
async fn one_record(
    state: &SharedState,
    q: &ReadQuery,
    name: &str,
    version: &str,
    millis: &str,
) -> Result<(VersionRow, PromoRow), ArtifactoryError> {
    let repo_key = q.repo_key();
    let version = decode_segment(version);
    let row = query::version(&state.db, &repo_key, name, &version)
        .await?
        .ok_or_else(|| version_not_found(&repo_key, name, &version))?;
    let not_found = || {
        ArtifactoryError::not_found(format!(
            "Promotion record {millis} of {name}/{version} not found"
        ))
    };
    let millis: i64 = millis.parse().map_err(|_| not_found())?;
    let promo = by_millis(&state.db, row.id, millis)
        .await?
        .ok_or_else(not_found)?;
    Ok((row, promo))
}

/// `GET $PR/records/<n>[?project=&limit=&offset=]`.
pub async fn name_records(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let answer = async {
        let rows = by_name(&state.db, &q.repo_key(), &name).await?;
        with_versions(&state.db, rows, &q).await
    }
    .await;
    respond(answer)
}

/// `GET $PR/records/<n>/<v>/<created_millis>`.
pub async fn record_details(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path((name, version, millis)): Path<(String, String, String)>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let answer = async {
        let (row, promo) = one_record(&state, &q, &name, &version, &millis).await?;
        let files = placed_files(&state.db, promo.id).await?;
        Ok((StatusCode::OK, details_json(&row, &promo.record, &files)))
    }
    .await;
    respond(answer)
}

/// `GET $PR/statuses/<n>/<v>/<created_millis>`.
pub async fn record_status(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path((name, version, millis)): Path<(String, String, String)>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let answer = one_record(&state, &q, &name, &version, &millis)
        .await
        .map(|(_, p)| (StatusCode::OK, json!({ "status": p.record.status })));
    respond(answer)
}

/// `GET $PR/release-bundles-by-environment/<stage>[?project=]`: the versions
/// whose latest promotion into the stage completed.
pub async fn by_environment(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path(stage): Path<String>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let stage = decode_segment(&stage);
    let answer = async {
        let repo = q.project.as_deref().map(|p| bundle_repo_key(Some(p)));
        let rows = latest_per_version(by_stage(&state.db, &stage, repo.as_deref()).await?);
        with_versions(&state.db, rows, &q).await
    }
    .await;
    respond(answer)
}

/// `$PR/*rest`: `GET $PR/<repo>/<path>` lists the promotions that placed
/// that file; anything else is not implemented.
pub async fn rest(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    method: Method,
    Path(rest): Path<String>,
    uri: Uri,
) -> Response {
    let target = (method == Method::GET)
        .then(|| split_repo_path(&rest))
        .flatten();
    let Some((repo, path)) = target else {
        return crate::compat::lifecycle::not_implemented(uri).await;
    };
    let q = ReadQuery::parse(uri.query());
    let answer = async {
        let rows = by_file(&state.db, &repo, &path).await?;
        with_versions(&state.db, rows, &q).await
    }
    .await;
    respond(answer)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn version(id: u128, name: &str) -> VersionRow {
        VersionRow {
            id: Uuid::from_u128(id),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: name.into(),
            version: "1".into(),
            status: "COMPLETED".into(),
            release_status: "RELEASED".into(),
            current_stage: Some("PROD".into()),
            draft: false,
            tag: None,
            created_by: "admin".into(),
            created_millis: 0,
        }
    }

    fn promo(id: u128, bundle: u128, millis: i64) -> PromoRow {
        PromoRow {
            id: Uuid::from_u128(id),
            bundle_id: Uuid::from_u128(bundle),
            record: RecordRow {
                environment: "PROD".into(),
                source_environment: None,
                status: "COMPLETED".into(),
                included_repository_keys: vec!["p".into()],
                excluded_repository_keys: vec![],
                created_by: "admin".into(),
                created_millis: millis,
            },
        }
    }

    #[test]
    fn latest_per_version_keeps_the_first_of_each_bundle() {
        let rows = vec![promo(1, 10, 3), promo(2, 11, 2), promo(3, 10, 1)];
        let kept = latest_per_version(rows);
        assert_eq!(
            kept.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![Uuid::from_u128(1), Uuid::from_u128(2)]
        );
    }

    #[test]
    fn list_body_names_the_bundle_and_pages() {
        let versions: HashMap<Uuid, VersionRow> = [(Uuid::from_u128(10), version(10, "a"))]
            .into_iter()
            .collect();
        // the promotion of a version that is gone is left out
        let rows = vec![promo(1, 10, 3), promo(2, 99, 2), promo(3, 10, 1)];
        let b = list_body(&rows, &versions, 0, 10);
        assert_eq!(b["total"], 2);
        assert_eq!(b["promotions"][0]["release_bundle_name"], "a");
        assert_eq!(b["promotions"][0]["created_millis"], 3);
        let b = list_body(&rows, &versions, 1, 10);
        assert_eq!(b["promotions"].as_array().unwrap().len(), 1);
        assert_eq!(b["promotions"][0]["created_millis"], 1);
    }

    #[test]
    fn details_list_the_placed_files_with_repository() {
        let p = promo(1, 10, 5);
        let files = vec![PlacedFile {
            repository_key: "prod".into(),
            path: "a/r.txt".into(),
            sha256: "abc".into(),
        }];
        let j = details_json(&version(10, "a"), &p.record, &files);
        assert_eq!(j["stage"], "PROD");
        assert_eq!(j["environment"], "PROD");
        assert_eq!(j["artifacts"][0]["path"], "prod/a/r.txt");
        assert_eq!(j["artifacts"][0]["checksum"], "abc");
    }

    #[test]
    fn repo_paths_need_a_repository_and_a_path() {
        assert_eq!(
            split_repo_path("prod/a/r%20x.txt"),
            Some(("prod".into(), "a/r x.txt".into()))
        );
        assert_eq!(
            split_repo_path("/prod/a.txt/"),
            Some(("prod".into(), "a.txt".into()))
        );
        assert_eq!(split_repo_path("prod"), None);
        assert_eq!(split_repo_path("prod/"), None);
        assert_eq!(split_repo_path(""), None);
    }

    /// DB-backed: the queries are valid SQL and answer nothing for unknowns.
    #[tokio::test]
    async fn read_queries_run() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        assert!(by_name(&db, "release-bundles-v2", "no-such-bundle-xyz")
            .await
            .unwrap()
            .is_empty());
        assert!(by_millis(&db, Uuid::nil(), 1).await.unwrap().is_none());
        let _ = by_stage(&db, "no-such-stage-xyz", Some("nope"))
            .await
            .unwrap();
        assert!(by_file(&db, "nope", "a.txt").await.unwrap().is_empty());
        assert!(placed_files(&db, Uuid::nil()).await.unwrap().is_empty());
        assert!(query::versions_by_ids(&db, &[Uuid::nil()])
            .await
            .unwrap()
            .is_empty());
        assert!(query::versions_with_file(&db, Some("00"), None, None)
            .await
            .unwrap()
            .is_empty());
    }
}
