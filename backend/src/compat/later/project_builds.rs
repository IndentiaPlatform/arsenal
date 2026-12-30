//! Build runs in a project (task 4.13, REQ-LATER-MISC-046,
//! REQ-JF-CLI-LATER-040). With `?project=<k>` the build-info API works on the
//! project's own build partition instead of the global one:
//!
//! - `PUT|POST api/build?project=k` creates `<k>-build-info` (local, package
//!   type `buildinfo`) on the project's first build, keeps the run in
//!   `compat_lt_project_builds` and its JSON at
//!   `<k>-build-info/<b>/<n>-<started millis>.json`, so `api/storage` lists it;
//! - `GET api/build?project=k` lists the project's names (`uri` ending
//!   `buildRepo=<k>-build-info`), `GET api/build/<b>?project=k` its numbers and
//!   `GET api/build/<b>/<n>?project=k` the run;
//! - `DELETE api/build/<b>?buildNumbers=..&project=k` deletes runs and their
//!   files: "The following builds have been deleted successfully: '<b>#<n>'.".
//!
//! The global API never sees a project run (separate table), so a run belongs
//! to exactly one partition, as on the original. Who may read or change a
//! project run follows [`builds::may_change`]: instance administrators and the
//! publisher (a `build` permission section is task 4.14, wired at R.1).
//!
//! Hook H11 (`compat/builds.rs::serve`, after the scope check) hands every
//! request carrying `project` here; at R.1 it moves into core's build module.

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::builds::{
    self, delete_request, info_body, may_change, names_body, numbers_body, validate, Target,
};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::index::store;
use crate::compat::lifecycle::repo::{ensure_system_repo, SystemRepo};

/// Package type of a project build repository (registered in
/// `compat/formats/types.rs::extra_package_types`, hook H26).
pub const BUILDINFO_PACKAGE_TYPE: &str = "buildinfo";

/// Largest build-info body accepted (as the global API).
const BODY_CAP: usize = 32 * 1024 * 1024;

type ApiResult<T> = std::result::Result<T, Response>;

// ------------------------------------------------------------------ pure ----

/// The non-blank `project` of a query string.
pub fn project_of(query: Option<&str>) -> Option<String> {
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .find(|(k, v)| k == "project" && !v.trim().is_empty())
        .map(|(_, v)| v.trim().to_string())
}

/// The build repository of project `k`.
pub fn repo_key(project: &str) -> String {
    format!("{project}-build-info")
}

/// The system-repository spec of project `k`'s build repository.
pub fn repo_spec(project: &str) -> SystemRepo {
    SystemRepo {
        key: repo_key(project),
        package_type: BUILDINFO_PACKAGE_TYPE,
        project: Some(project.to_string()),
        description: "Build info repository",
    }
}

/// Where a run's JSON is kept in the build repository:
/// `<name>/<number>-<started epoch millis>.json`.
pub fn stored_path(name: &str, number: &str, started: DateTime<Utc>) -> String {
    format!("{name}/{number}-{}.json", started.timestamp_millis())
}

/// Whether a build name or number can be a repository path segment.
pub fn plain_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains('/') && !s.contains('\\')
}

/// `GET api/build?project=k`: the global listing body, its `uri` naming the
/// project's build repository.
pub fn list_body(base: &str, project: &str, rows: &[(String, String)]) -> Value {
    let mut body = names_body(base, rows);
    body["uri"] = json!(format!(
        "{base}/api/build?project={project}&buildRepo={}",
        repo_key(project)
    ));
    body
}

/// The `200` text of a delete.
pub fn deleted_text(name: &str, numbers: &[String]) -> String {
    let runs: Vec<String> = numbers.iter().map(|n| format!("'{name}#{n}'")).collect();
    format!(
        "The following builds have been deleted successfully: {}.",
        runs.join(", ")
    )
}

/// The started text a listing reports: the client's own string, else ours.
fn started_text(body: &Value, started: DateTime<Utc>) -> String {
    body.get("started")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| builds::iso(started))
}

// --------------------------------------------------------------- handler ----

fn refuse(status: StatusCode, message: impl Into<String>) -> Response {
    ArtifactoryError::new(status, message).into_response()
}

fn no_build(name: &str, number: &str) -> Response {
    refuse(
        StatusCode::NOT_FOUND,
        format!("No build was found for build name: {name}, build number: {number}"),
    )
}

fn db_err(e: arsenal_store::Error) -> Response {
    tracing::warn!(error = %e, "project build query failed");
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Build-info storage error",
    )
}

fn json_response(v: Value) -> Response {
    (StatusCode::OK, axum::Json(v)).into_response()
}

fn text(status: StatusCode, body: String) -> Response {
    let mut r = (status, body).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r
}

async fn read_body(body: Body) -> ApiResult<Vec<u8>> {
    let mut stream = body.into_data_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| refuse(StatusCode::BAD_REQUEST, "Unreadable body"))?;
        if buf.len() + chunk.len() > BODY_CAP {
            return Err(refuse(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Build-info body is too large",
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn project_exists(state: &SharedState, project: &str) -> ApiResult<bool> {
    arsenal_store::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM projects WHERE key = $1)")
        .bind(project)
        .fetch_one(&state.db)
        .await
        .map_err(db_err)
}

/// Hook H11: a build-info request with `?project=<k>` (already authenticated
/// and scope-checked by the caller; the hook reads `k` with [`project_of`]),
/// answered on the project's partition.
pub async fn serve(
    state: &SharedState,
    user: &AuthExtension,
    base: &str,
    target: &Target,
    project: &str,
    request: Request,
) -> Response {
    dispatch(state, user, base, target, project, request)
        .await
        .unwrap_or_else(|r| r)
}

async fn dispatch(
    state: &SharedState,
    user: &AuthExtension,
    base: &str,
    target: &Target,
    project: &str,
    request: Request,
) -> ApiResult<Response> {
    if !project_exists(state, project).await? {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!("Project '{project}' was not found"),
        ));
    }
    let method = request.method().clone();
    match (&method, target) {
        (&Method::PUT, Target::Root) | (&Method::POST, Target::Root) => {
            publish(state, user, project, request).await
        }
        (&Method::GET, Target::Root) => {
            list_names(
                state,
                user,
                base,
                project,
                builds::recent_limit(request.uri().query()),
            )
            .await
        }
        (&Method::GET, Target::Name(n)) => list_numbers(state, user, base, project, n).await,
        (&Method::GET, Target::Number(n, r)) => match load(state, project, n, r).await? {
            Some(row) if may_change(user, row.owner) => {
                Ok(json_response(info_body(base, n, r, row.body)))
            }
            _ => Err(no_build(n, r)),
        },
        (&Method::DELETE, Target::Name(n)) => delete(state, user, project, n, request).await,
        (m, _) => Err(refuse(
            StatusCode::METHOD_NOT_ALLOWED,
            format!("Method {m} is not allowed here"),
        )),
    }
}

struct Row {
    body: Value,
    owner: Option<Uuid>,
    path: String,
}

async fn load(
    state: &SharedState,
    project: &str,
    name: &str,
    number: &str,
) -> ApiResult<Option<Row>> {
    let row: Option<(Value, Option<Uuid>, String)> = arsenal_store::query_as(
        "SELECT body, created_by, path FROM compat_lt_project_builds \
         WHERE project = $1 AND name = $2 AND number = $3",
    )
    .bind(project)
    .bind(name)
    .bind(number)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?;
    Ok(row.map(|(body, owner, path)| Row { body, owner, path }))
}

/// Whether `user_id` may publish a build into `project`: a member, directly
/// or through a group, holding a role (global or the project's own) that is
/// the project admin role or carries `DEPLOY_BUILD`.
async fn member_may_deploy(
    db: &arsenal_store::StorePool,
    project: &str,
    user_id: Uuid,
) -> Result<bool, arsenal_store::Error> {
    arsenal_store::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM compat_ax_project_members m \
           JOIN projects p ON p.id = m.project_id \
           JOIN compat_ax_roles r ON r.name = ANY(m.roles) \
             AND (r.project_id IS NULL OR r.project_id = m.project_id) \
           WHERE p.key = $1 \
             AND (r.type = 'ADMIN' OR 'DEPLOY_BUILD' = ANY(r.actions)) \
             AND (m.user_id = $2 OR m.group_id IN \
               (SELECT group_id FROM user_group_members WHERE user_id = $2)))",
    )
    .bind(project)
    .bind(user_id)
    .fetch_one(db)
    .await
}

async fn publish(
    state: &SharedState,
    user: &AuthExtension,
    project: &str,
    request: Request,
) -> ApiResult<Response> {
    // Before anything is created or stored: the project's build-info
    // repository and partition are written only by an instance administrator
    // or a project member allowed to deploy builds.
    if !user.is_admin
        && !member_may_deploy(&state.db, project, user.user_id)
            .await
            .map_err(db_err)?
    {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            format!(
                "User {} may not publish builds to project '{project}'",
                user.username
            ),
        ));
    }
    let body = read_body(request.into_body()).await?;
    let p = validate(&body, Utc::now()).map_err(|m| refuse(StatusCode::BAD_REQUEST, m))?;
    if !plain_segment(&p.name) || !plain_segment(&p.number) {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "Build name and number must not contain '/'",
        ));
    }
    let old = load(state, project, &p.name, &p.number).await?;
    if let Some(old) = &old {
        if !may_change(user, old.owner) {
            return Err(no_build(&p.name, &p.number));
        }
    }
    let spec = repo_spec(project);
    ensure_system_repo(state, &spec).await.map_err(|e| {
        tracing::warn!(repo = %spec.key, error = %e, "project build repository not created");
        refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Build-info repository unavailable",
        )
    })?;
    let path = stored_path(&p.name, &p.number, p.started);
    let data = serde_json::to_vec(&p.body).unwrap_or_default();
    store::put(
        state,
        &spec.key,
        &path,
        Bytes::from(data),
        "application/json",
    )
    .await
    .map_err(|e| {
        tracing::warn!(repo = %spec.key, error = %e, "project build-info not stored");
        refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Build-info storage error",
        )
    })?;
    if let Some(old) = old.filter(|o| o.path != path) {
        if let Err(e) = store::remove(state, &spec.key, &old.path).await {
            tracing::warn!(repo = %spec.key, error = %e, "replaced build-info file kept");
        }
    }
    arsenal_store::query(
        "INSERT INTO compat_lt_project_builds \
           (project, name, number, started, body, path, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (project, name, number) DO UPDATE SET started = EXCLUDED.started, \
           body = EXCLUDED.body, path = EXCLUDED.path, created_at = now()",
    )
    .bind(project)
    .bind(&p.name)
    .bind(&p.number)
    .bind(p.started)
    .bind(&p.body)
    .bind(&path)
    .bind(user.user_id)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

type ListRow = (String, String, Value, DateTime<Utc>, Option<Uuid>);

async fn list_names(
    state: &SharedState,
    user: &AuthExtension,
    base: &str,
    project: &str,
    recent: Option<usize>,
) -> ApiResult<Response> {
    if let Some(limit) = recent {
        let rows = state
            .db
            .recent_builds(Some(project), limit, |_, _, owner| may_change(user, owner))
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|(name, started)| (name, builds::iso(started)))
            .collect::<Vec<_>>();
        return Ok(json_response(list_body(base, project, &rows)));
    }
    let rows: Vec<ListRow> = arsenal_store::query_as(
        "SELECT name, number, body, started, created_by FROM compat_lt_project_builds \
         WHERE project = $1 ORDER BY name, started DESC, created_at DESC",
    )
    .bind(project)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let mut out: Vec<(String, String)> = Vec::new();
    for (name, _, body, started, owner) in rows {
        if !may_change(user, owner) || out.last().is_some_and(|(n, _)| *n == name) {
            continue;
        }
        out.push((name, started_text(&body, started)));
    }
    Ok(json_response(list_body(base, project, &out)))
}

async fn list_numbers(
    state: &SharedState,
    user: &AuthExtension,
    base: &str,
    project: &str,
    name: &str,
) -> ApiResult<Response> {
    let rows: Vec<ListRow> = arsenal_store::query_as(
        "SELECT name, number, body, started, created_by FROM compat_lt_project_builds \
         WHERE project = $1 AND name = $2 ORDER BY started DESC, created_at DESC",
    )
    .bind(project)
    .bind(name)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let out: Vec<(String, String)> = rows
        .into_iter()
        .filter(|row| may_change(user, row.4))
        .map(|(_, r, b, t, _)| (r, started_text(&b, t)))
        .collect();
    if out.is_empty() {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!("No build was found for build name: {name}"),
        ));
    }
    Ok(json_response(numbers_body(base, name, &out)))
}

async fn delete(
    state: &SharedState,
    user: &AuthExtension,
    project: &str,
    name: &str,
    request: Request,
) -> ApiResult<Response> {
    let q = crate::compat::storage::parse_query(request.uri().query());
    let req = delete_request(&q);
    let rows: Vec<(String, Option<Uuid>, String)> = arsenal_store::query_as(
        "SELECT number, created_by, path FROM compat_lt_project_builds \
         WHERE project = $1 AND name = $2 AND ($3 OR number = ANY($4)) ORDER BY started",
    )
    .bind(project)
    .bind(name)
    .bind(req.all)
    .bind(&req.numbers)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    // A run the caller may not change is absent to it.
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|(_, owner, _)| may_change(user, *owner))
        .collect();
    if rows.is_empty() {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!(
                "Not found: build name {name}, build numbers {}",
                req.numbers.join(",")
            ),
        ));
    }
    let repo = repo_key(project);
    for (_, _, path) in &rows {
        if let Err(e) = store::remove(state, &repo, path).await {
            tracing::warn!(repo = %repo, path = %path, error = %e, "build-info file kept");
        }
    }
    let numbers: Vec<String> = rows.into_iter().map(|(n, ..)| n).collect();
    arsenal_store::query(
        "DELETE FROM compat_lt_project_builds \
         WHERE project = $1 AND name = $2 AND number = ANY($3)",
    )
    .bind(project)
    .bind(name)
    .bind(&numbers)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(text(StatusCode::OK, deleted_text(name, &numbers)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::repos::model::PackageType;
    use crate::models::repository::RepositoryFormat;
    use chrono::TimeZone;

    /// A non-member cannot publish into a project; a member whose role
    /// carries `DEPLOY_BUILD` (directly or through a group) can.
    #[tokio::test]
    async fn only_deploying_members_may_publish() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let tag = &Uuid::new_v4().simple().to_string()[..12];
        let key = format!("pb{tag}");
        let project: Uuid = arsenal_store::query_scalar(
            "INSERT INTO projects (key, name) VALUES ($1, $1) RETURNING id",
        )
        .bind(&key)
        .fetch_one(&db)
        .await
        .unwrap();
        let mut users = Vec::new();
        for who in ["member", "outsider", "viewer"] {
            let id = Uuid::new_v4();
            arsenal_store::query(
                "INSERT INTO users (id, username, email, password_hash, is_admin) \
                 VALUES ($1, $2, $3, 'x', false)",
            )
            .bind(id)
            .bind(format!("pb-{who}-{id}"))
            .bind(format!("pb-{who}-{id}@example.test"))
            .execute(&db)
            .await
            .unwrap();
            users.push(id);
        }
        for (role, actions) in [
            ("deployer", vec!["DEPLOY_BUILD"]),
            ("reader", vec!["READ_BUILD"]),
        ] {
            arsenal_store::query(
                "INSERT INTO compat_ax_roles (project_id, name, type, actions) \
                 VALUES ($1, $2, 'CUSTOM', $3)",
            )
            .bind(project)
            .bind(role)
            .bind(&actions)
            .execute(&db)
            .await
            .unwrap();
        }
        for (user, role) in [(users[0], "deployer"), (users[2], "reader")] {
            arsenal_store::query(
                "INSERT INTO compat_ax_project_members (project_id, user_id, roles) \
                 VALUES ($1, $2, ARRAY[$3])",
            )
            .bind(project)
            .bind(user)
            .bind(role)
            .execute(&db)
            .await
            .unwrap();
        }
        assert!(member_may_deploy(&db, &key, users[0]).await.unwrap());
        assert!(!member_may_deploy(&db, &key, users[1]).await.unwrap());
        assert!(!member_may_deploy(&db, &key, users[2]).await.unwrap());
        arsenal_store::query("DELETE FROM projects WHERE id = $1")
            .bind(project)
            .execute(&db)
            .await
            .unwrap();
        arsenal_store::query("DELETE FROM users WHERE id = ANY($1)")
            .bind(&users)
            .execute(&db)
            .await
            .unwrap();
    }

    #[test]
    fn project_comes_from_a_non_blank_query_value() {
        assert_eq!(project_of(Some("project=abc")), Some("abc".into()));
        assert_eq!(
            project_of(Some("buildNumbers=7&project=abc&artifacts=0")),
            Some("abc".into())
        );
        assert_eq!(project_of(Some("project=")), None);
        assert_eq!(project_of(Some("project=%20")), None);
        assert_eq!(project_of(Some("projects=abc")), None);
        assert_eq!(project_of(None), None);
    }

    #[test]
    fn the_partition_is_a_project_buildinfo_repository() {
        assert_eq!(repo_key("abc"), "abc-build-info");
        let spec = repo_spec("abc");
        assert_eq!(spec.key, "abc-build-info");
        assert_eq!(spec.compat_config()["projectKey"], "abc");
        let pkg = PackageType::parse(spec.package_type).expect("buildinfo is a package type");
        assert_eq!(pkg.name, "buildinfo");
        assert_eq!(pkg.display, "BuildInfo");
        assert_eq!(pkg.format, RepositoryFormat::Generic);
    }

    #[test]
    fn a_run_is_stored_under_its_name_with_number_and_millis() {
        let t = Utc.timestamp_millis_opt(1_700_000_000_123).unwrap();
        assert_eq!(stored_path("b", "7", t), "b/7-1700000000123.json");
    }

    #[test]
    fn only_plain_segments_become_paths() {
        assert!(plain_segment("my-build"));
        assert!(plain_segment("1.0 rc"));
        assert!(!plain_segment(""));
        assert!(!plain_segment(".."));
        assert!(!plain_segment("a/b"));
        assert!(!plain_segment("a\\b"));
    }

    #[test]
    fn the_listing_names_the_build_repository() {
        let body = list_body(
            "http://h/artifactory",
            "abc",
            &[("b".into(), "2026-01-01T00:00:00.000+0000".into())],
        );
        assert_eq!(body["builds"][0]["uri"], "/b");
        assert!(body["uri"]
            .as_str()
            .unwrap()
            .ends_with("buildRepo=abc-build-info"));
        assert!(body["uri"]
            .as_str()
            .unwrap()
            .starts_with("http://h/artifactory/api/build?"));
    }

    #[test]
    fn delete_text_lists_each_run() {
        assert_eq!(
            deleted_text("b", &["7".into()]),
            "The following builds have been deleted successfully: 'b#7'."
        );
        assert_eq!(
            deleted_text("b", &["1".into(), "2".into()]),
            "The following builds have been deleted successfully: 'b#1', 'b#2'."
        );
    }

    #[test]
    fn listing_prefers_the_clients_started_text() {
        let t = Utc.timestamp_millis_opt(0).unwrap();
        assert_eq!(started_text(&json!({"started": "x"}), t), "x");
        assert_eq!(started_text(&json!({}), t), builds::iso(t));
    }

    #[tokio::test]
    async fn table_keeps_one_run_per_project_name_and_number() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let k = format!("t{}", &Uuid::new_v4().simple().to_string()[..8]);
        for project in [k.as_str(), "other"] {
            arsenal_store::query(
                "INSERT INTO compat_lt_project_builds \
                   (project, name, number, started, body, path) \
                 VALUES ($1, 'b', '7', now(), '{}', 'b/7-0.json') \
                 ON CONFLICT (project, name, number) DO UPDATE SET path = EXCLUDED.path",
            )
            .bind(project)
            .execute(&db)
            .await
            .unwrap();
        }
        let n: i64 = arsenal_store::query_scalar(
            "SELECT count(*) FROM compat_lt_project_builds WHERE project = $1",
        )
        .bind(&k)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(n, 1);
        arsenal_store::query("DELETE FROM compat_lt_project_builds WHERE project IN ($1, 'other')")
            .bind(&k)
            .execute(&db)
            .await
            .unwrap();
    }
}
