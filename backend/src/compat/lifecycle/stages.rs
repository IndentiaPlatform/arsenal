//! Access v2 stages (task 1.2): `GET/POST /access/api/v2/stages`,
//! `GET/PATCH/DELETE /access/api/v2/stages/<name>?project_key=`,
//! `POST /access/api/v2/stages/<name>/rename` (ported from the access wave,
//! plan task 3.8, REQ-ACCESS-054).
//!
//! Stages live in `compat_lc_stages` (migration 800; `none` category from 802).
//! The global `DEV` (promote) and `PROD` (release) are seeded and cannot be
//! deleted (REQ-LIFECYCLE-024). Project stages carry the project key as name
//! prefix and names are unique ignoring case within their scope
//! (REQ-LIFECYCLE-025). A stage lists the repositories whose `environments`
//! name it (REQ-LIFECYCLE-027) and the projects whose lifecycle uses it
//! (REQ-LIFECYCLE-026).

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::AccessError;

const STAGES: &str = "/access/api/v2/stages";

/// The global stages that always exist.
pub const BUILTIN: [&str; 2] = ["DEV", "PROD"];
/// The one release stage of every lifecycle.
pub const RELEASE_STAGE: &str = "PROD";

pub fn routes() -> Router<SharedState> {
    // the platform provider posts to `$STAGES/` (trailing slash)
    let router = Router::new()
        .route(STAGES, get(list).post(create))
        .route(&format!("{STAGES}/"), get(list).post(create))
        .route(
            &format!("{STAGES}/{{name}}"),
            get(get_one).patch(update).delete(remove),
        )
        .route(&format!("{STAGES}/{{name}}/rename"), post(rename));
    // A plain `OPTIONS` answers `200` + `Allow`, as on the access wave's
    // routers (REQ-ACCESS-090).
    crate::compat::platform::options::with_allow(router)
}

/// The body of `POST stages/<name>/rename`: `newName` (the API) or `name`
/// (the UI).
#[derive(Debug, Default, Deserialize)]
pub struct RenameDoc {
    #[serde(rename = "newName", alias = "new_name")]
    pub new_name: Option<String>,
    pub name: Option<String>,
}

/// The new name of a rename: valid, with the project prefix, and not a
/// built-in stage.
pub fn check_rename(row: &StageRow, doc: RenameDoc) -> Result<String, AccessError> {
    if row.project_key.is_none() && BUILTIN.contains(&row.name.as_str()) {
        return Err(bad(format!(
            "The built-in stage '{}' cannot be renamed",
            row.name
        )));
    }
    let new_name = doc.new_name.or(doc.name).unwrap_or_default();
    // Same name and prefix rules as a create.
    row_from_create(StageDoc {
        name: Some(new_name.clone()),
        scope: Some(row.scope().into()),
        project_key: row.project_key.clone(),
        category: Some("promote".into()),
    })?;
    Ok(new_name)
}

async fn rename(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(name): Path<String>,
    Query(q): Query<StageQuery>,
    body: Bytes,
) -> Result<Response, AccessError> {
    let mut row = found(&state.db, &name, &q).await?;
    let new_name = check_rename(&row, parse(&body)?)?;
    if !new_name.eq_ignore_ascii_case(&row.name) {
        let taken: bool = arsenal_store::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM compat_lc_stages \
             WHERE lower(name) = lower($1) AND project_key IS NOT DISTINCT FROM $2)",
        )
        .bind(&new_name)
        .bind(&row.project_key)
        .fetch_one(&state.db)
        .await
        .map_err(db_err)?;
        if taken {
            return Err(AccessError::new(
                StatusCode::CONFLICT,
                format!("Stage '{new_name}' already exists"),
            ));
        }
    }
    arsenal_store::query(
        "UPDATE compat_lc_stages SET name = $3, updated_at = now() \
         WHERE name = $1 AND project_key IS NOT DISTINCT FROM $2",
    )
    .bind(&row.name)
    .bind(&row.project_key)
    .bind(&new_name)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    row.name = new_name;
    Ok(Json(render(&state.db, &row).await?).into_response())
}

/// A stored stage.
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct StageRow {
    pub name: String,
    pub project_key: Option<String>,
    pub category: String,
}

impl StageRow {
    pub fn scope(&self) -> &'static str {
        if self.project_key.is_some() {
            "project"
        } else {
            "global"
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct StageQuery {
    pub project_key: Option<String>,
}

impl StageQuery {
    fn key(&self) -> Option<&str> {
        self.project_key.as_deref().filter(|k| !k.is_empty())
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct StageDoc {
    pub name: Option<String>,
    pub scope: Option<String>,
    pub project_key: Option<String>,
    pub category: Option<String>,
}

pub(crate) fn bad(message: impl Into<String>) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

pub(crate) fn db_err(e: arsenal_store::Error) -> AccessError {
    tracing::error!("compat stages: {e}");
    AccessError::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

fn stage_not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Stage '{name}' was not found"),
    )
}

/// Categories a client may give a stage it creates or patches. `release` is
/// reserved for the built-in `PROD`.
pub fn validate_category(category: &str) -> Result<(), AccessError> {
    match category {
        "promote" | "none" => Ok(()),
        "release" => Err(bad(format!(
            "Only the '{RELEASE_STAGE}' stage can have the 'release' category"
        ))),
        other => Err(bad(format!(
            "Invalid category '{other}': must be 'promote' or 'none'"
        ))),
    }
}

/// Validate a create document into a row (pure; existence of the project and
/// uniqueness are checked against the database afterwards).
pub fn row_from_create(doc: StageDoc) -> Result<StageRow, AccessError> {
    let name = doc.name.unwrap_or_default();
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(bad(format!(
            "Invalid stage name '{name}': use letters, digits, '-' and '_' (1-64 characters)"
        )));
    }
    let project_key = doc.project_key.filter(|k| !k.is_empty());
    // the platform provider sends `"scope": ""` when the HCL leaves it out
    let scope = doc.scope.filter(|s| !s.is_empty()).unwrap_or_else(|| {
        if project_key.is_some() {
            "project".into()
        } else {
            "global".into()
        }
    });
    let project_key = match (scope.as_str(), project_key) {
        ("global", None) => None,
        ("global", Some(_)) => return Err(bad("A global stage cannot have a project_key")),
        ("project", None) => return Err(bad("project_key is required for a project stage")),
        ("project", Some(k)) => {
            if !name.starts_with(&format!("{k}-")) {
                return Err(bad(format!(
                    "A project stage name must start with the project key prefix '{k}-'"
                )));
            }
            Some(k)
        }
        (other, _) => {
            return Err(bad(format!(
                "Invalid scope '{other}': must be 'global' or 'project'"
            )))
        }
    };
    let category = doc.category.unwrap_or_else(|| "promote".into());
    validate_category(&category)?;
    Ok(StageRow {
        name,
        project_key,
        category,
    })
}

/// The Access JSON of a stage.
pub fn stage_json(row: &StageRow, repositories: &[String], used_in: &[String]) -> Value {
    let mut v = json!({
        "name": row.name,
        "scope": row.scope(),
        "category": row.category,
        "repositories": repositories,
        "total_repository_count": repositories.len(),
        "used_in_lifecycles": used_in,
    });
    if let Some(k) = &row.project_key {
        v["project_key"] = json!(k);
    }
    v
}

/// The stage `name` as seen from `project_key`: the project's own stage, else
/// the global one (case-insensitive).
pub async fn resolve(
    db: &StorePool,
    name: &str,
    project_key: Option<&str>,
) -> Result<Option<StageRow>, AccessError> {
    arsenal_store::query_as::<_, StageRow>(
        "SELECT name, project_key, category FROM compat_lc_stages \
         WHERE lower(name) = lower($1) AND (project_key IS NULL OR project_key = $2) \
         ORDER BY project_key NULLS LAST LIMIT 1",
    )
    .bind(name)
    .bind(project_key)
    .fetch_optional(db)
    .await
    .map_err(db_err)
}

/// Keys of the repositories whose `environments` name the stage.
async fn repositories_of(db: &StorePool, name: &str) -> Result<Vec<String>, AccessError> {
    arsenal_store::query_scalar::<_, String>(
        "SELECT r.key FROM repositories r JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE c.config->'environments' ? $1 ORDER BY r.key",
    )
    .bind(name)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

/// Project keys whose stored lifecycle has the stage among its promote stages.
pub async fn used_in_lifecycles(
    db: &StorePool,
    row: &StageRow,
) -> Result<Vec<String>, AccessError> {
    arsenal_store::query_scalar::<_, String>(
        "SELECT project_key FROM compat_lc_lifecycles \
         WHERE project_key <> '' AND lower($1) = ANY (SELECT lower(s) FROM unnest(promote_stages) s) \
           AND ($2::text IS NULL OR project_key = $2) \
         ORDER BY project_key",
    )
    .bind(&row.name)
    .bind(&row.project_key)
    .fetch_all(db)
    .await
    .map_err(db_err)
}

async fn render(db: &StorePool, row: &StageRow) -> Result<Value, AccessError> {
    let repos = repositories_of(db, &row.name).await?;
    let used = used_in_lifecycles(db, row).await?;
    Ok(stage_json(row, &repos, &used))
}

/// `404` unless the project exists.
pub async fn require_project(db: &StorePool, key: &str) -> Result<(), AccessError> {
    match super::projects::load(db, key).await? {
        Some(_) => Ok(()),
        None => Err(AccessError::new(
            StatusCode::NOT_FOUND,
            format!("Project '{key}' was not found"),
        )),
    }
}

/// Insert a stage; `409` when the name exists (ignoring case) in its scope.
pub async fn insert(db: &StorePool, row: &StageRow) -> Result<(), AccessError> {
    let inserted = arsenal_store::query(
        "INSERT INTO compat_lc_stages (name, project_key, category) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
    )
    .bind(&row.name)
    .bind(&row.project_key)
    .bind(&row.category)
    .execute(db)
    .await
    .map_err(db_err)?
    .rows_affected();
    if inserted == 0 {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Stage '{}' already exists", row.name),
        ));
    }
    Ok(())
}

fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, AccessError> {
    serde_json::from_slice(body).map_err(|e| bad(format!("Invalid JSON: {e}")))
}

async fn list(
    State(state): State<SharedState>,
    _: CompatUser,
    Query(q): Query<StageQuery>,
) -> Result<Response, AccessError> {
    if let Some(k) = q.key() {
        require_project(&state.db, k).await?;
    }
    let rows = arsenal_store::query_as::<_, StageRow>(
        "SELECT name, project_key, category FROM compat_lc_stages \
         WHERE project_key IS NULL OR project_key = $1 \
         ORDER BY project_key NULLS FIRST, created_at, name",
    )
    .bind(q.key())
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(render(&state.db, row).await?);
    }
    Ok(Json(out).into_response())
}

async fn create(
    State(state): State<SharedState>,
    _: CompatAdmin,
    body: axum::body::Bytes,
) -> Result<Response, AccessError> {
    let row = row_from_create(parse(&body)?)?;
    if let Some(k) = &row.project_key {
        require_project(&state.db, k).await?;
    }
    insert(&state.db, &row).await?;
    Ok((StatusCode::CREATED, Json(render(&state.db, &row).await?)).into_response())
}

async fn found(db: &StorePool, name: &str, q: &StageQuery) -> Result<StageRow, AccessError> {
    resolve(db, name, q.key())
        .await?
        .ok_or_else(|| stage_not_found(name))
}

async fn get_one(
    State(state): State<SharedState>,
    _: CompatUser,
    Path(name): Path<String>,
    Query(q): Query<StageQuery>,
) -> Result<Response, AccessError> {
    let row = found(&state.db, &name, &q).await?;
    Ok(Json(render(&state.db, &row).await?).into_response())
}

#[derive(Debug, Default, Deserialize)]
struct PatchDoc {
    category: Option<String>,
}

/// Whether a stage may move to `category`: built-ins keep theirs, and a stage
/// a lifecycle uses must stay a promote stage.
pub fn check_patch(row: &StageRow, category: &str, in_use: bool) -> Result<(), AccessError> {
    validate_category(category)?;
    if row.project_key.is_none() && BUILTIN.contains(&row.name.as_str()) && category != row.category
    {
        return Err(bad(format!(
            "The category of the built-in stage '{}' cannot change",
            row.name
        )));
    }
    if in_use && category != "promote" {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!(
                "Stage '{}' is used in a lifecycle and must stay a promote stage",
                row.name
            ),
        ));
    }
    Ok(())
}

async fn update(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(name): Path<String>,
    Query(q): Query<StageQuery>,
    body: axum::body::Bytes,
) -> Result<Response, AccessError> {
    let doc: PatchDoc = parse(&body)?;
    let mut row = found(&state.db, &name, &q).await?;
    if let Some(category) = doc.category {
        let in_use = !used_in_lifecycles(&state.db, &row).await?.is_empty();
        check_patch(&row, &category, in_use)?;
        arsenal_store::query(
            "UPDATE compat_lc_stages SET category = $3, updated_at = now() \
             WHERE name = $1 AND project_key IS NOT DISTINCT FROM $2",
        )
        .bind(&row.name)
        .bind(&row.project_key)
        .bind(&category)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
        row.category = category;
    }
    Ok(Json(render(&state.db, &row).await?).into_response())
}

/// Whether a stage may be deleted.
pub fn check_delete(row: &StageRow, used_in: &[String]) -> Result<(), AccessError> {
    if row.project_key.is_none() && BUILTIN.contains(&row.name.as_str()) {
        return Err(bad(format!(
            "The built-in stage '{}' cannot be deleted",
            row.name
        )));
    }
    if !used_in.is_empty() {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!(
                "Stage '{}' is used in the lifecycle of: {}",
                row.name,
                used_in.join(", ")
            ),
        ));
    }
    Ok(())
}

async fn remove(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(name): Path<String>,
    Query(q): Query<StageQuery>,
) -> Result<Response, AccessError> {
    let row = found(&state.db, &name, &q).await?;
    check_delete(&row, &used_in_lifecycles(&state.db, &row).await?)?;
    arsenal_store::query(
        "DELETE FROM compat_lc_stages WHERE name = $1 AND project_key IS NOT DISTINCT FROM $2",
    )
    .bind(&row.name)
    .bind(&row.project_key)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn options_on_the_rename_route_answers_allow_post() {
        use tower::ServiceExt;
        let app = routes().with_state(crate::compat::tests::test_state());
        let res = app
            .oneshot(
                axum::http::Request::builder()
                    .method("OPTIONS")
                    .uri("/access/api/v2/stages/epdeepzz/rename")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let allow = res.headers()[axum::http::header::ALLOW].to_str().unwrap();
        assert!(allow.contains("POST"), "{allow}");
    }

    fn stage_row(name: &str, key: Option<&str>) -> StageRow {
        StageRow {
            name: name.into(),
            project_key: key.map(str::to_string),
            category: "promote".into(),
        }
    }

    fn rename_to(name: &str) -> RenameDoc {
        RenameDoc {
            new_name: Some(name.into()),
            name: None,
        }
    }

    #[test]
    fn builtins_cannot_be_renamed() {
        for name in BUILTIN {
            assert!(check_rename(&stage_row(name, None), rename_to("other")).is_err());
        }
    }

    #[test]
    fn rename_takes_new_name_or_name() {
        let r = stage_row("qa", None);
        assert_eq!(check_rename(&r, rename_to("qa2")).unwrap(), "qa2");
        let ui = RenameDoc {
            new_name: None,
            name: Some("qa3".into()),
        };
        assert_eq!(check_rename(&r, ui).unwrap(), "qa3");
        assert!(check_rename(&r, RenameDoc::default()).is_err());
        let parsed: RenameDoc = parse(br#"{"newName":"qa4"}"#).unwrap();
        assert_eq!(check_rename(&r, parsed).unwrap(), "qa4");
        // a project stage keeps its prefix
        let p = stage_row("p1-qa", Some("p1"));
        assert!(check_rename(&p, rename_to("qa2")).is_err());
        assert_eq!(check_rename(&p, rename_to("p1-qa2")).unwrap(), "p1-qa2");
    }

    fn doc(name: &str, scope: Option<&str>, key: Option<&str>, cat: Option<&str>) -> StageDoc {
        StageDoc {
            name: Some(name.into()),
            scope: scope.map(str::to_string),
            project_key: key.map(str::to_string),
            category: cat.map(str::to_string),
        }
    }

    fn status(r: Result<StageRow, AccessError>) -> StatusCode {
        r.unwrap_err().status
    }

    #[test]
    fn project_stages_need_the_key_prefix() {
        assert_eq!(
            status(row_from_create(doc(
                "qa",
                Some("project"),
                Some("p1"),
                None
            ))),
            StatusCode::BAD_REQUEST
        );
        let row = row_from_create(doc("p1-qa", Some("project"), Some("p1"), None)).unwrap();
        assert_eq!(row.project_key.as_deref(), Some("p1"));
        assert_eq!(row.category, "promote");
        assert_eq!(row.scope(), "project");
        // scope defaults from project_key
        assert_eq!(
            row_from_create(doc("p1-qa", None, Some("p1"), None))
                .unwrap()
                .scope(),
            "project"
        );
        // ... also when the provider sends an empty scope
        assert_eq!(
            row_from_create(doc("p1-qa", Some(""), Some("p1"), None))
                .unwrap()
                .scope(),
            "project"
        );
    }

    #[test]
    fn scope_name_and_category_are_validated() {
        for bad_doc in [
            doc("", None, None, None),
            doc("a b", None, None, None),
            doc("qa", Some("project"), None, None),
            doc("qa", Some("global"), Some("p1"), None),
            doc("qa", Some("galaxy"), None, None),
            doc("qa", None, None, Some("release")),
            doc("qa", None, None, Some("weird")),
        ] {
            assert_eq!(status(row_from_create(bad_doc)), StatusCode::BAD_REQUEST);
        }
        let g = row_from_create(doc("QA", None, None, Some("none"))).unwrap();
        assert_eq!(g.scope(), "global");
        assert_eq!(g.category, "none");
    }

    #[test]
    fn json_lists_repositories_and_lifecycles() {
        let row = StageRow {
            name: "p1-qa".into(),
            project_key: Some("p1".into()),
            category: "promote".into(),
        };
        let v = stage_json(&row, &["r1".into()], &["p1".into()]);
        assert_eq!(v["scope"], "project");
        assert_eq!(v["project_key"], "p1");
        assert_eq!(v["repositories"], json!(["r1"]));
        assert_eq!(v["total_repository_count"], 1);
        assert_eq!(v["used_in_lifecycles"], json!(["p1"]));
        let global = StageRow {
            name: "DEV".into(),
            project_key: None,
            category: "promote".into(),
        };
        let v = stage_json(&global, &[], &[]);
        assert_eq!(v["scope"], "global");
        assert!(v.get("project_key").is_none());
        assert_eq!(v["total_repository_count"], 0);
    }

    #[test]
    fn builtins_and_used_stages_are_protected() {
        let prod = StageRow {
            name: "PROD".into(),
            project_key: None,
            category: "release".into(),
        };
        assert_eq!(
            check_delete(&prod, &[]).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            check_patch(&prod, "none", false).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        let qa = StageRow {
            name: "p1-qa".into(),
            project_key: Some("p1".into()),
            category: "promote".into(),
        };
        assert!(check_delete(&qa, &[]).is_ok());
        assert_eq!(
            check_delete(&qa, &["p1".into()]).unwrap_err().status,
            StatusCode::CONFLICT
        );
        assert!(check_patch(&qa, "none", false).is_ok());
        assert!(check_patch(&qa, "promote", true).is_ok());
        assert_eq!(
            check_patch(&qa, "none", true).unwrap_err().status,
            StatusCode::CONFLICT
        );
    }

    #[tokio::test]
    async fn stages_resolve_per_scope_and_conflict_ignoring_case() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let key = format!("s{}", &suffix[..10]);
        let row = row_from_create(doc(&format!("{key}-qa"), None, Some(&key), None)).unwrap();
        insert(&db, &row).await.unwrap();
        let upper = StageRow {
            name: format!("{key}-QA"),
            ..row.clone()
        };
        assert_eq!(
            insert(&db, &upper).await.unwrap_err().status,
            StatusCode::CONFLICT
        );
        assert_eq!(
            resolve(&db, &upper.name, Some(&key)).await.unwrap(),
            Some(row.clone())
        );
        assert_eq!(resolve(&db, &row.name, None).await.unwrap(), None);
        let dev = resolve(&db, "dev", Some(&key)).await.unwrap().unwrap();
        assert_eq!((dev.name.as_str(), dev.scope()), ("DEV", "global"));

        arsenal_store::query(
            "INSERT INTO compat_lc_lifecycles (project_key, promote_stages) VALUES ($1, $2)",
        )
        .bind(&key)
        .bind(vec![upper.name.clone()])
        .execute(&db)
        .await
        .unwrap();
        assert_eq!(
            used_in_lifecycles(&db, &row).await.unwrap(),
            vec![key.clone()]
        );
        arsenal_store::query("DELETE FROM compat_lc_lifecycles WHERE project_key = $1")
            .bind(&key)
            .execute(&db)
            .await
            .unwrap();
        arsenal_store::query("DELETE FROM compat_lc_stages WHERE project_key = $1")
            .bind(&key)
            .execute(&db)
            .await
            .unwrap();
    }
}
