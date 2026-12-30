//! Build relations of release bundles (task 6.2, REQ-LIFECYCLE-047, 055):
//!
//! - `GET $RB/relations/builds/<build>[?project=]`: `release_bundle_names[]`
//!   of the live versions holding a file that build brought (`build_refs`);
//! - `GET $RB/builds/<build>/<number>/<started>`: the published build-info
//!   whose `started` is the instant `<started>` names (ISO-8601 with a zone;
//!   the same instant written with `Z` matches, epoch millis or another
//!   instant answer `404` "Build not found, ..."), as `{is_manifest_applied,
//!   modules[]}` with each artifact/dependency located in the readable local
//!   repositories by checksum.
//!
//! `internal/build/keys/<n>/<v>` is in [`super::ui`].

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::Uri,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use super::sources::{candidates, pick_location};
use super::store;
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::builds::{parse_started, ArtifactRef};
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::repo::bundle_repo_key;

/// The repository key Artifactory reports build-info under.
pub const BUILD_INFO_REPO: &str = "artifactory-build-info";

/// The build routes under one prefix.
pub fn routes(prefix: &str) -> Router<SharedState> {
    Router::new()
        .route(
            &format!("{prefix}/relations/builds/{{build}}"),
            get(relations),
        )
        .route(
            &format!("{prefix}/builds/{{build}}/{{number}}/{{started}}"),
            get(build),
        )
}

// ---------------------------------------------------------------------------
// Pure

/// The `?project=` of a query string.
fn project_of(query: Option<&str>) -> Option<String> {
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .find(|(k, v)| k == "project" && !v.trim().is_empty())
        .map(|(_, v)| v.trim().to_string())
}

/// Whether path segment `started` names the instant `stored`. Only an
/// ISO-8601 timestamp with a zone parses; epoch millis never match.
pub fn started_matches(started: &str, stored: DateTime<Utc>) -> bool {
    parse_started(started.trim()).is_some_and(|t| t.with_timezone(&Utc) == stored)
}

/// The `404` of an unknown build.
pub fn build_not_found(name: &str, number: &str, started: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!(
        "Build not found, name: {name}, number: {number}, repository: {BUILD_INFO_REPO}, \
         started: {started}"
    ))
}

fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The reference of one module artifact or dependency entry.
pub fn entry_ref(module: Option<&str>, e: &Value) -> Option<ArtifactRef> {
    let path = text(e, "path").map(|p| p.trim_matches('/').to_string());
    let name = text(e, "name").or_else(|| text(e, "id")).or_else(|| {
        path.as_deref()
            .map(|p| p.rsplit('/').next().unwrap_or(p).into())
    })?;
    Some(ArtifactRef {
        module: module.map(str::to_string),
        name,
        path,
        repo: text(e, "originalDeploymentRepo"),
        sha1: text(e, "sha1").map(|x| x.to_ascii_lowercase()),
        sha256: text(e, "sha256").map(|x| x.to_ascii_lowercase()),
    })
}

/// A build entry located in a repository.
#[derive(Debug, Clone, PartialEq)]
pub struct Located {
    pub name: String,
    pub repo: String,
    pub path: String,
    pub package_type: String,
    pub sha256: String,
    pub size: i64,
    pub properties: Vec<(String, String)>,
}

/// One located entry as the build read lists it.
pub fn located_entry(l: &Located) -> Value {
    let properties: Vec<Value> = l
        .properties
        .iter()
        .map(|(k, v)| json!({ "key": k, "value": v }))
        .collect();
    json!({
        "name": l.name,
        "path": format!("{}/{}", l.repo, l.path),
        "package_type": l.package_type,
        "checksum": l.sha256,
        "source_repository_key": l.repo,
        "size": l.size,
        "properties": properties,
    })
}

/// One module: what was located of `artifacts_total` / `dependencies_total`.
pub fn module_entry(
    module: &Value,
    artifacts: &[Located],
    artifacts_total: usize,
    dependencies: &[Located],
    dependencies_total: usize,
) -> Value {
    json!({
        "id": text(module, "id").unwrap_or_default(),
        "type": text(module, "type").unwrap_or_else(|| "generic".into()),
        "artifacts_included": artifacts.len(),
        "artifacts_total": artifacts_total,
        "dependencies_included": dependencies.len(),
        "dependencies_total": dependencies_total,
        "artifacts": artifacts.iter().map(located_entry).collect::<Vec<_>>(),
        "dependencies": dependencies.iter().map(located_entry).collect::<Vec<_>>(),
    })
}

/// The `(module, entries)` of key `kind` (`artifacts`/`dependencies`).
pub fn module_refs(module: &Value, kind: &str) -> Vec<ArtifactRef> {
    let id = text(module, "id");
    module
        .get(kind)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| entry_ref(id.as_deref(), e))
        .collect()
}

// ---------------------------------------------------------------------------
// Handlers

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    crate::error::AppError::Database(e.to_string()).into()
}

/// The names of the live versions of `repo_key` holding a file of `build`.
async fn bundle_names(
    db: &StorePool,
    repo_key: &str,
    build: &str,
) -> arsenal_store::Result<Vec<String>> {
    arsenal_store::query_scalar(
        "SELECT DISTINCT b.name FROM compat_lc_bundles b \
         WHERE b.deleted_at IS NULL AND b.repository_key = $1 AND EXISTS ( \
           SELECT 1 FROM compat_lc_bundle_artifacts a WHERE a.bundle_id = b.id \
           AND a.build_refs @> jsonb_build_array(jsonb_build_object('name', $2::text))) \
         ORDER BY b.name",
    )
    .bind(repo_key)
    .bind(build)
    .fetch_all(db)
    .await
}

/// `GET $RB/relations/builds/<build>`.
async fn relations(
    State(s): State<SharedState>,
    CompatUser(_u): CompatUser,
    Path(build): Path<String>,
    uri: Uri,
) -> Response {
    let repo_key = bundle_repo_key(project_of(uri.query()).as_deref());
    match bundle_names(&s.db, &repo_key, &build).await {
        Ok(names) => Json(json!({ "release_bundle_names": names })).into_response(),
        Err(e) => db_err(e).into_response(),
    }
}

/// Locate `a` in a readable local repository, with its size and properties.
async fn locate(
    s: &SharedState,
    user: &AuthExtension,
    a: &ArtifactRef,
) -> Result<Option<Located>, ArtifactoryError> {
    let found = candidates(s, user, a).await?;
    let Some((repo, path)) = pick_location(a, &found) else {
        return Ok(None);
    };
    let Some(file) = store::source_file(&s.db, &repo, &path)
        .await
        .map_err(ArtifactoryError::from)?
    else {
        return Ok(None);
    };
    let properties: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT key, value FROM compat_properties WHERE repository_id = $1 AND path = $2 \
         ORDER BY key, created_at, value",
    )
    .bind(file.repository_id)
    .bind(&file.path)
    .fetch_all(&s.db)
    .await
    .map_err(db_err)?;
    Ok(Some(Located {
        name: a.name.clone(),
        repo,
        path,
        package_type: file.package_type,
        sha256: file.sha256,
        size: file.size,
        properties,
    }))
}

async fn locate_all(
    s: &SharedState,
    user: &AuthExtension,
    refs: &[ArtifactRef],
) -> Result<Vec<Located>, ArtifactoryError> {
    let mut out = Vec::with_capacity(refs.len());
    for a in refs {
        if let Some(l) = locate(s, user, a).await? {
            out.push(l);
        }
    }
    Ok(out)
}

/// `GET $RB/builds/<build>/<number>/<started>`.
async fn build(
    State(s): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((name, number, started)): Path<(String, String, String)>,
) -> Response {
    let answer = async {
        let row: Option<(DateTime<Utc>, Value)> = arsenal_store::query_as(
            "SELECT started, body FROM compat_build_info WHERE name = $1 AND number = $2",
        )
        .bind(&name)
        .bind(&number)
        .fetch_optional(&s.db)
        .await
        .map_err(db_err)?;
        let body = match row {
            Some((stored, body)) if started_matches(&started, stored) => body,
            _ => return Err(build_not_found(&name, &number, &started)),
        };
        let mut modules = Vec::new();
        for m in body
            .get("modules")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let arts = module_refs(m, "artifacts");
            let deps = module_refs(m, "dependencies");
            let a = locate_all(&s, &user, &arts).await?;
            let d = locate_all(&s, &user, &deps).await?;
            modules.push(module_entry(m, &a, arts.len(), &d, deps.len()));
        }
        Ok(json!({ "is_manifest_applied": false, "modules": modules }))
    };
    match answer.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 25, 10, 0, 0).unwrap()
    }

    #[test]
    fn started_matches_the_same_instant_only() {
        assert!(started_matches("2026-11-25T10:00:00.000+0000", t()));
        assert!(started_matches("2026-11-25T10:00:00.000Z", t()));
        assert!(started_matches("2026-11-25T11:00:00.000+0100", t()));
        assert!(!started_matches("2026-11-25T10:00:00.000+0100", t()));
        assert!(!started_matches("2026-11-25T10:00:01.000+0000", t()));
        assert!(!started_matches(&t().timestamp_millis().to_string(), t()));
        assert!(!started_matches("", t()));
    }

    #[test]
    fn not_found_names_the_build() {
        let e = build_not_found("b", "1", "x");
        let r = e.into_response();
        assert_eq!(r.status(), axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn project_query() {
        assert_eq!(project_of(Some("project=p1")), Some("p1".into()));
        assert_eq!(project_of(Some("project=")), None);
        assert_eq!(project_of(None), None);
    }

    #[test]
    fn module_refs_read_artifacts_and_dependencies() {
        let m = json!({"id": "m", "artifacts": [
            {"name": "app.txt", "path": "/bin/app.txt", "sha256": "AB", "sha1": "CD"},
            {"path": "lib/x.jar"},
            {"type": "txt"}
        ], "dependencies": [{"id": "g:a:1", "sha1": "ee"}]});
        let a = module_refs(&m, "artifacts");
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].path.as_deref(), Some("bin/app.txt"));
        assert_eq!(a[0].sha256.as_deref(), Some("ab"));
        assert_eq!(a[0].module.as_deref(), Some("m"));
        assert_eq!(a[1].name, "x.jar");
        let d = module_refs(&m, "dependencies");
        assert_eq!(d[0].name, "g:a:1");
        assert!(module_refs(&json!({}), "artifacts").is_empty());
    }

    #[test]
    fn module_entry_counts_and_shapes() {
        let l = Located {
            name: "app.txt".into(),
            repo: "r".into(),
            path: "bin/app.txt".into(),
            package_type: "generic".into(),
            sha256: "ab".into(),
            size: 3,
            properties: vec![("k".into(), "v".into())],
        };
        let v = module_entry(&json!({"id": "m"}), std::slice::from_ref(&l), 2, &[], 0);
        assert_eq!(v["id"], "m");
        assert_eq!(v["type"], "generic");
        assert_eq!(v["artifacts_included"], 1);
        assert_eq!(v["artifacts_total"], 2);
        assert_eq!(v["dependencies_total"], 0);
        assert_eq!(v["dependencies"], json!([]));
        let a = &v["artifacts"][0];
        assert_eq!(a["path"], "r/bin/app.txt");
        assert_eq!(a["source_repository_key"], "r");
        assert_eq!(a["checksum"], "ab");
        assert_eq!(a["size"], 3);
        assert_eq!(a["properties"], json!([{"key": "k", "value": "v"}]));
        let v = module_entry(&json!({"id": "m", "type": "maven"}), &[], 0, &[], 0);
        assert_eq!(v["type"], "maven");
        let mut bare = l;
        bare.properties.clear();
        assert_eq!(located_entry(&bare)["properties"], json!([]));
    }
}
