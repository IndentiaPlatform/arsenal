//! Harbor 2.0 REST views over the same repositories, tags and permissions
//! as /v2. A project is a container repository key, an image is its child.
use axum::{
    body::Bytes,
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode as Status, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get},
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    api::{middleware::auth::AuthExtension, SharedState},
    compat::auth::{self, CompatAuthState, CompatUser},
    models::repository::{Repository, RepositoryVisibility},
};

mod catalog;
mod projects;
mod robots;
#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;

pub(super) fn routes(state: &SharedState) -> Router<SharedState> {
    let protected = endpoints()
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(
            CompatAuthState::new(state),
            auth::compat_auth_middleware,
        ));
    protected
        .route("/api/v2.0/ping", get(|| async { "Pong" }))
        .route("/api/v2.0/health", get(health))
        .layer(middleware::from_fn(envelope))
}

fn endpoints() -> Router<SharedState> {
    Router::new()
        .route("/api/v2.0/systeminfo", get(system_info))
        .route("/api/v2.0/users/current", get(current_user))
        .route("/api/v2.0/statistics", get(projects::statistics))
        .route("/api/v2.0/search", get(projects::search))
        .route(
            "/api/v2.0/projects",
            get(projects::list).head(projects::head).post(projects::create),
        )
        .route(
            "/api/v2.0/projects/{project}",
            get(projects::get).put(projects::update),
        )
        .route(
            "/api/v2.0/projects/{project}/summary",
            get(projects::summary),
        )
        .route(
            "/api/v2.0/projects/{project}/metadatas",
            get(projects::metadata),
        )
        .route(
            "/api/v2.0/projects/{project}/metadatas/{key}",
            get(projects::metadata_key).put(projects::update_metadata),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories",
            get(catalog::repositories),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories/{image}",
            get(catalog::repository),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories/{image}/artifacts",
            get(catalog::artifacts),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories/{image}/artifacts/{reference}",
            get(catalog::artifact).delete(catalog::delete_artifact),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories/{image}/artifacts/{reference}/scan",
            axum::routing::post(catalog::scans::trigger),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories/{image}/artifacts/{reference}/additions/vulnerabilities",
            get(catalog::scans::report),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories/{image}/artifacts/{reference}/tags",
            get(catalog::tags).post(catalog::create_tag),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories/{image}/artifacts/{reference}/tags/{tag}",
            axum::routing::delete(catalog::delete_tag),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories/{image}/artifacts/{reference}/labels",
            axum::routing::post(catalog::attach_label),
        )
        .route(
            "/api/v2.0/projects/{project}/repositories/{image}/artifacts/{reference}/labels/{id}",
            axum::routing::delete(catalog::detach_label),
        )
        .route(
            "/api/v2.0/labels",
            get(catalog::labels).post(catalog::create_label),
        )
        .route(
            "/api/v2.0/labels/{id}",
            get(catalog::label).put(catalog::update_label).delete(catalog::delete_label),
        )
        .route("/api/v2.0/robots", get(robots::list).post(robots::create))
        .route(
            "/api/v2.0/robots/{id}",
            get(robots::get).put(robots::update).delete(robots::delete),
        )
        .route(
            "/api/v2.0/{*path}",
            any(|| async { Status::NOT_IMPLEMENTED }),
        )
}

async fn health(State(state): State<SharedState>) -> Json<Value> {
    let db = arsenal_store::query_scalar::<_, i64>("SELECT 1")
        .fetch_one(&state.db)
        .await;
    let status = if db.is_ok() { "healthy" } else { "unhealthy" };
    Json(
        json!({"status":status,"components":[{"name":"core","status":"healthy"},{"name":"database","status":status}]}),
    )
}

async fn system_info(_: CompatUser) -> Json<Value> {
    Json(
        json!({"harbor_version":format!("Arsenal {}", env!("CARGO_PKG_VERSION")),
        "project_creation_restriction":"adminonly","robot_name_prefix":robots::PREFIX}),
    )
}

async fn current_user(CompatUser(user): CompatUser) -> Json<Value> {
    Json(
        json!({"user_id":short_id(user.user_id), "username":user.username,
        "email":user.email,"sysadmin_flag":auth::is_unscoped_admin(&user)}),
    )
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone)]
struct Error(Status, &'static str);
impl From<crate::error::AppError> for Error {
    fn from(e: crate::error::AppError) -> Self {
        let (status, _) = e.status_and_code();
        Self(
            status,
            status
                .canonical_reason()
                .unwrap_or("Arsenal request failed"),
        )
    }
}
impl From<arsenal_store::Error> for Error {
    fn from(e: arsenal_store::Error) -> Self {
        tracing::error!(error = %e, "Harbor registry query failed");
        Self(Status::SERVICE_UNAVAILABLE, "Registry unavailable")
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let code = match self.0 {
            Status::BAD_REQUEST | Status::UNPROCESSABLE_ENTITY => "BAD_REQUEST",
            Status::UNAUTHORIZED => "UNAUTHORIZED",
            Status::FORBIDDEN => "FORBIDDEN",
            Status::NOT_FOUND => "NOT_FOUND",
            Status::PAYLOAD_TOO_LARGE => "PAYLOAD_TOO_LARGE",
            Status::NOT_ACCEPTABLE => "NOT_ACCEPTABLE",
            Status::CONFLICT => "CONFLICT",
            Status::PRECONDITION_FAILED => "PRECONDITION_FAILED",
            Status::METHOD_NOT_ALLOWED => "METHOD_NOT_ALLOWED",
            Status::NOT_IMPLEMENTED => "NOT_IMPLEMENTED",
            Status::SERVICE_UNAVAILABLE => "SERVICE_UNAVAILABLE",
            Status::TOO_MANY_REQUESTS => "TOO_MANY_REQUESTS",
            _ => "INTERNAL_SERVER_ERROR",
        };
        let mut r = (
            self.0,
            Json(json!({"errors":[{"code":code,"message":self.1}]})),
        )
            .into_response();
        r.extensions_mut().insert(self);
        r
    }
}
const MISSING: Error = Error(Status::NOT_FOUND, "Resource not found");
const INVALID: Error = Error(Status::BAD_REQUEST, "Invalid request");
const UNSUPPORTED: Error = Error(Status::NOT_IMPLEMENTED, "Unsupported Harbor option");

/// Include authentication failures and extractor rejections in the same API
/// contract. Preserve challenge and backoff even when replacing the body.
async fn envelope(req: Request, next: Next) -> Response {
    let r = next.run(req).await;
    let status = r.status();
    if !(status.is_client_error() || status.is_server_error())
        || r.extensions().get::<Error>().is_some()
    {
        return r;
    }
    let mut error = Error(
        status,
        status.canonical_reason().unwrap_or("Request failed"),
    )
    .into_response();
    for h in [header::WWW_AUTHENTICATE, header::RETRY_AFTER, header::ALLOW] {
        if let Some(value) = r.headers().get(&h) {
            error.headers_mut().insert(h, value.clone());
        }
    }
    error
}

/// Stable positive ids within the exact range of a JavaScript integer. Never
/// use these as authorization evidence. Resolve within the visible set only.
fn id(key: &[u8]) -> i64 {
    let hash = Sha256::digest(key);
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&hash[..8]);
    ((u64::from_be_bytes(bytes) >> 12) + 1) as i64
}

// The Harbor Project schema uses int32 even when nested objects repeat
// this field as int64. A collision on lookup must be resolved by name.
fn short_id(key: Uuid) -> i64 {
    1 + id(key.as_bytes()) % i64::from(i32::MAX)
}

fn created(path: String, body: Value) -> Result<Response> {
    let location = HeaderValue::from_str(&path).map_err(|_| INVALID)?;
    Ok((Status::CREATED, [(header::LOCATION, location)], Json(body)).into_response())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct List {
    page: Option<usize>,
    page_size: Option<usize>,
    name: Option<String>,
    public: Option<bool>,
    q: Option<String>,
    sort: Option<String>,
    scope: Option<String>,
    project_id: Option<i64>,
    with_tag: Option<bool>,
    with_label: Option<bool>,
    with_scan_overview: bool,
    with_signature: bool,
    with_sbom_overview: bool,
    with_accessory: bool,
    with_immutable_status: bool,
}

impl List {
    fn filter(&self, allowed: &[&str]) -> Result<Vec<(&str, &str, bool)>> {
        let mut out = vec![];
        for term in self
            .q
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .filter(|s| !s.is_empty())
        {
            let (field, value) = term.split_once('=').ok_or(INVALID)?;
            if !allowed.contains(&field) {
                return Err(UNSUPPORTED);
            }
            let fuzzy = value.starts_with('~');
            let value = value.strip_prefix('~').unwrap_or(value);
            if value.starts_with(['[', '{', '(']) {
                return Err(UNSUPPORTED);
            }
            out.push((field, value, fuzzy));
        }
        Ok(out)
    }

    fn send(&self, uri: Uri, mut rows: Vec<Value>, fields: &[&str]) -> Result<Response> {
        let page = self.page.unwrap_or(1);
        let size = self.page_size.unwrap_or(10);
        if !(1..=100).contains(&size) || page == 0 {
            return Err(INVALID);
        }
        if let Some(sort) = self.sort.as_deref() {
            for order in sort.split(',').rev() {
                let field = order.strip_prefix('-').unwrap_or(order);
                if !fields.contains(&field) {
                    return Err(UNSUPPORTED);
                }
                rows.sort_by(|a, b| {
                    let ordering = match (a[field].as_i64(), b[field].as_i64()) {
                        (Some(l), Some(r)) => l.cmp(&r),
                        _ => a[field].as_str().cmp(&b[field].as_str()),
                    };
                    if field == order {
                        ordering
                    } else {
                        ordering.reverse()
                    }
                });
            }
        }
        let total = rows.len();
        let start = (page - 1).checked_mul(size).ok_or(INVALID)?;
        let link = |n: usize, rel: &str| {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            for (k, v) in url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes()) {
                if k != "page" {
                    query.append_pair(&k, &v);
                }
            }
            query.append_pair("page", &n.to_string());
            format!("<{}?{}>; rel=\"{}\"", uri.path(), query.finish(), rel)
        };
        let mut links = vec![];
        if page > 1 {
            links.push(link(page - 1, "prev"));
        }
        if start.saturating_add(size) < total {
            links.push(link(page + 1, "next"));
        }
        let data = rows.into_iter().skip(start).take(size).collect::<Vec<_>>();
        let mut resp = Json(data).into_response();
        resp.headers_mut()
            .insert("x-total-count", HeaderValue::from(total));
        if !links.is_empty() {
            resp.headers_mut().insert(
                header::LINK,
                HeaderValue::from_str(&links.join(", ")).map_err(|_| INVALID)?,
            );
        }
        Ok(resp)
    }
}

fn matches(value: &str, expected: &str, fuzzy: bool) -> bool {
    if fuzzy {
        value.contains(expected)
    } else {
        value == expected
    }
}
