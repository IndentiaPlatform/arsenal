//! Cargo repositories under `/repository/<r>/` as Nexus serves them (N7.1,
//! REQ-NEXUS-FMT-B-001..004, 049..051).
//!
//! - `config.json` on every type: `{"dl":"<b>/crates","api":"<b>"}`, plus
//!   `"auth-required":true` on hosted repositories and on proxies and groups
//!   with `cargo.requireAuthentication`.
//! - The sparse index of a hosted repository (`1/<n>`, `2/<n>`, `3/<a>/<n>`,
//!   `<ab>/<cd>/<n>`) is rendered from the crate rows and their publish
//!   metadata: one line per version, each ending in `\n`, with `v:0`,
//!   `description`, `license` and `yanked` (kept in migration
//!   **633_nexus_cargo_yanked.sql**). An unknown crate is `404` with the
//!   requested path as text.
//! - A group's index merges its members in order, the first member per
//!   version wins (hosted members rendered here, others through the native
//!   route).
//! - `DELETE api/v1/crates/<n>/<v>/yank` and `PUT .../unyank` on hosted:
//!   `200 {"ok":<known>,"auth-required":true}`.
//! - A crate download is `application/gzip` with its sha1 as `ETag`.

use std::collections::HashSet;

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use tower::ServiceExt;

use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};
use crate::compat::spool;

use super::nuget::repo_base;

const JSON: &str = "application/json";
/// The largest crate whose download is read whole for its `ETag`.
const MAX_CRATE: usize = 64 << 20;
/// The largest member index file merged into a group's.
const MAX_INDEX: usize = 16 << 20;

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub native: &'a axum::Router,
    pub repo: &'a Resolved,
    pub base_url: &'a str,
}

/// A cargo path below the repository the Nexus layer answers itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CargoPath {
    Config,
    /// A sparse index file of the (lower-cased) crate name.
    Index(String),
    Yank {
        name: String,
        version: String,
    },
    Unyank {
        name: String,
        version: String,
    },
}

fn crate_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The crate name a sparse index path (`1/<n>`, `2/<n>`, `3/<a>/<n>`,
/// `<ab>/<cd>/<n>`, no leading `/`) names, lower-cased.
pub fn index_name(p: &str) -> Option<String> {
    let segs: Vec<&str> = p.split('/').collect();
    let name = match segs.as_slice() {
        ["1", n] if n.len() == 1 => *n,
        ["2", n] if n.len() == 2 => *n,
        ["3", a, n] if n.len() == 3 && a.len() == 1 => *n,
        [a, b, n] if a.len() == 2 && b.len() == 2 && n.len() >= 4 => *n,
        _ => return None,
    };
    crate_name_ok(name).then(|| name.to_ascii_lowercase())
}

/// Parses `path` (decoded, leading `/`).
pub fn parse(method: &Method, path: &str) -> Option<CargoPath> {
    let p = path.trim_start_matches('/');
    let read = matches!(*method, Method::GET | Method::HEAD);
    if p == "config.json" {
        return read.then_some(CargoPath::Config);
    }
    if let Some(rest) = p.strip_prefix("api/v1/crates/") {
        let segs: Vec<&str> = rest.split('/').collect();
        if let [n, v, op] = segs.as_slice() {
            if crate_name_ok(n) && !v.is_empty() {
                let (name, version) = (n.to_ascii_lowercase(), v.to_string());
                return match (method.clone(), *op) {
                    (Method::DELETE, "yank") => Some(CargoPath::Yank { name, version }),
                    (Method::PUT, "unyank") => Some(CargoPath::Unyank { name, version }),
                    _ => None,
                };
            }
        }
        return None;
    }
    if read {
        return index_name(p).map(CargoPath::Index);
    }
    None
}

/// Whether the repository's `config.json` carries `"auth-required":true`.
fn auth_required(repo: &Resolved) -> bool {
    repo.kind == NexusType::Hosted
        || repo
            .block_value("cargo", "requireAuthentication")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
}

/// The `config.json` document of `repo` seen at `base`.
pub fn config_doc(base: &str, repo: &str, auth: bool) -> Value {
    let rb = repo_base(base, repo);
    let mut doc = json!({ "dl": format!("{rb}/crates"), "api": rb });
    if auth {
        doc["auth-required"] = json!(true);
    }
    doc
}

fn json_answer(body: Vec<u8>, head: bool) -> Response {
    let len = body.len();
    let mut resp = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    resp
}

fn not_found(path: &str, head: bool) -> Response {
    let resp = NexusError::plain(StatusCode::NOT_FOUND, path).into_response();
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// Answers what the Nexus layer answers itself; gives the request back for
/// the native route otherwise.
pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(cp) = parse(method, path) else {
        return Err(Box::new(request));
    };
    let head = *method == Method::HEAD;
    let kind = ctx.repo.kind;
    match cp {
        CargoPath::Config => {
            let doc = config_doc(ctx.base_url, &ctx.repo.repo.key, auth_required(ctx.repo));
            Ok(json_answer(doc.to_string().into_bytes(), head))
        }
        CargoPath::Index(name) if kind == NexusType::Hosted => Ok(
            match hosted_lines(&ctx.state.db, ctx.repo.repo.id, &name).await {
                Ok(lines) => index_answer(&lines, path, head),
                Err(e) => db_error(e),
            },
        ),
        CargoPath::Index(name) if kind == NexusType::Group => {
            let (parts, _) = request.into_parts();
            let lines = group_lines(ctx, &parts, &name, path).await;
            Ok(index_answer(&lines, path, head))
        }
        CargoPath::Yank { name, version } if kind == NexusType::Hosted => {
            Ok(set_yanked(ctx, &name, &version, true).await)
        }
        CargoPath::Unyank { name, version } if kind == NexusType::Hosted => {
            Ok(set_yanked(ctx, &name, &version, false).await)
        }
        _ => Err(Box::new(request)),
    }
}

// ------------------------------------------------------------------ index ----

/// The index body of `lines`, or the `404` with the path as text.
fn index_answer(lines: &[String], path: &str, head: bool) -> Response {
    if lines.is_empty() {
        return not_found(path, head);
    }
    json_answer(render_lines(lines).into_bytes(), head)
}

/// One line per entry, each ending in `\n`.
pub fn render_lines(lines: &[String]) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// The Nexus index line of one stored version: the native entry plus `v:0`,
/// the publish metadata's `description` and `license`, and `yanked`.
pub fn nexus_line(
    name: &str,
    version: &str,
    cksum: &str,
    metadata: Option<&Value>,
    yanked: bool,
) -> String {
    let native = crate::api::handlers::cargo::build_index_entry(name, version, cksum, metadata);
    let mut entry: Value = serde_json::from_str(&native).unwrap_or_else(|_| json!({}));
    for key in ["description", "license"] {
        if let Some(v) = metadata.and_then(|m| m.get(key)).filter(|v| v.is_string()) {
            entry[key] = v.clone();
        }
    }
    entry["yanked"] = json!(yanked);
    entry["v"] = json!(0);
    entry.to_string()
}

#[derive(arsenal_store::FromRow)]
struct VersionRow {
    version: Option<String>,
    checksum_sha256: String,
    metadata: Option<Value>,
    yanked: bool,
}

/// The index lines of crate `name` on the hosted repository `repository_id`,
/// oldest version first.
async fn hosted_lines(
    db: &arsenal_store::StorePool,
    repository_id: uuid::Uuid,
    name: &str,
) -> arsenal_store::Result<Vec<String>> {
    let rows: Vec<VersionRow> = arsenal_store::query_as(
        "SELECT a.version, a.checksum_sha256, am.metadata, \
                (y.name IS NOT NULL) AS yanked \
         FROM artifacts a \
         LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         LEFT JOIN nexus_cargo_yanked y ON y.repository_id = a.repository_id \
              AND y.name = lower(a.name) AND y.version = a.version \
         WHERE a.repository_id = $1 AND lower(a.name) = $2 AND a.is_deleted = false \
           AND a.path LIKE '%.crate' \
         ORDER BY a.created_at ASC",
    )
    .bind(repository_id)
    .bind(name)
    .fetch_all(db)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let vers = r.version.as_deref().unwrap_or("0.0.0");
            nexus_line(
                name,
                vers,
                &r.checksum_sha256,
                r.metadata.as_ref(),
                r.yanked,
            )
        })
        .collect())
}

/// The `vers` of an index line.
fn vers_of(line: &str) -> Option<String> {
    serde_json::from_str::<Value>(line)
        .ok()?
        .get("vers")?
        .as_str()
        .map(str::to_string)
}

/// Merges member index lines in member order: the first member that lists a
/// version wins it.
pub fn merge_lines(members: Vec<Vec<String>>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for lines in members {
        for line in lines {
            let Some(v) = vers_of(&line) else { continue };
            if seen.insert(v) {
                out.push(line);
            }
        }
    }
    out
}

/// The non-empty lines of an index body.
fn lines_of(body: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(body)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// The merged index lines of crate `name` on the group `ctx.repo`.
async fn group_lines(
    ctx: &Ctx<'_>,
    parts: &axum::http::request::Parts,
    name: &str,
    path: &str,
) -> Vec<String> {
    let mut per_member = Vec::new();
    for m in ctx.repo.members() {
        let member = match handlers::find(ctx.state, m).await {
            Ok(Some(r)) if r.format == "cargo" && r.online() => r,
            _ => continue,
        };
        if member.kind == NexusType::Hosted {
            if let Ok(lines) = hosted_lines(&ctx.state.db, member.repo.id, name).await {
                per_member.push(lines);
            }
            continue;
        }
        let uri = format!("/cargo/{}{}", urlencoding::encode(m), path);
        let Ok(req) = super::npm::request_like(parts, Method::GET, &uri, Bytes::new()) else {
            continue;
        };
        let resp = match ctx.native.clone().oneshot(req).await {
            Ok(r) => r,
            Err(never) => match never {},
        };
        if resp.status() != StatusCode::OK {
            continue;
        }
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: a member's sparse-index file, capped at MAX_INDEX (16 MiB) (#1608)
        if let Ok(body) = axum::body::to_bytes(resp.into_body(), MAX_INDEX).await {
            per_member.push(lines_of(&body));
        }
    }
    merge_lines(per_member)
}

// ------------------------------------------------------------------- yank ----

fn yank_body(ok: bool) -> Response {
    json_answer(
        json!({"ok": ok, "auth-required": true})
            .to_string()
            .into_bytes(),
        false,
    )
}

async fn set_yanked(ctx: &Ctx<'_>, name: &str, version: &str, yanked: bool) -> Response {
    let db = &ctx.state.db;
    let id = ctx.repo.repo.id;
    let known: Option<(i32,)> = match arsenal_store::query_as(
        "SELECT 1 FROM artifacts WHERE repository_id = $1 AND lower(name) = $2 \
           AND version = $3 AND is_deleted = false AND path LIKE '%.crate' LIMIT 1",
    )
    .bind(id)
    .bind(name)
    .bind(version)
    .fetch_optional(db)
    .await
    {
        Ok(k) => k,
        Err(e) => return db_error(e),
    };
    if known.is_none() {
        return yank_body(false);
    }
    let q = if yanked {
        "INSERT INTO nexus_cargo_yanked (repository_id, name, version) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM nexus_cargo_yanked WHERE repository_id = $1 AND name = $2 AND version = $3"
    };
    if let Err(e) = arsenal_store::query(q)
        .bind(id)
        .bind(name)
        .bind(version)
        .execute(db)
        .await
    {
        return db_error(e);
    }
    yank_body(true)
}

// --------------------------------------------------------------- download ----

/// Whether `path` is a crate download `crates/<n>/<v>/download`.
pub fn is_download(path: &str) -> bool {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    matches!(segs.as_slice(), ["crates", n, v, "download"] if !n.is_empty() && !v.is_empty())
}

/// A successful crate download as Nexus sends it: `application/gzip`, and
/// for a `GET` its sha1 as `ETag`.
pub async fn finish_read(method: &Method, path: &str, response: Response) -> Response {
    if !matches!(*method, Method::GET | Method::HEAD)
        || !is_download(path)
        || response.status() != StatusCode::OK
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/gzip"),
    );
    if *method == Method::HEAD {
        return Response::from_parts(parts, body);
    }
    // Held for its sha1 only when its length is known and bounded.
    let small = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .is_some_and(|n| n <= MAX_CRATE);
    if !small {
        return Response::from_parts(parts, body);
    }
    let bytes = match spool::hold(body, MAX_CRATE).await {
        Ok(b) => b,
        Err(_) => return NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response(),
    };
    let etag = format!("\"{}\"", hex::encode(Sha1::digest(&bytes)));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        parts.headers.insert(header::ETAG, v);
    }
    parts.headers.remove(header::TRANSFER_ENCODING);
    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    Response::from_parts(parts, spool::body(bytes))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_paths_name_their_crate() {
        assert_eq!(index_name("1/a"), Some("a".into()));
        assert_eq!(index_name("2/ab"), Some("ab".into()));
        assert_eq!(index_name("3/a/abc"), Some("abc".into()));
        assert_eq!(index_name("se/rd/Serde"), Some("serde".into()));
        assert_eq!(index_name("no/th/nothere"), Some("nothere".into()));
        assert_eq!(index_name("1/ab"), None);
        assert_eq!(index_name("config.json"), None);
        assert_eq!(index_name("crates/a/1/download"), None);
        assert_eq!(index_name("se/rd/ser"), None);
    }

    #[test]
    fn parse_routes() {
        assert_eq!(parse(&Method::GET, "/config.json"), Some(CargoPath::Config));
        assert_eq!(
            parse(&Method::HEAD, "/config.json"),
            Some(CargoPath::Config)
        );
        assert_eq!(parse(&Method::PUT, "/config.json"), None);
        assert_eq!(
            parse(&Method::GET, "/se/rd/serde"),
            Some(CargoPath::Index("serde".into()))
        );
        assert_eq!(parse(&Method::PUT, "/se/rd/serde"), None);
        assert_eq!(
            parse(&Method::DELETE, "/api/v1/crates/Foo/1.0.0/yank"),
            Some(CargoPath::Yank {
                name: "foo".into(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(
            parse(&Method::PUT, "/api/v1/crates/foo/1.0.0/unyank"),
            Some(CargoPath::Unyank {
                name: "foo".into(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(parse(&Method::PUT, "/api/v1/crates/foo/1.0.0/yank"), None);
        assert_eq!(parse(&Method::PUT, "/api/v1/crates/new"), None);
        assert_eq!(
            parse(&Method::GET, "/api/v1/crates/foo/1.0.0/download"),
            None
        );
    }

    #[test]
    fn config_names_dl_api_and_auth() {
        assert_eq!(
            config_doc("http://h:1/", "cp", false),
            json!({"dl": "http://h:1/repository/cp/crates", "api": "http://h:1/repository/cp"})
        );
        assert_eq!(
            config_doc("http://h:1", "c", true),
            json!({"dl": "http://h:1/repository/c/crates", "api": "http://h:1/repository/c",
                   "auth-required": true})
        );
    }

    #[test]
    fn lines_carry_v_description_license_and_yanked() {
        let meta = json!({"deps": [], "features": {}, "description": "d", "license": "MIT",
                          "links": null});
        let line: Value =
            serde_json::from_str(&nexus_line("c", "0.1.0", "ab", Some(&meta), true)).unwrap();
        assert_eq!(line["v"], 0);
        assert_eq!(line["description"], "d");
        assert_eq!(line["license"], "MIT");
        assert_eq!(line["yanked"], true);
        assert_eq!(line["cksum"], "ab");
        assert_eq!(line["deps"], json!([]));
        let bare: Value = serde_json::from_str(&nexus_line("c", "1", "x", None, false)).unwrap();
        assert!(bare.get("description").is_none());
        assert_eq!(bare["yanked"], false);
    }

    #[test]
    fn every_line_ends_in_a_newline() {
        assert_eq!(render_lines(&["a".into(), "b".into()]), "a\nb\n");
    }

    #[test]
    fn the_first_member_wins_a_version() {
        let a = vec![r#"{"vers":"1","from":"a"}"#.to_string()];
        let b = vec![
            r#"{"vers":"1","from":"b"}"#.to_string(),
            r#"{"vers":"2","from":"b"}"#.to_string(),
            "not json".to_string(),
        ];
        let merged = merge_lines(vec![a, b]);
        assert_eq!(merged.len(), 2);
        assert!(merged[0].contains("\"a\""));
        assert!(merged[1].contains("\"2\""));
    }

    #[test]
    fn lines_of_skips_blank_lines() {
        assert_eq!(
            lines_of(b"a\n\n b \n"),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn downloads_are_recognised() {
        assert!(is_download("/crates/a/1.0.0/download"));
        assert!(!is_download("/crates/a/1.0.0"));
        assert!(!is_download("/api/v1/crates/a/1/download"));
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn a_download_is_gzip_with_a_sha1_etag() {
        let mut resp = Response::new(Body::from("crate"));
        resp.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(5));
        let out = finish_read(&Method::GET, "/crates/a/1/download", resp).await;
        assert_eq!(out.headers()[header::CONTENT_TYPE], "application/gzip");
        let etag = out.headers()[header::ETAG].to_str().unwrap().to_string();
        assert_eq!(etag, format!("\"{}\"", hex::encode(Sha1::digest(b"crate"))));
        let head = finish_read(
            &Method::HEAD,
            "/crates/a/1/download",
            Response::new(Body::empty()),
        )
        .await;
        assert_eq!(head.headers()[header::CONTENT_TYPE], "application/gzip");
        let unsized_body = finish_read(
            &Method::GET,
            "/crates/a/1/download",
            Response::new(Body::from("crate")),
        )
        .await;
        assert!(unsized_body.headers().get(header::ETAG).is_none());
        let other = finish_read(&Method::GET, "/se/rd/serde", Response::new(Body::empty())).await;
        assert!(other.headers().get(header::CONTENT_TYPE).is_none());
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn unknown_index_is_the_path_as_text() {
        let r = index_answer(&[], "/no/th/nothere", false);
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let b = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        assert_eq!(&b[..], b"/no/th/nothere");
        let r = index_answer(&[], "/no/th/nothere", true);
        let b = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        assert!(b.is_empty());
        let r = yank_body(false);
        let b = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v, json!({"ok": false, "auth-required": true}));
    }
}
