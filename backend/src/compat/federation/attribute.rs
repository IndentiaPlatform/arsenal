//! Single-instance federation API in "federation as a repository attribute"
//! mode (REQ-AF-REPOS-013 017 035 046, PLAN-core 2.1.2).
//!
//! The reference instance runs federation as an attribute: a federated
//! repository is a local repository with `members` (see [`super::members`]),
//! and there is no federation service state of its own. So this part of the
//! `api/federation` surface is mostly fixed answers. The rest of it (the
//! `rtfs` and `binaries/rtfs` reads, the migration status and `migrate/<key>`,
//! queue and member administration) is [`super::status`],
//! [`super::replications`] and [`super::admin`]; every path has one owner
//! (review finding A3):
//!
//! - status views (`status/stateSummary`, `status/stateList`,
//!   `status/connectionStates/<key>`, `inconsistentRepos`) report an empty,
//!   healthy service; the legacy status endpoints answer `405`;
//! - operations that need a classic federated repository (config info,
//!   config/full sync, binary tasks, prioritization, convert-to-local)
//!   refuse with the original's attribute-mode messages;
//! - `federation/repos` lists nothing and `extendedInfo/<key>` calls the
//!   repository `local`;
//! - full-sync info files are stored in `compat_federation_files`;
//! - `/rtfs/api/v1/system/liveness|readiness` (the federation service's own
//!   probes, outside `/artifactory`) answer `200` without credentials.
//!
//! `GET api/repositories/existence` lives here too: in attribute mode it
//! never counts a repository as federated (it is local).

use axum::{
    body::Bytes,
    extract::{Path, RawQuery, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::models::repository::Repository;

use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::{model::RClass, store};

type ApiResult<T> = Result<T, ArtifactoryError>;

/// Folder the original keeps full-sync info files in.
pub const FULL_SYNC_DIR: &str = "jfrog-full-sync-info";
/// The counters of `status/stateSummary`.
pub const STATES: [&str; 7] = [
    "HEALTHY",
    "READ_ONLY",
    "DELAYED",
    "PENDING_FS",
    "FULL_SYNC_RUNNING",
    "ERROR",
    "DISABLED",
];
/// Repository types `api/repositories/existence` accepts.
pub const EXISTENCE_TYPES: [&str; 5] = ["local", "remote", "virtual", "federated", "distribution"];
/// Largest full-sync info file accepted.
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
const LIST_CAP: i64 = 100_000;

const P: &str = "/artifactory/api/federation";

/// `api/repositories/existence`, mounted by [`crate::compat::router`] behind
/// compat auth.
pub fn routes() -> Router<SharedState> {
    Router::new().route("/artifactory/api/repositories/existence", get(existence))
}

/// This module's `api/federation/...` routes, merged into
/// [`super::routes`].
pub fn api_routes() -> Router<SharedState> {
    static_routes()
        .route(&format!("{P}/extendedInfo/{{key}}"), get(extended_info))
        .route(&format!("{P}/configSync/{{key}}"), post(config_sync))
        .route(&format!("{P}/fullSync/{{key}}"), post(full_sync))
        .route(&format!("{P}/forceFullSync/{{key}}"), post(full_sync))
        .route(
            &format!("{P}/fullsync/repo/{{file}}"),
            get(get_file).post(put_file).delete(delete_file),
        )
}

/// The service probes, mounted outside the compat auth layer (a load
/// balancer calls them without credentials).
pub fn probe_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/rtfs/api/v1/system/liveness", get(probe))
        .route("/rtfs/api/v1/system/readiness", get(probe))
}

/// The routes that need no database; generic so tests can build them bare.
fn static_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(&format!("{P}/status/stateSummary"), get(state_summary))
        .route(&format!("{P}/status/stateList"), get(state_list))
        .route(
            &format!("{P}/status/connectionStates/{{key}}"),
            get(connection_states),
        )
        .route(&format!("{P}/inconsistentRepos"), get(empty_array))
        .route(&format!("{P}/repos"), get(empty_array))
        .route(&format!("{P}/status/repo/{{key}}"), get(legacy))
        .route(&format!("{P}/status/repo/{{key}}/{{fk}}"), get(legacy))
        .route(&format!("{P}/status/mirrorsLag"), get(legacy))
        .route(&format!("{P}/status/unavailableMirrors"), get(legacy))
        .route(&format!("{P}/state"), get(legacy))
        .route(&format!("{P}/recovery"), post(ok_empty))
        .route(&format!("{P}/reconnect"), post(ok_empty))
        .route(
            &format!("{P}/federatedConfigInfo/{{key}}"),
            get(federated_config_info),
        )
        .route(
            &format!("{P}/binaries/failures/list"),
            get(binary_failures_list),
        )
        .route(&format!("{P}/binaries/tasks/{{key}}"), get(binary_tasks))
        .route(&format!("{P}/prioritization/{{key}}"), put(prioritization))
        .route(&format!("{P}/convertToLocal"), post(convert_to_local))
        .route(&format!("{P}/compareResult/{{file}}"), get(compare_result))
        .route(&format!("{P}/properties/{{key}}"), post(properties))
        .route(
            &format!("{P}/metadata"),
            put(metadata_put).post(metadata_post),
        )
        .route(&format!("{P}/metadata/invalidate"), post(ok_empty))
        .route(&format!("{P}/repos/enable"), post(ok_empty))
        .route(&format!("{P}/task/submit"), post(task_submit))
}

// ------------------------------------------------------------ status views

async fn probe() -> Json<Value> {
    Json(json!({ "status": "UP" }))
}

/// `status/stateSummary`: every counter zero.
pub fn state_summary_body() -> Value {
    let states: serde_json::Map<String, Value> =
        STATES.iter().map(|s| (s.to_string(), json!(0))).collect();
    json!({ "federationStates": states })
}

async fn state_summary(_: CompatAdmin) -> Json<Value> {
    Json(state_summary_body())
}

async fn state_list(_: CompatAdmin) -> Json<Value> {
    Json(json!({ "federations": [] }))
}

async fn connection_states(_: CompatAdmin, Path(key): Path<String>) -> Json<Value> {
    Json(json!({ "repoKey": key, "memberConnections": [] }))
}

async fn empty_array(_: CompatAdmin) -> Json<Value> {
    Json(json!([]))
}

async fn legacy(_: CompatAdmin) -> ArtifactoryError {
    ArtifactoryError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "This endpoint is not supported by the federation service",
    )
}

async fn ok_empty(_: CompatAdmin) -> StatusCode {
    StatusCode::OK
}

// ------------------------------------------------- attribute-mode refusals

/// `federatedConfigInfo/<key>`.
pub fn no_config(key: &str) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!(
        "No federated repository configuration found for repository '{key}'"
    ))
}

async fn federated_config_info(_: CompatAdmin, Path(key): Path<String>) -> ArtifactoryError {
    no_config(&key)
}

async fn binary_failures_list(_: CompatAdmin, RawQuery(q): RawQuery) -> ArtifactoryError {
    match query_values(q.as_deref(), "repoKey").into_iter().next() {
        Some(key) => ArtifactoryError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to list failed binary tasks: repository '{key}' is not federated"),
        ),
        None => ArtifactoryError::bad_request("repoKey is required"),
    }
}

async fn binary_tasks(_: CompatAdmin, Path(key): Path<String>) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!("Repository '{key}' is not federated"))
}

async fn prioritization(_: CompatAdmin, Path(key): Path<String>) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!("Federated repository was not found: '{key}'"))
}

/// `convertToLocal`: a federated repository here is already local; the
/// caller removes its members instead.
pub fn convert_refusal(keys: &[String]) -> ArtifactoryError {
    let key = keys.first().map(String::as_str).unwrap_or_default();
    ArtifactoryError::bad_request(format!(
        "Repository '{key}' cannot be converted: it is a local repository with members. \
         Remove its members to make it a plain local repository."
    ))
}

async fn convert_to_local(_: CompatAdmin, body: Bytes) -> ArtifactoryError {
    match serde_json::from_slice::<Vec<String>>(&body) {
        Ok(keys) if !keys.is_empty() => convert_refusal(&keys),
        _ => ArtifactoryError::bad_request(
            "Request body must be a non-empty list of repository keys",
        ),
    }
}

async fn compare_result(_: CompatAdmin, Path(file): Path<String>) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!("File '{file}' is not a dryfullsync result file"))
}

async fn properties(
    _: CompatAdmin,
    Path(_key): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    parse_json(&body)?;
    Ok(Json(json!({ "values": [] })))
}

async fn metadata_put(_: CompatAdmin, body: Bytes) -> ApiResult<StatusCode> {
    parse_json(&body)?;
    Ok(StatusCode::CREATED)
}

async fn metadata_post(_: CompatAdmin, body: Bytes) -> ApiResult<StatusCode> {
    parse_json(&body)?;
    Ok(StatusCode::OK)
}

async fn task_submit(_: CompatAdmin, body: Bytes) -> ArtifactoryError {
    let detail = match parse_json(&body) {
        Err(e) => return e,
        Ok(_) => "Task submission requires a federated repository task (repoKey, type)",
    };
    ArtifactoryError::new(StatusCode::UNPROCESSABLE_ENTITY, detail)
}

fn parse_json(body: &[u8]) -> ApiResult<Value> {
    serde_json::from_slice(body)
        .map_err(|_| ArtifactoryError::bad_request("Request body is not valid JSON"))
}

// ------------------------------------------------- operations on a key

/// The answer of `configSync` and `fullSync` for `key`:
/// unknown keys are "not found", anything else refused as not federated.
pub fn sync_refusal(op: &str, key: &str, exists: bool) -> ArtifactoryError {
    if !exists {
        return ArtifactoryError::bad_request(format!("Repository '{key}' was not found"));
    }
    ArtifactoryError::bad_request(match op {
        "configSync" => format!("Repository '{key}' is not a federated local repository"),
        _ => format!(
            "Full sync of '{key}' failed: it is only supported for local federated repositories"
        ),
    })
}

async fn repo(state: &SharedState, key: &str) -> ApiResult<Option<Repository>> {
    match state.create_repository_service().get_by_key(key).await {
        Ok(r) => Ok(Some(r)),
        Err(crate::error::AppError::NotFound(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

async fn refuse_op(state: &SharedState, op: &str, key: &str) -> ArtifactoryError {
    match repo(state, key).await {
        Ok(r) => sync_refusal(op, key, r.is_some()),
        Err(e) => e,
    }
}

async fn config_sync(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
) -> ArtifactoryError {
    refuse_op(&state, "configSync", &key).await
}

async fn full_sync(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
) -> ArtifactoryError {
    refuse_op(&state, "fullSync", &key).await
}

/// `extendedInfo/<key>` of an existing repository.
pub fn extended_info_body(username: &str, package_type: &str) -> Value {
    json!({
        "projectKey": "default",
        "username": username,
        "repoType": "local",
        "packageType": package_type,
    })
}

async fn extended_info(
    State(state): State<SharedState>,
    CompatAdmin(user): CompatAdmin,
    Path(key): Path<String>,
) -> ApiResult<Json<Value>> {
    let r = repo(&state, &key).await?.ok_or_else(|| {
        ArtifactoryError::bad_request(format!("Repository '{key}' was not found"))
    })?;
    let view = store::load_views(&state.db, std::slice::from_ref(&r))
        .await?
        .pop()
        .ok_or_else(|| ArtifactoryError::not_found(format!("Repository '{key}' was not found")))?;
    Ok(Json(extended_info_body(
        &user.username,
        view.package_type.name,
    )))
}

// ------------------------------------------------- full-sync info files

fn file_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.contains(['/', '\\'])
        && name != "."
        && name != ".."
}

fn bad_file(name: &str) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!("Invalid full-sync info file name: '{name}'"))
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    crate::error::AppError::Database(e.to_string()).into()
}

async fn put_file(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(file): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    if !file_name_ok(&file) {
        return Err(bad_file(&file));
    }
    if body.len() > MAX_FILE_BYTES {
        return Err(ArtifactoryError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Full-sync info file too large",
        ));
    }
    save_file(&state.db, &file, &body).await?;
    Ok(Json(json!({ "path": format!("{FULL_SYNC_DIR}/{file}") })))
}

async fn get_file(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(file): Path<String>,
) -> ApiResult<Response> {
    match load_file(&state.db, &file).await? {
        Some(body) => Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response()),
        None => Err(file_not_found(&file)),
    }
}

async fn delete_file(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(file): Path<String>,
) -> ApiResult<StatusCode> {
    if remove_file(&state.db, &file).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(file_not_found(&file))
    }
}

fn file_not_found(file: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("File '{FULL_SYNC_DIR}/{file}' was not found"))
}

pub async fn save_file(db: &arsenal_store::StorePool, name: &str, body: &[u8]) -> ApiResult<()> {
    arsenal_store::query(
        "INSERT INTO compat_federation_files (name, body) VALUES ($1, $2) \
         ON CONFLICT (name) DO UPDATE SET body = EXCLUDED.body, created_at = now()",
    )
    .bind(name)
    .bind(body)
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(())
}

pub async fn load_file(db: &arsenal_store::StorePool, name: &str) -> ApiResult<Option<Vec<u8>>> {
    arsenal_store::query_scalar("SELECT body FROM compat_federation_files WHERE name = $1")
        .bind(name)
        .fetch_optional(db)
        .await
        .map_err(db_err)
}

pub async fn remove_file(db: &arsenal_store::StorePool, name: &str) -> ApiResult<bool> {
    let done = arsenal_store::query("DELETE FROM compat_federation_files WHERE name = $1")
        .bind(name)
        .execute(db)
        .await
        .map_err(db_err)?;
    Ok(done.rows_affected() > 0)
}

// ------------------------------------------------- repository existence

fn query_values(query: Option<&str>, name: &str) -> Vec<String> {
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .filter(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .collect()
}

/// The checked request of `api/repositories/existence`.
#[derive(Debug, PartialEq, Eq)]
pub struct ExistenceQuery {
    /// Lower-case requested types (all of [`EXISTENCE_TYPES`] when none sent).
    pub types: Vec<String>,
    pub project_key: String,
}

pub fn parse_existence(query: Option<&str>) -> ApiResult<ExistenceQuery> {
    let mut types = Vec::new();
    for raw in query_values(query, "type") {
        for t in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            let t = t.to_ascii_lowercase();
            if !EXISTENCE_TYPES.contains(&t.as_str()) {
                return Err(ArtifactoryError::bad_request(format!(
                    "Invalid repository type: {t}"
                )));
            }
            if !types.contains(&t) {
                types.push(t);
            }
        }
    }
    if types.is_empty() {
        types = EXISTENCE_TYPES.iter().map(|t| t.to_string()).collect();
    }
    let project_key = query_values(query, "projectKey")
        .into_iter()
        .next()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "default".to_string());
    Ok(ExistenceQuery { types, project_key })
}

/// The answer for `q` given the stored classes of the readable repositories.
/// Federated repositories are local in attribute mode, so `federated` never
/// matches; only the `default` project holds repositories here.
pub fn existence_body(q: &ExistenceQuery, classes: &[RClass]) -> Value {
    let exists = q.project_key == "default"
        && classes
            .iter()
            .any(|c| q.types.iter().any(|t| t == c.as_str()));
    json!({
        "exists": exists,
        "matchingRepoTypes": q.types.iter().map(|t| t.to_ascii_uppercase()).collect::<Vec<_>>(),
        "projectKey": q.project_key,
    })
}

async fn existence(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    let q = parse_existence(query.as_deref())?;
    let repos: Vec<Repository> = crate::compat::auth::readable_repos(&state, Some(&user), LIST_CAP)
        .await?
        .into_iter()
        .filter(|r| !r.key.starts_with('~') && !crate::compat::system_repos::is_hidden(&r.key))
        .collect();
    let classes: Vec<RClass> = store::load_views(&state.db, &repos)
        .await?
        .into_iter()
        .map(|v| v.rclass)
        .collect();
    Ok(Json(existence_body(&q, &classes)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use crate::compat::auth::CompatPrincipal;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    fn admin() -> CompatPrincipal {
        CompatPrincipal::User(AuthExtension {
            username: "admin".into(),
            is_admin: true,
            allowed_repo_ids: crate::models::access_scope::AccessScope::Admin,
            ..Default::default()
        })
    }

    async fn call(
        principal: Option<CompatPrincipal>,
        method: &str,
        path: &str,
        body: &str,
    ) -> (StatusCode, Vec<u8>) {
        let app: Router = static_routes().merge(probe_routes());
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::from(body.to_string()))
            .unwrap();
        if let Some(p) = principal {
            req.extensions_mut().insert(p);
        }
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, bytes.to_vec())
    }

    async fn call_json(method: &str, path: &str, body: &str) -> (StatusCode, Value) {
        let (s, b) = call(Some(admin()), method, path, body).await;
        (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    fn msg(v: &Value) -> &str {
        v["errors"][0]["message"].as_str().unwrap_or_default()
    }

    #[tokio::test]
    async fn status_views_report_an_empty_service() {
        let (s, b) = call_json("GET", &format!("{P}/status/stateSummary"), "").await;
        assert_eq!(s, StatusCode::OK);
        for st in STATES {
            assert_eq!(b["federationStates"][st], 0, "{st}");
        }
        let (_, b) = call_json("GET", &format!("{P}/status/stateList"), "").await;
        assert_eq!(b["federations"], json!([]));
        let (_, b) = call_json("GET", &format!("{P}/status/connectionStates/k"), "").await;
        assert_eq!(b["memberConnections"], json!([]));
        for p in ["inconsistentRepos", "repos"] {
            let (s, b) = call_json("GET", &format!("{P}/{p}"), "").await;
            assert_eq!((s, b), (StatusCode::OK, json!([])), "{p}");
        }
        for p in [
            "recovery",
            "reconnect",
            "metadata/invalidate",
            "repos/enable",
        ] {
            let (s, _) = call_json("POST", &format!("{P}/{p}"), "[]").await;
            assert_eq!(s, StatusCode::OK, "{p}");
        }
    }

    #[tokio::test]
    async fn legacy_status_endpoints_are_405() {
        for p in [
            "status/repo/k",
            "status/repo/k/f",
            "status/mirrorsLag",
            "status/unavailableMirrors",
            "state",
        ] {
            let (s, b) = call_json("GET", &format!("{P}/{p}"), "").await;
            assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED, "{p}");
            assert_eq!(b["errors"][0]["status"], 405);
        }
    }

    #[tokio::test]
    async fn attribute_mode_refusals() {
        let cases = [
            (
                "GET",
                "federatedConfigInfo/k",
                "",
                400,
                "No federated repository configuration found",
            ),
            (
                "GET",
                "binaries/failures/list?repoKey=k",
                "",
                500,
                "not federated",
            ),
            ("GET", "binaries/tasks/k", "", 400, "not federated"),
            (
                "PUT",
                "prioritization/k?priorityLevel=high",
                "",
                400,
                "repository was not found",
            ),
            (
                "POST",
                "convertToLocal",
                "[\"k\"]",
                400,
                "Remove its members",
            ),
            ("GET", "compareResult/f.json", "", 400, "dryfullsync"),
            ("POST", "metadata", "not-json", 400, "JSON"),
            ("POST", "task/submit", "{}", 422, ""),
        ];
        for (m, p, body, want, frag) in cases {
            let (s, b) = call_json(m, &format!("{P}/{p}"), body).await;
            assert_eq!(s.as_u16(), want, "{p}");
            assert_eq!(b["errors"][0]["status"], want, "{p}");
            assert!(msg(&b).contains(frag), "{p}: {b}");
        }
    }

    #[tokio::test]
    async fn exchange_endpoints_accept_json() {
        let (s, b) = call_json("POST", &format!("{P}/properties/k"), "[]").await;
        assert_eq!((s, b), (StatusCode::OK, json!({"values": []})));
        let (s, _) = call_json("PUT", &format!("{P}/metadata"), "{}").await;
        assert_eq!(s, StatusCode::CREATED);
    }

    #[tokio::test]
    async fn admin_is_required_but_probes_are_open() {
        let (s, _) = call(None, "GET", &format!("{P}/status/stateList"), "").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let user = CompatPrincipal::User(AuthExtension::default());
        let (s, _) = call(Some(user), "GET", &format!("{P}/status/stateList"), "").await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        for p in ["liveness", "readiness"] {
            let (s, _) = call(None, "GET", &format!("/rtfs/api/v1/system/{p}"), "").await;
            assert_eq!(s, StatusCode::OK, "{p}");
        }
    }

    #[test]
    fn sync_refusals_name_the_reason() {
        assert!(msg(&sync_refusal("fullSync", "k", false).body()).contains("not found"));
        assert!(msg(&sync_refusal("configSync", "k", true).body())
            .contains("not a federated local repository"));
        assert!(msg(&sync_refusal("fullSync", "k", true).body())
            .contains("only supported for local federated"));
        assert!(msg(&sync_refusal("migrate", "k", false).body()).contains("not found"));
    }

    #[test]
    fn extended_info_calls_it_local() {
        let b = extended_info_body("admin", "generic");
        assert_eq!(b["repoType"], "local");
        assert_eq!(b["projectKey"], "default");
        assert_eq!(b["username"], "admin");
    }

    #[test]
    fn existence_parses_repeated_types_and_never_counts_federated() {
        let q = parse_existence(Some("type=local&type=federated")).unwrap();
        assert_eq!(q.types, vec!["local", "federated"]);
        assert_eq!(q.project_key, "default");
        let b = existence_body(&q, &[RClass::Local]);
        assert_eq!(b["exists"], true);
        assert_eq!(b["matchingRepoTypes"], json!(["LOCAL", "FEDERATED"]));

        let fed = parse_existence(Some("type=federated")).unwrap();
        assert_eq!(existence_body(&fed, &[RClass::Local])["exists"], false);

        let other = parse_existence(Some("type=local&projectKey=zz")).unwrap();
        let b = existence_body(&other, &[RClass::Local]);
        assert_eq!(
            (b["exists"].clone(), b["projectKey"].clone()),
            (json!(false), json!("zz"))
        );

        let e = parse_existence(Some("type=bogus")).unwrap_err();
        assert!(msg(&e.body()).contains("Invalid repository type"));
        assert_eq!(
            parse_existence(None).unwrap().types.len(),
            EXISTENCE_TYPES.len()
        );
    }

    #[test]
    fn file_names_stay_in_one_folder() {
        assert!(file_name_ok("a.json"));
        for bad in ["", "..", "a/b", "a\\b"] {
            assert!(!file_name_ok(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn full_sync_files_round_trip() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let name = format!("ut-{}.json", uuid::Uuid::new_v4());
        save_file(&db, &name, b"{\"a\":1}").await.unwrap();
        save_file(&db, &name, b"{\"a\":2}").await.unwrap();
        assert_eq!(load_file(&db, &name).await.unwrap().unwrap(), b"{\"a\":2}");
        assert!(remove_file(&db, &name).await.unwrap());
        assert!(!remove_file(&db, &name).await.unwrap());
        assert!(load_file(&db, &name).await.unwrap().is_none());
    }
}
