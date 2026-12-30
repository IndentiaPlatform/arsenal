//! Artifactory API helper reads (plan task 12.4; REQ-ACCESS-080, 082, 083).
//!
//! - Traffic and capability reads: `api/traffic/summary` (downloads and
//!   uploads of the window, from the fork's own download statistics and
//!   artifact rows), the traffic filters (no Xray, nothing filtered),
//!   `api/v1/uploads/config` (no multipart upload API), `api/ha-admin/
//!   clusterDump` (the one node's properties).
//! - Event domains: `api/internal/events/domains` (Artifactory's own) and
//!   the event service's `/event/api/v1/domains` (every service, Access
//!   included) from the webhook catalogue ([`super::events::domains`]), and
//!   the event service id `jfevt@artifact-keeper`.
//! - Package-client tokens: the Hugging Face xet read token and the NIM
//!   token are short-lived access tokens of the caller for a repository of
//!   that type the caller may read, minted by the access-token core (so the
//!   caller's own ceiling applies; nothing is widened).
//! - Parameter errors of reads the fork does not otherwise serve: artifact
//!   builds, replication jobs, security entities, the v2 audit of a release
//!   bundle and the micro-frontend version. (`api/download` is the content
//!   dispatcher's, `compat::content`, which serves the file in place.)
//!
//! Every route needs a signed-in caller; the instance-level reads (traffic,
//! cluster dump, replication jobs) need an admin.

use axum::{
    extract::{Path, Query, RawQuery, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, TimeZone, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::access_tokens::{
    is_password_caller, mint, presented_secret, Applied, Caller, MintRequest,
};
use crate::compat::auth::{readable_repo_ids, CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::platform::auth::BearerOnly;
use crate::compat::repos::handlers::artifactory_base;

use super::events::domains::DOMAINS;

type ApiResult<T> = Result<T, ArtifactoryError>;

const AF_API: &str = "/artifactory/api";

/// The event service's id.
pub const EVENT_SERVICE_ID: &str = "jfevt@artifact-keeper";

/// Lifetime of a package-client token (seconds): short, not persisted.
pub const CLIENT_TOKEN_SECS: i64 = 3600;

/// The default traffic window when the caller names none: one day.
const DAY_MS: i64 = 24 * 3600 * 1000;

/// The routes of this module, merged inside the compat auth layer.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{AF_API}/traffic/summary"), get(traffic_summary))
        .route(
            &format!("{AF_API}/traffic/filter/node"),
            get(traffic_filter),
        )
        .route(
            &format!("{AF_API}/traffic/stream/filter"),
            get(traffic_filter),
        )
        .route(&format!("{AF_API}/v1/uploads/config"), get(uploads_config))
        .route(&format!("{AF_API}/ha-admin/clusterDump"), get(cluster_dump))
        .route(
            &format!("{AF_API}/internal/events/domains"),
            get(af_domains),
        )
        // `/event/api/v1/domains` is the tools wave's event catalogue
        // (`compat::events::catalogue`, REQ-INTEGRATIONS-001; it lists the
        // `access` service's `user` domain, REQ-ACCESS-080).
        .route("/event/api/v1/system/service_id", get(event_service_id))
        .route(
            &format!("{AF_API}/huggingfaceml/{{repo}}/xet-read-token/{{*rest}}"),
            get(xet_read_token),
        )
        .route(&format!("{AF_API}/nimmodel/{{repo}}/token"), get(nim_token))
        .route(&format!("{AF_API}/artifactbuilds"), get(artifact_builds))
        .route(
            &format!("{AF_API}/jobs/replications"),
            get(replication_jobs),
        )
        .route(&format!("{AF_API}/security/{{a}}"), get(security_entity))
        .route(
            &format!("{AF_API}/security/{{a}}/{{b}}"),
            get(security_entity),
        )
        .route(
            &format!("{AF_API}/v1/mfe/{{name}}/version"),
            get(mfe_version),
        )
        .route(
            &format!("{AF_API}/v2/audit/{{name}}/{{version}}"),
            get(audit_v2),
        )
        .route(
            &format!("{AF_API}/devopsagent/errors"),
            get(devops_errors_disabled),
        )
        .route(
            &format!("{AF_API}/devopsagent/errors/{{*rest}}"),
            get(devops_errors_disabled),
        )
        .route(
            &format!("{AF_API}/devopsagent/requests/{{*rest}}"),
            get(devops_requests_disabled),
        )
}

// ----------------------------------------------------------- devops agent ----

/// The disabled error/warning log API of the DevOps agent
/// (REQ-INTEGRATIONS-021, DEEP-INV-ANS-PLATFORM-058).
pub const DEVOPS_ERRORS_DISABLED: &str = "Error/warning logs API is disabled on this instance";
/// The disabled request log API of the DevOps agent (REQ-INTEGRATIONS-044).
pub const DEVOPS_REQUESTS_DISABLED: &str = "request log API is disabled by configuration";

/// `api/devopsagent/errors[/events]`: the fork keeps no error/warning log
/// records, so it answers like an instance with the API disabled.
async fn devops_errors_disabled(CompatAdmin(_): CompatAdmin) -> ArtifactoryError {
    ArtifactoryError::not_found(DEVOPS_ERRORS_DISABLED)
}

/// `api/devopsagent/requests/{inbound,outbound,trace/<id>}`: no request log
/// records either; the original's disabled answer is a `501`.
async fn devops_requests_disabled(CompatAdmin(_): CompatAdmin) -> ArtifactoryError {
    ArtifactoryError::new(StatusCode::NOT_IMPLEMENTED, DEVOPS_REQUESTS_DISABLED)
}

fn text(status: StatusCode, body: String) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body,
    )
        .into_response()
}

// ------------------------------------------------------------- traffic ----

#[derive(Debug, Default, Deserialize)]
pub struct Window {
    pub from: Option<i64>,
    pub to: Option<i64>,
}

/// The window `[from, to]` in epoch millis: `to` defaults to `now`, `from`
/// to one day before `to`; a reversed window is refused.
pub fn window(q: &Window, now_ms: i64) -> ApiResult<(i64, i64)> {
    let to = q.to.unwrap_or(now_ms);
    let from = q.from.unwrap_or(to - DAY_MS);
    if from > to {
        return Err(ArtifactoryError::bad_request(
            "'from' must not be after 'to'",
        ));
    }
    Ok((from, to))
}

fn iso(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .map(|d: DateTime<Utc>| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default()
}

/// The summary document of a window and its counters.
pub fn summary_doc(from: i64, to: i64, totals: (i64, i64, i64, i64)) -> Value {
    let (downloads, download_bytes, uploads, upload_bytes) = totals;
    json!({
        "from": from,
        "fromDate": iso(from),
        "to": to,
        "toDate": iso(to),
        "downloadCount": downloads,
        "downloadSize": download_bytes,
        "uploadCount": uploads,
        "uploadSize": upload_bytes,
    })
}

async fn traffic_summary(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Query(q): Query<Window>,
) -> ApiResult<Json<Value>> {
    let (from, to) = window(&q, Utc::now().timestamp_millis())?;
    let totals: (i64, i64, i64, i64) = arsenal_store::query_as(
        "SELECT \
           (SELECT COUNT(*) FROM download_statistics d \
             WHERE d.downloaded_at BETWEEN to_timestamp($1 / 1000.0) AND to_timestamp($2 / 1000.0)), \
           (SELECT COALESCE(SUM(a.size_bytes), 0)::bigint FROM download_statistics d \
             JOIN artifacts a ON a.id = d.artifact_id \
             WHERE d.downloaded_at BETWEEN to_timestamp($1 / 1000.0) AND to_timestamp($2 / 1000.0)), \
           (SELECT COUNT(*) FROM artifacts a \
             WHERE a.created_at BETWEEN to_timestamp($1 / 1000.0) AND to_timestamp($2 / 1000.0)), \
           (SELECT COALESCE(SUM(a.size_bytes), 0)::bigint FROM artifacts a \
             WHERE a.created_at BETWEEN to_timestamp($1 / 1000.0) AND to_timestamp($2 / 1000.0))",
    )
    .bind(from)
    .bind(to)
    .fetch_one(&state.db)
    .await
    .map_err(|e| ArtifactoryError::from(crate::error::AppError::Database(e.to_string())))?;
    Ok(Json(summary_doc(from, to, totals)))
}

/// The traffic filters: there is no Xray, and no traffic is filtered out.
pub fn filter_doc() -> Value {
    json!({ "download": false, "xrayDownload": false, "upload": false, "xrayUpload": false })
}

async fn traffic_filter(_: CompatAdmin) -> Json<Value> {
    Json(filter_doc())
}

/// The fork has no multipart (resumable) upload API.
async fn uploads_config(_: CompatUser) -> Json<Value> {
    Json(json!({ "supported": false }))
}

/// The one node's properties, in the dump's text form.
pub fn cluster_dump_text() -> String {
    format!(
        "Cluster dump\nnodes: 1\n\n[node artifact-keeper]\nproperties:\n\
         artifactory.version={}\nnode.id=artifact-keeper\nnode.primary=true\nnode.state=RUNNING\n",
        env!("CARGO_PKG_VERSION")
    )
}

async fn cluster_dump(_: CompatAdmin) -> Response {
    text(StatusCode::OK, cluster_dump_text())
}

// ------------------------------------------------------- event domains ----

/// The service that emits a domain's events.
pub fn service_of(domain: &str) -> &'static str {
    match domain {
        "user" => "access",
        "release_bundle" | "distribution" | "artifactory_release_bundle" => "distribution",
        _ => "artifactory",
    }
}

/// `artifact_property` → `Artifact property`.
fn display(name: &str) -> String {
    let spaced = name.replace('_', " ");
    let mut chars = spaced.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The domain list, restricted to `service` when given.
pub fn domains_doc(service: Option<&str>) -> Value {
    Value::Array(
        DOMAINS
            .iter()
            .filter(|d| service.is_none_or(|s| service_of(d.name) == s))
            .map(|d| {
                json!({
                    "id": d.name,
                    "name": display(d.name),
                    "service": service_of(d.name),
                    "event_types": d.event_types,
                })
            })
            .collect(),
    )
}

async fn af_domains(_: CompatUser) -> Json<Value> {
    Json(domains_doc(Some("artifactory")))
}

async fn event_service_id(_: BearerOnly) -> Response {
    text(StatusCode::OK, EVENT_SERVICE_ID.to_string())
}

// ----------------------------------------------- package-client tokens ----

/// Whether a stored package type is `wanted` (the compat row's name, or the
/// fork format for a repository created natively).
pub fn is_type(stored: &str, wanted: &str) -> bool {
    stored.eq_ignore_ascii_case(wanted)
        || (wanted == "huggingfaceml" && stored.eq_ignore_ascii_case("huggingface"))
}

/// The id of `key` when `user` may read it and it is of `package_type`;
/// an unreadable or unknown key is the same `404`, a readable one of another
/// type `400`.
pub(crate) async fn typed_repo(
    state: &SharedState,
    user: &AuthExtension,
    key: &str,
    package_type: &str,
) -> ApiResult<uuid::Uuid> {
    let row: Option<(
        uuid::Uuid,
        crate::models::repository::RepositoryVisibility,
        String,
    )> = arsenal_store::query_as(
        "SELECT r.id, r.visibility, COALESCE(c.package_type, r.format::text) \
             FROM repositories r LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
             WHERE r.key = $1 AND r.key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| ArtifactoryError::from(crate::error::AppError::Database(e.to_string())))?;
    let not_found = || ArtifactoryError::not_found(format!("Repository {key} not found"));
    let (id, visibility, stored) = row.ok_or_else(not_found)?;
    if readable_repo_ids(state, Some(user), &[(id, visibility)])
        .await?
        .is_empty()
    {
        return Err(not_found());
    }
    if !is_type(&stored, package_type) {
        return Err(ArtifactoryError::bad_request(format!(
            "Repository {key} is not a {package_type} repository"
        )));
    }
    Ok(id)
}

/// A short-lived access token of the caller itself (its own ceiling).
async fn client_token(
    state: &SharedState,
    user: &AuthExtension,
    headers: &HeaderMap,
    what: &str,
) -> ApiResult<String> {
    let req = MintRequest {
        username: None,
        applied: Applied::User,
        scope: "applied-permissions/user".to_string(),
        expires_in: Some(CLIENT_TOKEN_SECS),
        refreshable: false,
        reference: false,
        force_revocable: false,
        description: Some(what.to_string()),
        audience: None,
    };
    let caller = Caller {
        ext: user,
        password_equivalent: is_password_caller(user),
        secret: presented_secret(headers),
    };
    Ok(mint(state, &caller, &req).await?.pair.access_token)
}

/// `GET api/huggingfaceml/<repo>/xet-read-token/<type>/<org>/<model>/xet/<rev>/<file>`.
async fn xet_read_token(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((repo, _rest)): Path<(String, String)>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> ApiResult<Json<Value>> {
    typed_repo(&state, &user, &repo, "huggingfaceml").await?;
    let token = client_token(&state, &user, &headers, "huggingfaceml xet read token").await?;
    let base = artifactory_base(&headers, &uri);
    Ok(Json(json!({
        "casUrl": format!("{base}/api/huggingfaceml/{repo}/"),
        "exp": Utc::now().timestamp() + CLIENT_TOKEN_SECS,
        "accessToken": token,
    })))
}

/// `GET api/nimmodel/<repo>/token`.
async fn nim_token(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(repo): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    typed_repo(&state, &user, &repo, "nimmodel").await?;
    let token = client_token(&state, &user, &headers, "nimmodel token").await?;
    Ok(Json(json!({ "token": token })))
}

// ---------------------------------------------------- parameter errors ----

/// `GET api/artifactbuilds`: the builds of an artifact, named by `repoKey`
/// and `path`; without a repository key the original's 400.
async fn artifact_builds(_: CompatUser, RawQuery(q): RawQuery) -> Response {
    super::ui::canned::answer(&ARTIFACT_BUILDS, None, q.as_deref())
}

const ARTIFACT_BUILDS: super::ui::canned::Canned = super::ui::canned::Canned {
    mount: super::ui::canned::Mount::Plain,
    who: super::ui::canned::Who::User,
    path: "/artifactory/api/artifactbuilds",
    status: 400,
    body: super::ui::canned::Body::RepoPath,
};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplicationQuery {
    pub started_after: Option<String>,
}

/// `GET api/jobs/replications`: `startedAfter` is mandatory; the fork runs
/// no replication jobs, so the list is empty.
async fn replication_jobs(
    _: CompatAdmin,
    Query(q): Query<ReplicationQuery>,
) -> ApiResult<Json<Value>> {
    match q.started_after.as_deref() {
        Some(s) if !s.is_empty() => Ok(Json(json!([]))),
        _ => Err(ArtifactoryError::bad_request(
            "'startedAfter' parameter is mandatory",
        )),
    }
}

/// `GET api/security/<entity>[/<name>]` for an entity the API does not
/// know: the original's bare `400`.
async fn security_entity(_: CompatUser) -> ArtifactoryError {
    ArtifactoryError::bad_request("Bad Request")
}

/// `GET api/v1/mfe/<name>/version`: no micro-frontend is installed.
async fn mfe_version(_: CompatUser, Path(name): Path<String>) -> Response {
    text(
        StatusCode::NOT_FOUND,
        format!("Could not find provided mfe name: {name}"),
    )
}

/// `GET api/v2/audit/<name>/<version>`: the fork keeps no release bundle v2
/// records.
async fn audit_v2(
    _: CompatUser,
    Path((name, version)): Path<(String, String)>,
) -> ArtifactoryError {
    ArtifactoryError::not_found(format!(
        "Record not found, repository: release-bundles-v2, name: {name}, version: {version}"
    ))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::platform::tests::status_of;

    #[test]
    fn window_defaults_to_the_last_day_and_refuses_reversal() {
        let now = 10 * DAY_MS;
        assert_eq!(window(&Window::default(), now).unwrap(), (9 * DAY_MS, now));
        let q = Window {
            from: Some(5),
            to: Some(7),
        };
        assert_eq!(window(&q, now).unwrap(), (5, 7));
        let q = Window {
            from: Some(8),
            to: Some(7),
        };
        assert_eq!(window(&q, now).unwrap_err().status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn summary_carries_both_ends_as_number_and_date() {
        let v = summary_doc(0, 1000, (1, 2, 3, 4));
        assert_eq!(v["from"], 0);
        assert_eq!(v["fromDate"], "1970-01-01T00:00:00.000Z");
        assert_eq!(v["toDate"], "1970-01-01T00:00:01.000Z");
        assert_eq!(
            (v["downloadCount"].clone(), v["uploadSize"].clone()),
            (json!(1), json!(4))
        );
    }

    #[test]
    fn filters_and_dump_have_their_fields() {
        let f = filter_doc();
        for k in ["download", "xrayDownload", "upload", "xrayUpload"] {
            assert!(f[k].is_boolean(), "{k}");
        }
        assert!(cluster_dump_text().contains("properties"));
    }

    #[test]
    fn domains_name_their_service_and_access_is_listed() {
        let all = domains_doc(None);
        let all = all.as_array().unwrap();
        assert_eq!(all.len(), DOMAINS.len());
        assert!(all.iter().any(|d| d["service"] == "access"));
        assert!(all
            .iter()
            .all(|d| d["id"].is_string() && d["name"].is_string() && d["service"].is_string()));
        let af = domains_doc(Some("artifactory"));
        assert!(af
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["service"] == "artifactory"));
        assert_eq!(display("artifact_property"), "Artifact property");
        assert_eq!(display(""), "");
        assert!(EVENT_SERVICE_ID.starts_with("jfevt@"));
    }

    #[test]
    fn package_types_match_by_name_or_fork_format() {
        assert!(is_type("nimmodel", "nimmodel"));
        assert!(is_type("HuggingFaceML", "huggingfaceml"));
        assert!(is_type("huggingface", "huggingfaceml"));
        assert!(!is_type("huggingface", "nimmodel"));
        assert!(!is_type("npm", "huggingfaceml"));
    }

    #[tokio::test]
    async fn fixed_errors_answer_their_status() {
        use axum::body::to_bytes;
        let r = security_entity(CompatUser(AuthExtension::default()))
            .await
            .into_response();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let r = mfe_version(CompatUser(AuthExtension::default()), Path("x".to_string())).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        #[allow(clippy::disallowed_methods)]
        let b = to_bytes(r.into_body(), 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&b).starts_with("Could not find provided mfe na"));
        let r = audit_v2(
            CompatUser(AuthExtension::default()),
            Path(("n".into(), "v".into())),
        )
        .await
        .into_response();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let r = artifact_builds(CompatUser(AuthExtension::default()), RawQuery(None)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let r = replication_jobs(
            CompatAdmin(AuthExtension::default()),
            Query(ReplicationQuery::default()),
        )
        .await
        .unwrap_err();
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        let ok = replication_jobs(
            CompatAdmin(AuthExtension::default()),
            Query(ReplicationQuery {
                started_after: Some("1".into()),
            }),
        )
        .await
        .unwrap();
        assert_eq!(ok.0, json!([]));
    }

    /// The `security/:a` catch-alls sit beside the named security routes and
    /// the `/artifactory/*rest` dispatcher: named routes keep winning, and a
    /// deeper path still reaches the dispatcher.
    #[tokio::test]
    async fn security_catch_alls_do_not_shadow_neighbours() {
        let hit = |s: u16| move || async move { StatusCode::from_u16(s).unwrap() };
        let app: Router = Router::new()
            .route("/artifactory/api/security/users", get(hit(201)))
            .route("/artifactory/api/security/users/{name}", get(hit(202)))
            .route(
                "/artifactory/api/security/keypair/{name}/public",
                get(hit(203)),
            )
            .route("/artifactory/api/security/{a}", get(hit(400)))
            .route("/artifactory/api/security/{a}/{b}", get(hit(400)))
            .route("/artifactory/{*rest}", get(hit(501)));
        for (path, want) in [
            ("/artifactory/api/security/users", 201),
            ("/artifactory/api/security/users/x", 202),
            ("/artifactory/api/security/keypair/k/public", 203),
            ("/artifactory/api/security/zz", 400),
            ("/artifactory/api/security/zz/yy", 400),
            ("/artifactory/api/security/zz/yy/xx", 501),
            ("/artifactory/api/security/users/x/y", 501),
            ("/artifactory/api/security/keypair/k", 400),
        ] {
            assert_eq!(
                status_of(app.clone(), "GET", path).await.as_u16(),
                want,
                "{path}"
            );
        }
    }

    #[test]
    fn routes_build() {
        let _ = routes();
    }

    #[tokio::test]
    async fn devops_agent_apis_answer_disabled() {
        let admin = || CompatAdmin(AuthExtension::default());
        let e = devops_errors_disabled(admin()).await;
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(e.messages, vec![DEVOPS_ERRORS_DISABLED.to_string()]);
        let r = devops_requests_disabled(admin()).await;
        assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(r.messages, vec![DEVOPS_REQUESTS_DISABLED.to_string()]);
    }
}
