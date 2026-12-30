//! Access v2 lifecycle (task 1.3): `GET/PATCH /access/api/v2/lifecycle?project_key=`.
//!
//! A lifecycle is the ordered list of `promote` stages of a project followed
//! by the release stage `PROD`. Only the promote stages are stored
//! (`compat_lc_lifecycles`, `''` = global); no row means the default `[DEV]`
//! (REQ-LIFECYCLE-024/026). [`lifecycle_order`] is the one place that turns
//! the stored list into the ordered stages, shared with promotion and the UI
//! reads.

use arsenal_store::StorePool;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::stages::{bad, db_err, require_project, resolve, StageQuery, StageRow, RELEASE_STAGE};
use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::AccessError;

const LIFECYCLE: &str = "/access/api/v2/lifecycle";

/// The promote stages of a project without a stored lifecycle.
pub const DEFAULT_PROMOTE: [&str; 1] = ["DEV"];

pub fn routes() -> Router<SharedState> {
    // the platform provider and REQ-TF-117 spell it with a trailing slash
    Router::new()
        .route(LIFECYCLE, get(get_lifecycle).patch(patch_lifecycle))
        .route(
            &format!("{LIFECYCLE}/"),
            get(get_lifecycle).patch(patch_lifecycle),
        )
}

/// One stage of a lifecycle, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleStage {
    pub name: String,
    pub scope: &'static str,
    pub category: &'static str,
}

/// The ordered stages: the promote stages as given (resolved names), then the
/// release stage `PROD`.
pub fn lifecycle_order(promote: &[StageRow]) -> Vec<LifecycleStage> {
    promote
        .iter()
        .map(|s| LifecycleStage {
            name: s.name.clone(),
            scope: s.scope(),
            category: "promote",
        })
        .chain(std::iter::once(LifecycleStage {
            name: RELEASE_STAGE.into(),
            scope: "global",
            category: "release",
        }))
        .collect()
}

/// The Access JSON of a lifecycle.
pub fn lifecycle_json(stages: &[LifecycleStage]) -> Value {
    let pick = |cat: &str| -> Vec<Value> {
        stages
            .iter()
            .filter(|s| s.category == cat)
            .map(|s| json!({ "name": s.name, "scope": s.scope }))
            .collect()
    };
    json!({
        "release_stage": RELEASE_STAGE,
        "categories": [
            { "category": "promote", "stages": pick("promote") },
            { "category": "release", "stages": pick("release") },
        ],
    })
}

/// Check the resolved promote stages: each must exist, be a promote stage,
/// and appear once.
pub fn check_promote(
    given: &[String],
    resolved: &[Option<StageRow>],
) -> Result<Vec<StageRow>, AccessError> {
    let mut out: Vec<StageRow> = Vec::with_capacity(given.len());
    for (name, row) in given.iter().zip(resolved) {
        let row = row
            .clone()
            .ok_or_else(|| bad(format!("Stage '{name}' does not exist")))?;
        if row.category != "promote" {
            return Err(bad(format!(
                "Stage '{}' has category '{}' and cannot be a promote stage",
                row.name, row.category
            )));
        }
        if out.iter().any(|s| s.name == row.name) {
            return Err(bad(format!("Stage '{}' is listed twice", row.name)));
        }
        out.push(row);
    }
    Ok(out)
}

/// The stored promote stage names of a project (`None` = global), or the
/// default.
pub async fn promote_names(db: &StorePool, key: Option<&str>) -> Result<Vec<String>, AccessError> {
    let stored: Option<Vec<String>> = arsenal_store::query_scalar(
        "SELECT promote_stages FROM compat_lc_lifecycles WHERE project_key = $1",
    )
    .bind(key.unwrap_or(""))
    .fetch_optional(db)
    .await
    .map_err(db_err)?;
    Ok(stored.unwrap_or_else(|| DEFAULT_PROMOTE.iter().map(|s| s.to_string()).collect()))
}

/// The ordered stages of a project's lifecycle. Stored names that no longer
/// resolve are skipped.
pub async fn load(db: &StorePool, key: Option<&str>) -> Result<Vec<LifecycleStage>, AccessError> {
    let mut rows = Vec::new();
    for name in promote_names(db, key).await? {
        if let Some(row) = resolve(db, &name, key).await? {
            rows.push(row);
        }
    }
    Ok(lifecycle_order(&rows))
}

async fn get_lifecycle(
    State(state): State<SharedState>,
    _: CompatUser,
    Query(q): Query<StageQuery>,
) -> Result<Response, AccessError> {
    let key = q.project_key.as_deref().filter(|k| !k.is_empty());
    if let Some(k) = key {
        require_project(&state.db, k).await?;
    }
    Ok(Json(lifecycle_json(&load(&state.db, key).await?)).into_response())
}

#[derive(Debug, Deserialize)]
struct PatchDoc {
    promote_stages: Option<Vec<String>>,
}

async fn patch_lifecycle(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Query(q): Query<StageQuery>,
    body: axum::body::Bytes,
) -> Result<Response, AccessError> {
    let key = q.project_key.as_deref().filter(|k| !k.is_empty());
    if let Some(k) = key {
        require_project(&state.db, k).await?;
    }
    let doc: PatchDoc =
        serde_json::from_slice(&body).map_err(|e| bad(format!("Invalid JSON: {e}")))?;
    let given = doc
        .promote_stages
        .ok_or_else(|| bad("promote_stages is required"))?;
    let mut resolved = Vec::with_capacity(given.len());
    for name in &given {
        resolved.push(resolve(&state.db, name, key).await?);
    }
    let rows = check_promote(&given, &resolved)?;
    let names: Vec<String> = rows.iter().map(|r| r.name.clone()).collect();
    arsenal_store::query(
        "INSERT INTO compat_lc_lifecycles (project_key, promote_stages) VALUES ($1, $2) \
         ON CONFLICT (project_key) DO UPDATE SET promote_stages = EXCLUDED.promote_stages, \
         updated_at = now()",
    )
    .bind(key.unwrap_or(""))
    .bind(&names)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok((
        StatusCode::OK,
        Json(lifecycle_json(&lifecycle_order(&rows))),
    )
        .into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn stage(name: &str, key: Option<&str>, cat: &str) -> StageRow {
        StageRow {
            name: name.into(),
            project_key: key.map(str::to_string),
            category: cat.into(),
        }
    }

    fn names(v: &Value, cat: &str) -> Vec<String> {
        v["categories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["category"] == cat)
            .unwrap()["stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn order_keeps_promote_order_and_ends_in_prod() {
        let rows = [
            stage("p-qa", Some("p"), "promote"),
            stage("DEV", None, "promote"),
        ];
        let order = lifecycle_order(&rows);
        assert_eq!(
            order.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["p-qa", "DEV", "PROD"]
        );
        let v = lifecycle_json(&order);
        assert_eq!(v["release_stage"], "PROD");
        assert_eq!(names(&v, "promote"), ["p-qa", "DEV"]);
        assert_eq!(names(&v, "release"), ["PROD"]);
        assert_eq!(v["categories"][0]["stages"][0]["scope"], "project");
        let empty = lifecycle_json(&lifecycle_order(&[]));
        assert!(names(&empty, "promote").is_empty());
    }

    #[test]
    fn promote_stages_must_exist_be_promote_and_be_unique() {
        let qa = stage("p-qa", Some("p"), "promote");
        let given = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            check_promote(&given(&["p-qa"]), &[Some(qa.clone())]).unwrap(),
            vec![qa.clone()]
        );
        for (g, r) in [
            (given(&["nope"]), vec![None]),
            (given(&["PROD"]), vec![Some(stage("PROD", None, "release"))]),
            (given(&["x"]), vec![Some(stage("x", None, "none"))]),
            (
                given(&["p-qa", "P-QA"]),
                vec![Some(qa.clone()), Some(qa.clone())],
            ),
        ] {
            assert_eq!(
                check_promote(&g, &r).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[tokio::test]
    async fn global_default_is_dev_then_prod() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let key = format!("l{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        let order = load(&db, Some(&key)).await.unwrap();
        assert_eq!(
            order.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["DEV", "PROD"]
        );
    }
}
