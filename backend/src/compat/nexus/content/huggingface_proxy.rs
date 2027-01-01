//! huggingface proxies under `/repository/<hf>/` as Nexus serves them
//! (N7.7, REQ-NEXUS-FMT-B-039..042, 086, 087).
//!
//! Nexus has huggingface proxies only. Every path is answered here over the
//! native proxy cache (negative cache and stale-if-error come with it):
//!
//! - `api/whoami-v2` → the caller as a hub user (anonymous `401`),
//!   `api/token` → `{"token":"HuggingFaceToken.<uuid>"}`;
//! - the hub metadata routes pass the upstream document through
//!   byte-identically: the model info `api/models/[<ns>/]<repo>`, and
//!   `refs`, `tree/<rev>[/<path>]`, `commits/<rev>`, `revision/<rev>` below
//!   `api/{models,datasets,spaces}/[<ns>/]<repo>`, plus
//!   `api/agent-harnesses`;
//! - the bare dataset/space info routes are `400`, `paths-info/<rev>` is
//!   `400` on GET and `405` on POST;
//! - the Xet routes (`xet-read-token/<rev>`, `xet/xorb/...`,
//!   `xet/cas/<v>/reconstructions/<hash>`) are `400` without a transfer
//!   token;
//! - `[datasets/|spaces/][<ns>/]<repo>/resolve/<rev>/<path>` serves the file
//!   with its content type, `X-Linked-Size`, a quoted ETag and
//!   `Content-Disposition: attachment`.

use axum::{
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::json;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::Resolved;
use crate::compat::nexus::security::realm_tokens;

use super::r_hosted::{bytes_answer, proxy_bytes, proxy_file};

/// The bearer realm of huggingface tokens.
pub const REALM: &str = "HuggingFaceToken";

const JSON: &str = "application/json";
const NO_TRANSFER_TOKEN: &str = "Xet transfer token required";
const BARE_INFO: &str = "Repository info is only available for models";
const PATHS_INFO: &str = "paths-info requires POST form data";

/// The repository actions below `api/<kind>/[<ns>/]<repo>/`.
const ACTIONS: &[&str] = &[
    "refs",
    "tree",
    "commits",
    "revision",
    "paths-info",
    "xet-read-token",
];

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
}

/// A huggingface path below the repository.
#[derive(Debug, PartialEq, Eq)]
pub enum HfPath {
    WhoAmI,
    Token,
    /// A hub document passed through byte-identically.
    Metadata,
    /// A repository file (`.../resolve/<rev>/<path>`).
    Resolve,
    /// `paths-info/<rev>`: GET 400, POST 405.
    PathsInfo,
    /// Answered `400` (bare dataset/space info, Xet routes).
    BadRequest(&'static str),
    /// Not a hub route.
    Outside,
}

/// Classifies `path` (with or without a leading `/`).
pub fn parse(path: &str) -> HfPath {
    let p = path.trim_start_matches('/');
    let segs: Vec<&str> = p.split('/').collect();
    if segs.iter().any(|s| s.is_empty()) {
        return HfPath::Outside;
    }
    match segs.as_slice() {
        ["api", "whoami-v2"] => HfPath::WhoAmI,
        ["api", "token"] => HfPath::Token,
        ["api", "agent-harnesses"] => HfPath::Metadata,
        ["api", kind @ ("models" | "datasets" | "spaces"), rest @ ..] => api_route(kind, rest),
        ["xet", "xorb", _] | ["xet", "xorb", _, _] => HfPath::BadRequest(NO_TRANSFER_TOKEN),
        ["xet", "cas", _, "reconstructions", _] => HfPath::BadRequest(NO_TRANSFER_TOKEN),
        ["datasets" | "spaces", rest @ ..] => resolve_route(rest),
        rest => resolve_route(rest),
    }
}

/// The repository id length (1 or 2 segments) of `rest` when its next
/// segment is one of `actions`.
fn split_repo(rest: &[&str], actions: &[&str]) -> Option<usize> {
    if rest.len() >= 2 && actions.contains(&rest[1]) {
        Some(1)
    } else if rest.len() >= 3 && actions.contains(&rest[2]) {
        Some(2)
    } else {
        None
    }
}

fn api_route(kind: &str, rest: &[&str]) -> HfPath {
    let Some(n) = split_repo(rest, ACTIONS) else {
        return match rest.len() {
            1 | 2 if kind == "models" => HfPath::Metadata,
            1 | 2 => HfPath::BadRequest(BARE_INFO),
            _ => HfPath::Outside,
        };
    };
    let after = &rest[n + 1..];
    match (rest[n], after.len()) {
        ("refs", 0) => HfPath::Metadata,
        ("tree", l) if l >= 1 => HfPath::Metadata,
        ("commits" | "revision", 1) => HfPath::Metadata,
        ("paths-info", 1) => HfPath::PathsInfo,
        ("xet-read-token", 1) => HfPath::BadRequest(NO_TRANSFER_TOKEN),
        _ => HfPath::Outside,
    }
}

fn resolve_route(rest: &[&str]) -> HfPath {
    match split_repo(rest, &["resolve"]) {
        // `resolve`, the revision and at least one path segment.
        Some(n) if rest.len() >= n + 3 => HfPath::Resolve,
        _ => HfPath::Outside,
    }
}

/// The content type of a resolved file, from its name.
pub fn content_type(path: &str) -> &'static str {
    mime_guess::from_path(path)
        .first_raw()
        .unwrap_or("application/octet-stream")
}

/// `etag` as a strong, quoted entity tag.
pub fn quoted_etag(etag: &str) -> String {
    let t = etag.trim();
    let t = t.strip_prefix("W/").unwrap_or(t);
    format!("\"{}\"", t.trim_matches('"'))
}

/// The `whoami-v2` document of `user`.
pub fn whoami(user: &str) -> serde_json::Value {
    json!({
        "name": user,
        "type": "user",
        "orgs": [],
        "auth": {"accessToken": {"role": "read", "displayName": user}},
    })
}

fn not_found() -> Response {
    NexusError::html(StatusCode::NOT_FOUND).into_response()
}

fn json_answer(doc: &serde_json::Value, head: bool) -> Response {
    bytes_answer(StatusCode::OK, doc.to_string().into_bytes(), JSON, head)
}

fn plain(status: StatusCode, text: &str) -> Response {
    NexusError::plain(status, text).into_response()
}

/// Adds the linked-content headers of a resolve answer.
fn linked(resp: Response) -> Response {
    let (mut parts, body) = resp.into_parts();
    let h = &mut parts.headers;
    if let Some(len) = h.get(header::CONTENT_LENGTH).cloned() {
        h.insert("x-linked-size", len);
    }
    let tag = h
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(quoted_etag);
    if let Some(v) = tag.and_then(|t| HeaderValue::from_str(&t).ok()) {
        h.insert(header::ETAG, v);
    }
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment"),
    );
    Response::from_parts(parts, body)
}

async fn token(ctx: &Ctx<'_>, head: bool) -> Response {
    let Some(user) = ctx.principal.user() else {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    };
    match realm_tokens::issue(&ctx.state.db, user.user_id, REALM).await {
        Ok(key) => json_answer(&json!({"token": realm_tokens::token(REALM, key)}), head),
        Err(e) => NexusError::from(crate::error::AppError::Database(e.to_string())).into_response(),
    }
}

/// Answers every huggingface request of `ctx.repo`.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    _request: Request,
) -> Response {
    if ctx.repo.kind != NexusType::Proxy {
        return not_found();
    }
    let route = parse(path);
    let read = matches!(*method, Method::GET | Method::HEAD);
    if !read {
        return match route {
            HfPath::Outside => not_found(),
            _ => plain(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
        };
    }
    let head = *method == Method::HEAD;
    let path = path.trim_start_matches('/');
    let result = match route {
        HfPath::Outside => return not_found(),
        HfPath::WhoAmI => {
            return match ctx.principal.user() {
                Some(user) => json_answer(&whoami(&user.username), head),
                None => NexusError::html(StatusCode::UNAUTHORIZED).into_response(),
            }
        }
        HfPath::Token => return token(ctx, head).await,
        HfPath::BadRequest(text) => return plain(StatusCode::BAD_REQUEST, text),
        HfPath::PathsInfo => return plain(StatusCode::BAD_REQUEST, PATHS_INFO),
        HfPath::Metadata => proxy_bytes(ctx.state, ctx.repo, path)
            .await
            .map(|b| b.map(|b| bytes_answer(StatusCode::OK, b.to_vec(), JSON, head))),
        HfPath::Resolve => proxy_file(ctx.state, ctx.repo, path, content_type(path), head)
            .await
            .map(|r| r.map(linked)),
    };
    match result {
        Ok(Some(resp)) => resp,
        Ok(None) => not_found(),
        Err(resp) => resp,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_account_routes() {
        assert_eq!(parse("/api/whoami-v2"), HfPath::WhoAmI);
        assert_eq!(parse("api/token"), HfPath::Token);
        assert_eq!(parse("/api/agent-harnesses"), HfPath::Metadata);
    }

    #[test]
    fn classifies_the_metadata_routes() {
        for p in [
            "api/models/epns/m1",
            "api/models/m1",
            "api/models/epns/m1/refs",
            "api/models/epns/m1/tree/main",
            "api/models/epns/m1/tree/main/sub/dir",
            "api/models/epns/m1/commits/main",
            "api/models/m1/revision/main",
            "api/models/m1/refs",
            "api/models/m1/tree/main",
            "api/datasets/epns/d1/refs",
            "api/datasets/d1/revision/main",
            "api/spaces/epns/s1/commits/main",
            "api/spaces/s1/refs",
        ] {
            assert_eq!(parse(p), HfPath::Metadata, "{p}");
        }
    }

    #[test]
    fn classifies_the_exceptions() {
        assert!(matches!(
            parse("api/datasets/epns/d1"),
            HfPath::BadRequest(_)
        ));
        assert!(matches!(parse("api/spaces/epns/s1"), HfPath::BadRequest(_)));
        assert_eq!(
            parse("api/models/epns/m1/paths-info/main"),
            HfPath::PathsInfo
        );
        let z = "a".repeat(64);
        for p in [
            "api/models/epns/m1/xet-read-token/main".to_string(),
            "api/models/m1/xet-read-token/main".into(),
            "api/datasets/epns/d1/xet-read-token/main".into(),
            "api/spaces/epns/s1/xet-read-token/main".into(),
            format!("xet/xorb/{z}"),
            format!("xet/xorb/{z}/r0"),
            format!("xet/cas/v1/reconstructions/{z}"),
        ] {
            assert!(matches!(parse(&p), HfPath::BadRequest(_)), "{p}");
        }
    }

    #[test]
    fn classifies_resolve_and_the_rest() {
        for p in [
            "/epns/fbmodel/resolve/main/config.json",
            "fbmodel/resolve/main/config.json",
            "datasets/epns/fbdata/resolve/main/config.json",
            "spaces/epns/fbspace/resolve/main/a/b.bin",
        ] {
            assert_eq!(parse(p), HfPath::Resolve, "{p}");
        }
        for p in [
            "/",
            "epns/fbmodel/resolve/main",
            "epns/fbmodel/blob/main/x",
            "api/models/epns/m1/refs/extra",
            "api/models/epns/m1/commits",
            "api/models/a/b/c/d",
            "api/other",
            "xet/xorb",
            "epns//resolve/main/x",
        ] {
            assert_eq!(parse(p), HfPath::Outside, "{p}");
        }
    }

    #[test]
    fn whoami_is_the_hub_user_document() {
        assert_eq!(
            whoami("admin"),
            json!({"name":"admin","type":"user","orgs":[],
                   "auth":{"accessToken":{"role":"read","displayName":"admin"}}})
        );
    }

    #[test]
    fn content_types_and_etags() {
        assert_eq!(content_type("a/config.json"), "application/json");
        assert_eq!(
            content_type("model.safetensors"),
            "application/octet-stream"
        );
        let sha = "0".repeat(40);
        assert_eq!(quoted_etag(&sha), format!("\"{sha}\""));
        assert_eq!(quoted_etag(&format!("W/\"{sha}\"")), format!("\"{sha}\""));
        assert_eq!(quoted_etag(&format!("\"{sha}\"")), format!("\"{sha}\""));
    }

    #[test]
    fn linked_adds_size_and_disposition() {
        let mut r = Response::new(axum::body::Body::empty());
        r.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(12));
        r.headers_mut()
            .insert(header::ETAG, HeaderValue::from_static("abc"));
        let r = linked(r);
        assert_eq!(r.headers()["x-linked-size"], "12");
        assert_eq!(r.headers()[header::ETAG], "\"abc\"");
        assert_eq!(r.headers()[header::CONTENT_DISPOSITION], "attachment");
    }
}
