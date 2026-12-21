//! Git LFS repositories under `/repository/<r>/` as Nexus serves them
//! (N7.4, REQ-NEXUS-FMT-B-028..030, 088, 089).
//!
//! Every gitlfs path is answered here; the native `/lfs` mount is not used.
//! Nexus has hosted gitlfs repositories only.
//!
//! - `POST info/lfs/objects/batch` → `{"transfer":"basic","objects":[...]}`:
//!   an upload hands out `upload` and `verify` actions on `<b>/<oid>` and
//!   `<b>/<oid>/verify` carrying the caller's own `Authorization`; a download
//!   hands out `download` for stored objects and a per-object `404` error for
//!   the others. A body that is no JSON → `422` with Jackson's parser text.
//! - `PUT <b>/<oid>` stores the object (write policy applies), `200` empty;
//!   `GET <b>/<oid>` serves it as `application/octet-stream`; HEAD → `404`
//!   (the fixed rule of [`crate::compat::nexus::head`]).
//! - `POST <b>/<oid>/verify` compares the declared size.
//! - `DELETE <b>/<oid>` is not a route (`404`, empty); a component delete
//!   removes the object.
//! - Every other `info/lfs/...` route → `404 {"message":"Not Found"}`.

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::head::{self, HeadRule};
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;

use super::nuget_hosted::{store_bytes, StoredFile};

const FORMAT: &str = "gitlfs";
const LFS_JSON: &str = "application/vnd.git-lfs+json";
const OCTET: &str = "application/octet-stream";
/// The largest object a PUT reads.
const MAX_OBJECT: usize = 1 << 30;
/// The largest batch or verify document read.
const MAX_DOC: usize = 16 << 20;
/// How long a handed-out action is valid.
const ACTION_TTL_SECS: i64 = 3600;
const MISSING_ON_SERVER: &str = "Object does not exist on the server";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
    pub base_url: &'a str,
}

/// A gitlfs path below the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LfsPath {
    /// `info/lfs/objects/batch`.
    Batch,
    /// Any other `info/lfs/...` route.
    OtherLfs,
    /// `<oid>`: the stored object.
    Object(String),
    /// `<oid>/verify`.
    Verify(String),
}

fn is_oid(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parses `path` (decoded, leading `/`).
pub fn parse(path: &str) -> Option<LfsPath> {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match segs.as_slice() {
        ["info", "lfs", "objects", "batch"] => Some(LfsPath::Batch),
        ["info", "lfs", ..] => Some(LfsPath::OtherLfs),
        [oid] if is_oid(oid) => Some(LfsPath::Object(oid.to_ascii_lowercase())),
        [oid, "verify"] if is_oid(oid) => Some(LfsPath::Verify(oid.to_ascii_lowercase())),
        _ => None,
    }
}

/// The message Jackson gives for a document it cannot parse, as Nexus
/// passes it on after `Cannot process JSON for Git LFS request: `.
pub fn parser_text(body: &[u8], err: &serde_json::Error) -> String {
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim_start();
    if trimmed.is_empty() {
        return "No content to map due to end-of-input".to_string();
    }
    let first = trimmed.chars().next().unwrap_or(' ');
    if first.is_alphabetic() || first == '_' {
        let token: String = trimmed
            .chars()
            .take_while(|c| {
                !c.is_whitespace() && !matches!(c, '{' | '}' | '[' | ']' | ',' | ':' | '"')
            })
            .collect();
        if !matches!(token.as_str(), "true" | "false" | "null") {
            return format!(
                "Unrecognized token '{token}': was expecting (JSON String, Number, Array, \
                 Object or token 'null', 'true' or 'false')"
            );
        }
    }
    err.to_string()
}

/// `expires_at` of an action handed out at `now`.
pub fn expires_at(now: chrono::DateTime<chrono::Utc>) -> String {
    (now + chrono::Duration::seconds(ACTION_TTL_SECS))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// One batch action.
fn action(href: String, auth: Option<&str>, expires: &str) -> Value {
    let mut a = json!({ "href": href, "expires_at": expires });
    if let Some(auth) = auth {
        a["header"] = json!({ "Authorization": auth });
    }
    a
}

/// The entry of one requested object: `stored` is whether it exists.
pub fn object_entry(
    repo_url: &str,
    upload: bool,
    oid: &str,
    size: &Value,
    stored: bool,
    auth: Option<&str>,
    expires: &str,
) -> Value {
    let href = format!("{repo_url}/{oid}");
    if upload {
        return json!({
            "oid": oid,
            "size": size,
            "authenticated": true,
            "actions": {
                "upload": action(href.clone(), auth, expires),
                "verify": action(format!("{href}/verify"), auth, expires),
            },
        });
    }
    if !stored {
        return json!({
            "oid": oid,
            "size": size,
            "error": {"code": 404, "message": MISSING_ON_SERVER},
        });
    }
    json!({
        "oid": oid,
        "size": size,
        "authenticated": true,
        "actions": { "download": action(href, auth, expires) },
    })
}

// ---------------------------------------------------------------- answers ----

fn lfs_answer(status: StatusCode, doc: &Value) -> Response {
    let body = doc.to_string();
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(LFS_JSON));
    resp
}

fn lfs_message(status: StatusCode, message: &str) -> Response {
    lfs_answer(status, &json!({ "message": message }))
}

fn empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// Answers every gitlfs request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Response {
    if *method == Method::HEAD {
        if let HeadRule::Fixed(status) = head::rule(FORMAT, path) {
            return head::fixed(status);
        }
    }
    let Some(route) = parse(path) else {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    };
    if ctx.repo.kind != NexusType::Hosted {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    }
    match (method.clone(), route) {
        (Method::POST, LfsPath::Batch) => batch(ctx, request).await,
        (_, LfsPath::Batch | LfsPath::OtherLfs) => lfs_message(StatusCode::NOT_FOUND, "Not Found"),
        (Method::PUT, LfsPath::Object(oid)) => upload(ctx, &oid, request).await,
        (Method::GET, LfsPath::Object(oid)) => download(ctx, &oid).await,
        (Method::HEAD, LfsPath::Object(_)) => head::fixed(StatusCode::NOT_FOUND),
        (Method::POST, LfsPath::Verify(oid)) => verify(ctx, &oid, request).await,
        (Method::DELETE, LfsPath::Object(_)) => empty(StatusCode::NOT_FOUND),
        _ => NexusError::html(StatusCode::NOT_FOUND).into_response(),
    }
}

/// The parsed JSON body of a batch or verify request, or the `422`.
async fn json_body(request: Request) -> Result<Value, Response> {
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: an LFS batch or verify request (JSON), capped at MAX_DOC (16 MiB); no
    // object content (#1608)
    let body = axum::body::to_bytes(request.into_body(), MAX_DOC)
        .await
        .map_err(|_| {
            NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large").into_response()
        })?;
    serde_json::from_slice::<Value>(&body).map_err(|e| {
        lfs_message(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!(
                "Cannot process JSON for Git LFS request: {}",
                parser_text(&body, &e)
            ),
        )
    })
}

async fn batch(ctx: &Ctx<'_>, request: Request) -> Response {
    let auth = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let doc = match json_body(request).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let upload = doc.get("operation").and_then(Value::as_str) == Some("upload");
    let repo_url = super::nuget::repo_base(ctx.base_url, &ctx.repo.repo.key);
    let expires = expires_at(chrono::Utc::now());
    let mut objects = Vec::new();
    for o in doc
        .get("objects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let oid = o.get("oid").and_then(Value::as_str).unwrap_or("");
        let size = o.get("size").cloned().unwrap_or(Value::Null);
        let stored = if upload || !is_oid(oid) {
            false
        } else {
            match row(&ctx.state.db, ctx.repo.repo.id, &oid.to_ascii_lowercase()).await {
                Ok(r) => r.is_some(),
                Err(e) => return db_error(e),
            }
        };
        objects.push(object_entry(
            &repo_url,
            upload,
            oid,
            &size,
            stored,
            auth.as_deref(),
            &expires,
        ));
    }
    lfs_answer(
        StatusCode::OK,
        &json!({ "transfer": "basic", "objects": objects }),
    )
}

async fn upload(ctx: &Ctx<'_>, oid: &str, request: Request) -> Response {
    let Some(user) = ctx.principal.user() else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    let user_id = user.user_id;
    let existed = match row(&ctx.state.db, ctx.repo.repo.id, oid).await {
        Ok(r) => r.is_some(),
        Err(e) => return db_error(e),
    };
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        FORMAT,
        &ctx.repo.repo.key,
        oid,
        existed,
    ) {
        return refusal;
    }
    #[allow(clippy::disallowed_methods)]
    let body: Bytes = match axum::body::to_bytes(request.into_body(), MAX_OBJECT).await {
        Ok(b) => b,
        Err(_) => {
            return NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large")
                .into_response()
        }
    };
    let name = format!("/{oid}");
    let stored = StoredFile {
        path: oid,
        name: &name,
        version: None,
        content_type: OCTET,
    };
    match store_bytes(ctx.state, ctx.repo, "gitlfs", user_id, &stored, body).await {
        Ok(_) => empty(StatusCode::OK),
        Err(resp) => resp,
    }
}

async fn download(ctx: &Ctx<'_>, oid: &str) -> Response {
    let row = match row(&ctx.state.db, ctx.repo.repo.id, oid).await {
        Ok(Some(r)) => r,
        Ok(None) => return NexusError::html(StatusCode::NOT_FOUND).into_response(),
        Err(e) => return db_error(e),
    };
    let storage = match ctx
        .state
        .storage_for_repo(&ctx.repo.repo.storage_location())
    {
        Ok(s) => s,
        Err(e) => return NexusError::from(e).into_response(),
    };
    let stream = match storage.get_stream(&row.storage_key).await {
        Ok(s) => s,
        Err(e) => return NexusError::from(e).into_response(),
    };
    let mut resp = Response::new(Body::from_stream(stream));
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(OCTET));
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    resp
}

/// The answer of a verify of `oid` declaring `declared`, `stored` the size
/// of the stored object.
pub fn verify_answer(oid: &str, declared: &Value, stored: Option<i64>) -> Response {
    match stored {
        None => lfs_message(StatusCode::NOT_FOUND, "Object does not exist"),
        Some(size) if declared.as_i64() == Some(size) => {
            lfs_answer(StatusCode::OK, &json!({ "oid": oid, "size": size }))
        }
        Some(_) => lfs_message(StatusCode::UNPROCESSABLE_ENTITY, "Sizes do not match"),
    }
}

async fn verify(ctx: &Ctx<'_>, oid: &str, request: Request) -> Response {
    let doc = match json_body(request).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let stored = match row(&ctx.state.db, ctx.repo.repo.id, oid).await {
        Ok(r) => r.map(|r| r.size_bytes),
        Err(e) => return db_error(e),
    };
    let declared = doc.get("size").cloned().unwrap_or(Value::Null);
    verify_answer(oid, &declared, stored)
}

// ----------------------------------------------------------------- hosted ----

#[derive(arsenal_store::FromRow)]
struct Row {
    #[allow(dead_code)]
    id: Uuid,
    size_bytes: i64,
    storage_key: String,
}

async fn row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    oid: &str,
) -> arsenal_store::Result<Option<Row>> {
    arsenal_store::query_as(
        "SELECT id, size_bytes, storage_key FROM artifacts \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repository_id)
    .bind(oid)
    .fetch_optional(db)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "6cccb61021d818347b0910e10654205aec9d7c62c7bc24b0a9737beeba09da5e";

    #[test]
    fn paths_are_parsed() {
        assert_eq!(parse("/info/lfs/objects/batch"), Some(LfsPath::Batch));
        assert_eq!(parse("/info/lfs/locks"), Some(LfsPath::OtherLfs));
        assert_eq!(
            parse(&format!("/info/lfs/objects/{OID}")),
            Some(LfsPath::OtherLfs)
        );
        assert_eq!(parse(&format!("/{OID}")), Some(LfsPath::Object(OID.into())));
        assert_eq!(
            parse(&format!("/{}", OID.to_uppercase())),
            Some(LfsPath::Object(OID.into()))
        );
        assert_eq!(
            parse(&format!("/{OID}/verify")),
            Some(LfsPath::Verify(OID.into()))
        );
        assert_eq!(parse("/readme.txt"), None);
        assert_eq!(parse(&format!("/{OID}/other")), None);
        assert_eq!(parse("/abc"), None);
    }

    fn err_of(body: &str) -> String {
        let e = serde_json::from_str::<Value>(body).unwrap_err();
        parser_text(body.as_bytes(), &e)
    }

    #[test]
    fn parser_text_mirrors_jackson_for_bare_tokens() {
        assert_eq!(
            err_of("nope"),
            "Unrecognized token 'nope': was expecting (JSON String, Number, Array, Object \
             or token 'null', 'true' or 'false')"
        );
        assert_eq!(err_of("  "), "No content to map due to end-of-input");
        // other errors fall back to the parser's own text
        assert!(!err_of("{\"a\":").is_empty());
        assert!(!err_of("true x").starts_with("Unrecognized"));
    }

    #[test]
    fn expiry_is_utc_seconds() {
        let t = chrono::DateTime::parse_from_rfc3339("2026-11-29T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(expires_at(t), "2026-11-29T11:00:00Z");
    }

    #[test]
    fn upload_entry_carries_upload_and_verify() {
        let e = object_entry(
            "http://h/repository/r",
            true,
            OID,
            &json!(7),
            false,
            Some("Basic x"),
            "E",
        );
        assert_eq!(e["authenticated"], json!(true));
        assert_eq!(
            e["actions"]["upload"],
            json!({"href": format!("http://h/repository/r/{OID}"), "expires_at": "E",
                   "header": {"Authorization": "Basic x"}})
        );
        assert_eq!(
            e["actions"]["verify"]["href"],
            json!(format!("http://h/repository/r/{OID}/verify"))
        );
    }

    #[test]
    fn download_entries() {
        let e = object_entry("u", false, OID, &json!(7), true, None, "E");
        assert_eq!(
            e["actions"].as_object().unwrap().keys().collect::<Vec<_>>(),
            vec!["download"]
        );
        assert!(e["actions"]["download"].get("header").is_none());
        let m = object_entry("u", false, OID, &json!(3), false, Some("a"), "E");
        assert_eq!(
            m,
            json!({"oid": OID, "size": 3, "error": {"code": 404, "message": MISSING_ON_SERVER}})
        );
    }

    #[test]
    fn verify_answers() {
        assert_eq!(
            verify_answer(OID, &json!(5), None).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            verify_answer(OID, &json!(5), Some(6)).status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let ok = verify_answer(OID, &json!(6), Some(6));
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.headers()[header::CONTENT_TYPE], LFS_JSON);
    }

    #[test]
    fn lfs_messages_are_lfs_json() {
        let r = lfs_message(StatusCode::NOT_FOUND, "Not Found");
        assert_eq!(r.headers()[header::CONTENT_TYPE], LFS_JSON);
    }
}
