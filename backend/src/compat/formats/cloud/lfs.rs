//! Git LFS (plan C9) under `$AF/api/lfs/<key>/...`.
//!
//! The native handler (`/lfs/<key>/...`) keeps objects in its own storage
//! keys and hands out hrefs into its own URL space. The original stores an
//! object as a plain item at `objects/<oid[0:2]>/<oid[2:4]>/<oid>` of the
//! repository and hands out content hrefs to it:
//!
//! - **Batch:** `objects/batch` answers `upload` actions into
//!   `$AF/<local>/objects/<aa>/<bb>/<oid>` (the repository itself, or a
//!   virtual's `defaultDeploymentRepo`) and `download` actions to the stored
//!   item (a virtual's first readable hosted member holding it); a missing
//!   object gets a per-object `error.code` `404`. An anonymous call is `401`.
//! - **Descriptor:** `GET objects/<oid>` with the LFS media type is
//!   `{oid, size}`; any other `GET`/`HEAD` serves the stored object.
//! - **Locks:** stay native; the list is filtered here by `path`, `id`,
//!   `limit` (the native list ignores them), see [`filter_locks`].

use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use super::chef::hosted;
use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::formats::hooks::{self, FmtRepo};
use crate::compat::formats::lang::{content_uri, readable, stored};
use crate::compat::formats::urls;
use crate::models::repository::RepositoryType;

const LFS_JSON: &str = "application/vnd.git-lfs+json";

/// Whether `oid` is a SHA-256 hex digest.
pub fn valid_oid(oid: &str) -> bool {
    oid.len() == 64 && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The repository path of an object: `objects/<aa>/<bb>/<oid>`.
pub fn object_path(oid: &str) -> String {
    let oid = oid.to_ascii_lowercase();
    format!("objects/{}/{}/{oid}", &oid[..2], &oid[2..4])
}

/// The content href of an object stored in `key`.
pub fn object_href(af: &str, key: &str, oid: &str) -> String {
    format!("{af}/{key}/{}", object_path(oid))
}

/// A request answered here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Batch,
    Object(String),
    /// The legacy (pre-batch) `POST objects {oid, size}`.
    Legacy,
    /// `POST objects/<oid>/verify`.
    Verify(String),
}

/// The route of `rest` (below the key); `None` hands it to the native
/// handler (locks, the native object `PUT`).
pub fn route(method: &Method, rest: &str) -> Option<Route> {
    let rest = rest.trim_matches('/');
    if *method == Method::POST && rest == "objects" {
        return Some(Route::Legacy);
    }
    if let Some(oid) = rest
        .strip_prefix("objects/")
        .and_then(|r| r.strip_suffix("/verify"))
        .filter(|oid| *method == Method::POST && valid_oid(oid))
    {
        return Some(Route::Verify(oid.to_ascii_lowercase()));
    }
    match (method, rest.split_once('/')) {
        (&Method::POST, Some(("objects", "batch"))) => Some(Route::Batch),
        (&Method::GET | &Method::HEAD, Some(("objects", oid))) if valid_oid(oid) => {
            Some(Route::Object(oid.to_ascii_lowercase()))
        }
        _ => None,
    }
}

/// The batch operation asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Upload,
    Download,
}

/// One object of a batch answer: `stored_in` is the repository holding it
/// (`None` = not stored), `upload_to` the repository an upload goes to.
pub struct Plan<'a> {
    pub af: &'a str,
    pub op: Operation,
    pub authorization: Option<&'a str>,
}

impl Plan<'_> {
    fn action(&self, href: String) -> Value {
        let mut action = json!({ "href": href, "expires_in": 3600 });
        if let Some(a) = self.authorization {
            action["header"] = json!({ "Authorization": a });
        }
        action
    }

    /// The answer for one object.
    pub fn object(
        &self,
        oid: &str,
        size: &Value,
        stored_in: Option<&str>,
        upload_to: Option<&str>,
    ) -> Value {
        if !valid_oid(oid) {
            return json!({ "oid": oid, "size": size,
                "error": { "code": 422, "message": "Invalid object id" } });
        }
        match (self.op, stored_in, upload_to) {
            (Operation::Download, Some(key), _) => json!({
                "oid": oid, "size": size, "authenticated": true,
                "actions": { "download": self.action(object_href(self.af, key, oid)) },
            }),
            (Operation::Download, None, _) => json!({ "oid": oid, "size": size,
                "error": { "code": 404, "message": "Object does not exist" } }),
            (Operation::Upload, Some(_), _) => {
                json!({ "oid": oid, "size": size, "authenticated": true })
            }
            (Operation::Upload, None, Some(key)) => json!({
                "oid": oid, "size": size, "authenticated": true,
                "actions": { "upload": self.action(object_href(self.af, key, oid)) },
            }),
            (Operation::Upload, None, None) => json!({ "oid": oid, "size": size,
                "error": { "code": 400,
                    "message": "No default deployment repository is configured" } }),
        }
    }
}

fn lfs_json(status: StatusCode, doc: Value) -> Response {
    let mut resp = (status, axum::Json(doc)).into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(LFS_JSON));
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn lfs_error(status: StatusCode, message: &str) -> Response {
    lfs_json(status, json!({ "message": message }))
}

fn unauthorized() -> Response {
    let mut resp = lfs_error(StatusCode::UNAUTHORIZED, "Authentication is required");
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Basic realm=\"Arsenal\""),
    );
    resp
}

/// The Git LFS API of a repository; `Err` hands anything else on.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(route) = route(request.method(), rest) else {
        return Err(Box::new(request));
    };
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "gitlfs")
    else {
        return Err(Box::new(request));
    };
    let headers = request.headers().clone();
    if !headers.contains_key(header::AUTHORIZATION) {
        return Ok(unauthorized());
    }
    if let Err(refusal) = readable(&headers, key).await {
        return Ok(refusal);
    }
    let af = urls::Bases::of_request(&headers, request.uri()).af;
    Ok(match route {
        Route::Batch => batch(state, &repo, &af, request).await,
        Route::Object(oid) => object(state, &repo, &oid, request).await,
        Route::Legacy => legacy(state, &repo, &af, request).await,
        Route::Verify(oid) => verify(state, &repo, &oid, &headers).await,
    })
}

/// The legacy object API: `202` with an upload action for an object the
/// repository does not hold, `200` without one for a stored object.
async fn legacy(state: &SharedState, repo: &FmtRepo, af: &str, request: Request) -> Response {
    let headers = request.headers().clone();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a legacy LFS object request (oid and size, JSON), capped at 1 MiB (#1608)
    let body: Bytes = match axum::body::to_bytes(request.into_body(), 1 << 20).await {
        Ok(b) => b,
        Err(_) => return lfs_error(StatusCode::PAYLOAD_TOO_LARGE, "Request too large"),
    };
    let Ok(doc) = serde_json::from_slice::<Value>(&body) else {
        return lfs_error(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    let oid = doc.get("oid").and_then(Value::as_str).unwrap_or_default();
    if !valid_oid(oid) {
        return lfs_error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid object id");
    }
    let oid = oid.to_ascii_lowercase();
    let size = doc.get("size").cloned().unwrap_or(json!(0));
    let holders = match holders(state, &headers, repo).await {
        Ok(h) => h,
        Err(resp) => return resp,
    };
    let stored_in = match find(state, &holders, &oid).await {
        Ok(found) => found.map(|(key, _)| key),
        Err(e) => return lfs_error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    let plan = Plan {
        af,
        op: Operation::Upload,
        authorization: headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok()),
    };
    let upload_to = upload_target(state, repo).await;
    let answer = plan.object(&oid, &size, stored_in.as_deref(), upload_to.as_deref());
    lfs_json(legacy_status(stored_in.is_some(), &answer), answer)
}

/// `200` for a stored object, `202` when an upload action is handed out,
/// otherwise the per-object error code.
pub fn legacy_status(stored: bool, answer: &Value) -> StatusCode {
    if stored {
        return StatusCode::OK;
    }
    answer
        .pointer("/error/code")
        .and_then(Value::as_u64)
        .and_then(|c| StatusCode::from_u16(c as u16).ok())
        .unwrap_or(StatusCode::ACCEPTED)
}

/// `POST objects/<oid>/verify`: `200` once stored, `404` naming the oid.
async fn verify(state: &SharedState, repo: &FmtRepo, oid: &str, headers: &HeaderMap) -> Response {
    let holders = match holders(state, headers, repo).await {
        Ok(h) => h,
        Err(resp) => return resp,
    };
    match find(state, &holders, oid).await {
        Ok(Some((_, size))) => lfs_json(StatusCode::OK, json!({ "oid": oid, "size": size })),
        Ok(None) => lfs_error(
            StatusCode::NOT_FOUND,
            &format!("Object {oid} does not exist"),
        ),
        Err(e) => lfs_error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn batch(state: &SharedState, repo: &FmtRepo, af: &str, request: Request) -> Response {
    let headers = request.headers().clone();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: an LFS batch request (oids and sizes, JSON), capped at 16 MiB; no object
    // content (#1608)
    let body: Bytes = match axum::body::to_bytes(request.into_body(), 16 << 20).await {
        Ok(b) => b,
        Err(_) => return lfs_error(StatusCode::PAYLOAD_TOO_LARGE, "Request too large"),
    };
    let Ok(doc) = serde_json::from_slice::<Value>(&body) else {
        return lfs_error(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    let op = match doc.get("operation").and_then(Value::as_str) {
        Some("upload") => Operation::Upload,
        Some("download") => Operation::Download,
        other => {
            return lfs_error(
                StatusCode::BAD_REQUEST,
                &format!("Unsupported operation: {}", other.unwrap_or("")),
            )
        }
    };
    let holders = match holders(state, &headers, repo).await {
        Ok(h) => h,
        Err(resp) => return resp,
    };
    let upload_to = upload_target(state, repo).await;
    let plan = Plan {
        af,
        op,
        authorization: headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok()),
    };
    let mut objects = Vec::new();
    for o in doc
        .get("objects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let oid = o.get("oid").and_then(Value::as_str).unwrap_or_default();
        let size = o.get("size").cloned().unwrap_or(json!(0));
        let stored_in = if valid_oid(oid) {
            match find(state, &holders, oid).await {
                Ok(found) => found.map(|(key, _)| key),
                Err(e) => return lfs_error(StatusCode::INTERNAL_SERVER_ERROR, &e),
            }
        } else {
            None
        };
        objects.push(plan.object(oid, &size, stored_in.as_deref(), upload_to.as_deref()));
    }
    lfs_json(
        StatusCode::OK,
        json!({ "transfer": "basic", "objects": objects }),
    )
}

async fn object(state: &SharedState, repo: &FmtRepo, oid: &str, request: Request) -> Response {
    let headers = request.headers().clone();
    let holders = match holders(state, &headers, repo).await {
        Ok(h) => h,
        Err(resp) => return resp,
    };
    let found = match find(state, &holders, oid).await {
        Ok(Some(f)) => f,
        Ok(None) => return lfs_error(StatusCode::NOT_FOUND, "Object does not exist"),
        Err(e) => return lfs_error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    if wants_descriptor(&headers) {
        return lfs_json(StatusCode::OK, json!({ "oid": oid, "size": found.1 }));
    }
    stored(request, &content_uri(&found.0, &object_path(oid))).await
}

/// Whether the caller asks for the JSON descriptor rather than the bytes.
pub fn wants_descriptor(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("git-lfs") || a.contains("application/json"))
}

/// The repositories an object may be stored in: the repository itself, or a
/// virtual's readable hosted members (in member order).
async fn holders(
    state: &SharedState,
    headers: &HeaderMap,
    repo: &FmtRepo,
) -> Result<Vec<(Uuid, String)>, Response> {
    if hosted(&repo.rclass) {
        return Ok(vec![(repo.id, repo.key.clone())]);
    }
    if repo.rclass != "virtual" {
        return Ok(Vec::new());
    }
    let members = proxy_helpers::fetch_virtual_members(&state.db, repo.id).await?;
    let mut out = Vec::new();
    for m in members {
        if m.repo_type != RepositoryType::Remote && readable(headers, &m.key).await.is_ok() {
            out.push((m.id, m.key));
        }
    }
    Ok(out)
}

/// The repository an upload goes to: a hosted repository itself, a virtual's
/// hosted `defaultDeploymentRepo`.
async fn upload_target(state: &SharedState, repo: &FmtRepo) -> Option<String> {
    if hosted(&repo.rclass) {
        return Some(repo.key.clone());
    }
    let key = repo
        .config
        .get("defaultDeploymentRepo")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())?;
    hooks::repo(state, key)
        .await
        .filter(|r| hosted(&r.rclass))
        .map(|r| r.key)
}

/// The first holder storing `oid`, with the object's size.
async fn find(
    state: &SharedState,
    holders: &[(Uuid, String)],
    oid: &str,
) -> Result<Option<(String, i64)>, String> {
    let path = object_path(oid);
    for (id, key) in holders {
        let size: Option<i64> = arsenal_store::query_scalar(
            "SELECT size_bytes FROM artifacts \
             WHERE repository_id = $1 AND path = $2 AND is_deleted = false LIMIT 1",
        )
        .bind(id)
        .bind(&path)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        if let Some(size) = size {
            return Ok(Some((key.clone(), size)));
        }
    }
    Ok(None)
}

// -------------------------------------------------------------------- locks ----

/// Whether `rest` is the lock list.
pub fn is_lock_list(method: &Method, rest: &str) -> bool {
    *method == Method::GET && rest.trim_matches('/') == "locks"
}

/// The native lock list narrowed by the `path`, `id` and `limit` query
/// parameters of the Git LFS locking API.
pub fn filter_locks(mut doc: Value, query: Option<&str>) -> Value {
    let params: Vec<(String, String)> = query
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default();
    let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let (path, id) = (get("path"), get("id"));
    let limit = get("limit").and_then(|l| l.parse::<usize>().ok());
    if let Some(locks) = doc.get_mut("locks").and_then(Value::as_array_mut) {
        locks.retain(|l| {
            path.is_none_or(|p| l.get("path").and_then(Value::as_str) == Some(p))
                && id.is_none_or(|i| l.get("id").and_then(Value::as_str) == Some(i))
        });
        if let Some(n) = limit.filter(|n| *n > 0) {
            locks.truncate(n);
        }
    }
    doc
}

/// Apply [`filter_locks`] to a native lock list answer.
pub async fn after_forward(
    method: &Method,
    rest: &str,
    query: Option<&str>,
    resp: Response,
) -> Response {
    if !is_lock_list(method, rest) || !resp.status().is_success() || query.is_none() {
        return resp;
    }
    let (parts, body) = resp.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a native LFS lock list (JSON), capped at 16 MiB (#1608)
    let Ok(bytes) = axum::body::to_bytes(body, 16 << 20).await
    else {
        return lfs_error(StatusCode::INTERNAL_SERVER_ERROR, "Unreadable lock list");
    };
    let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    };
    let body = serde_json::to_vec(&filter_locks(doc, query)).unwrap_or_default();
    let mut parts = parts;
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(body))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "e395a09043941f1dc6b1b42142380264a7c0bd9cec89e3e37df06df2cbe79311";

    #[test]
    fn object_paths_are_sharded() {
        assert_eq!(object_path(OID), format!("objects/e3/95/{OID}"));
        assert_eq!(
            object_href("http://h/artifactory", "r", &OID.to_uppercase()),
            format!("http://h/artifactory/r/objects/e3/95/{OID}")
        );
    }

    #[test]
    fn routes() {
        assert_eq!(route(&Method::POST, "objects/batch"), Some(Route::Batch));
        assert_eq!(
            route(&Method::GET, &format!("objects/{OID}")),
            Some(Route::Object(OID.into()))
        );
        assert_eq!(route(&Method::GET, "objects/abc"), None);
        assert_eq!(route(&Method::PUT, &format!("objects/{OID}")), None);
        assert_eq!(route(&Method::POST, "locks"), None);
        assert_eq!(route(&Method::GET, "objects/batch"), None);
        assert_eq!(route(&Method::POST, "objects"), Some(Route::Legacy));
        assert_eq!(
            route(&Method::POST, &format!("objects/{OID}/verify")),
            Some(Route::Verify(OID.into()))
        );
        assert_eq!(route(&Method::POST, "objects/abc/verify"), None);
        assert_eq!(route(&Method::GET, "objects"), None);
    }

    #[test]
    fn legacy_statuses() {
        let up = plan(Operation::Upload);
        assert_eq!(
            legacy_status(false, &up.object(OID, &json!(3), None, Some("l"))),
            StatusCode::ACCEPTED
        );
        assert_eq!(
            legacy_status(true, &up.object(OID, &json!(3), Some("l"), Some("l"))),
            StatusCode::OK
        );
        assert_eq!(
            legacy_status(false, &up.object(OID, &json!(3), None, None)),
            StatusCode::BAD_REQUEST
        );
    }

    fn plan(op: Operation) -> Plan<'static> {
        Plan {
            af: "http://h/artifactory",
            op,
            authorization: Some("Basic eA=="),
        }
    }

    #[test]
    fn download_of_a_stored_object_points_at_the_holder() {
        let o = plan(Operation::Download).object(OID, &json!(3), Some("m"), Some("l"));
        assert_eq!(
            o["actions"]["download"]["href"],
            format!("http://h/artifactory/m/objects/e3/95/{OID}")
        );
        assert_eq!(
            o["actions"]["download"]["header"]["Authorization"],
            "Basic eA=="
        );
    }

    #[test]
    fn download_of_a_missing_object_is_a_404_error() {
        let o = plan(Operation::Download).object(OID, &json!(3), None, Some("l"));
        assert_eq!(o["error"]["code"], 404);
        assert!(o.get("actions").is_none());
    }

    #[test]
    fn upload_goes_to_the_target_unless_stored() {
        let up = plan(Operation::Upload);
        let o = up.object(OID, &json!(3), None, Some("l"));
        assert_eq!(
            o["actions"]["upload"]["href"],
            format!("http://h/artifactory/l/objects/e3/95/{OID}")
        );
        assert!(up
            .object(OID, &json!(3), Some("l"), Some("l"))
            .get("actions")
            .is_none());
        assert_eq!(up.object(OID, &json!(3), None, None)["error"]["code"], 400);
        assert_eq!(
            up.object("xyz", &json!(3), None, Some("l"))["error"]["code"],
            422
        );
    }

    #[test]
    fn anonymous_plan_has_no_header() {
        let p = Plan {
            af: "a",
            op: Operation::Download,
            authorization: None,
        };
        assert!(
            p.object(OID, &json!(1), Some("k"), None)["actions"]["download"]
                .get("header")
                .is_none()
        );
    }

    #[test]
    fn descriptor_is_asked_by_media_type() {
        let mut h = HeaderMap::new();
        assert!(!wants_descriptor(&h));
        h.insert(header::ACCEPT, HeaderValue::from_static(LFS_JSON));
        assert!(wants_descriptor(&h));
    }

    #[test]
    fn lock_list_filters() {
        let doc = json!({"locks": [
            {"id": "1", "path": "a/b.bin"},
            {"id": "2", "path": "c.bin"},
        ], "next_cursor": null});
        let f = |q| {
            filter_locks(doc.clone(), Some(q))["locks"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(f("path=a%2Fb.bin"), 1);
        assert_eq!(f("path=nope.bin"), 0);
        assert_eq!(f("id=2"), 1);
        assert_eq!(f("limit=1"), 1);
        assert_eq!(f("cursor=x"), 2);
        assert!(is_lock_list(&Method::GET, "locks"));
        assert!(!is_lock_list(&Method::POST, "locks"));
    }

    #[tokio::test]
    async fn after_forward_filters_only_lock_lists() {
        let body = json!({"locks": [{"id": "1", "path": "x"}]}).to_string();
        let resp = Response::new(axum::body::Body::from(body.clone()));
        let out = after_forward(&Method::GET, "locks", Some("path=y"), resp).await;
        #[allow(clippy::disallowed_methods)]
        let b = axum::body::to_bytes(out.into_body(), 1 << 20)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["locks"].as_array().unwrap().len(), 0);

        let resp = Response::new(axum::body::Body::from(body.clone()));
        let out = after_forward(&Method::POST, "locks/verify", Some("path=y"), resp).await;
        #[allow(clippy::disallowed_methods)]
        let b = axum::body::to_bytes(out.into_body(), 1 << 20)
            .await
            .unwrap();
        assert_eq!(b, body.as_bytes());
    }
}
