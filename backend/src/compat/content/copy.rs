//! The copy and move API (PLAN 1.5, REQ-CLI-026..029, DEEP-REST-010):
//! `POST /artifactory/api/{copy,move}/<srcRepo>/<srcPath>?to=/<dstRepo>/<dstPath>[&dry=1]`.
//!
//! Nothing is copied behind the native layers' back: every file is read with
//! an internal `GET /artifactory/<src>` and written with an internal
//! `PUT /artifactory/<dst>` through [`super::content`], as the caller. Read
//! and deploy permissions, include/exclude patterns, quotas, the virtual
//! deployment target and checksum bookkeeping are therefore exactly those of
//! a client doing the same requests. A move then deletes each source file the
//! same way. Properties (`compat_properties`) follow the files and folders.
//!
//! Answers use the `{"messages":[{level,message}]}` shape of the original.

use std::collections::BTreeMap;

use axum::{
    body::Body,
    extract::Request,
    http::{header, Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use serde_json::json;
use uuid::Uuid;

use super::access::{self, MultiDelete};
use super::deploy::{self, CloneParts};
use super::{content, decode, error_message, read_capped};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatAuthState;
use crate::compat::events::artifact as events;
use crate::compat::security::path_grants::PathGrant;
use crate::compat::storage::{parse_query, split_target};
use crate::compat::storage_ext::copy_meta;

/// Upper bound of the files one copy or move handles.
const TREE_CAP: i64 = 100_000;

/// Copy or move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Copy,
    Move,
}

impl Op {
    /// The operation of an `api/...` path (the part after `api/`), and the
    /// `<repo>/<path>` remainder.
    pub fn parse(api: &str) -> Option<(Op, &str)> {
        if let Some(rest) = api.strip_prefix("copy/") {
            Some((Op::Copy, rest))
        } else {
            api.strip_prefix("move/").map(|rest| (Op::Move, rest))
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Op::Copy => "copying",
            Op::Move => "moving",
        }
    }

    fn done(self) -> &'static str {
        match self {
            Op::Copy => "copied",
            Op::Move => "moved",
        }
    }
}

// ------------------------------------------------------------ pure parts ----

/// The `to` target: decoded once (the CLI sends `to=<repo>%2F<path>`), the
/// leading `/` optional. Returns the key, the path without leading or
/// trailing slash, and whether the caller wrote a trailing slash (a folder
/// target). `None` for an empty key or a `..` segment.
pub fn parse_to(raw: &str) -> Option<(String, String, bool)> {
    let to = decode(&raw.replace('+', " "));
    let to = to.trim_start_matches('/');
    let trailing = to.ends_with('/');
    let (key, rest) = to.split_once('/').unwrap_or((to, ""));
    if key.is_empty() {
        return None;
    }
    let segments: Vec<&str> = rest
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if segments.contains(&"..") {
        return None;
    }
    Some((key.to_string(), segments.join("/"), trailing))
}

/// `dry=1|true`.
pub fn is_dry(query: &[(String, Option<String>)]) -> bool {
    query.iter().any(|(k, v)| {
        k == "dry"
            && matches!(
                v.as_deref().map(str::trim),
                Some("1") | Some("true") | Some("TRUE") | Some("True")
            )
    })
}

/// The destination of the item itself. Like the original, the item lands
/// *inside* the target when the target is an existing folder (or written
/// with a trailing slash), and *as* the target otherwise.
pub fn item_destination(src_path: &str, to_path: &str, into: bool) -> String {
    let name = src_path.rsplit('/').next().unwrap_or_default();
    if into && !name.is_empty() {
        join(to_path, name)
    } else {
        to_path.to_string()
    }
}

/// Where `path` (equal to or below `src`) ends up when `src` is copied to
/// `dst`.
pub fn map_path(src: &str, dst: &str, path: &str) -> String {
    let rel = if src.is_empty() {
        path
    } else if path == src {
        ""
    } else {
        path.strip_prefix(src)
            .and_then(|r| r.strip_prefix('/'))
            .unwrap_or(path)
    };
    join(dst, rel)
}

fn join(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.to_string(),
        (_, true) => a.to_string(),
        _ => format!("{a}/{b}"),
    }
}

/// Whether `path` is `base` or below it (`base` empty: everything).
fn under(base: &str, path: &str) -> bool {
    base.is_empty() || path == base || path.strip_prefix(base).is_some_and(|r| r.starts_with('/'))
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// `{"messages":[{level,message}]}` with `status`.
fn messages(status: StatusCode, level: &str, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({"messages": [{"level": level, "message": message.into()}]})),
    )
        .into_response()
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    messages(status, "ERROR", message)
}

/// The failure of an internal request as an `ERROR` message, keeping its
/// status and the native message.
async fn failed(what: String, response: Response) -> Response {
    let status = response.status();
    let reason = read_capped(response.into_body())
        .await
        .and_then(|b| error_message(&b))
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("Error").to_string());
    error(status, format!("{what}: {reason}"))
}

// --------------------------------------------------------------- database ----

pub(super) async fn repo_id(state: &SharedState, key: &str) -> Option<(Uuid, String)> {
    arsenal_store::query_as(
        "SELECT id, repo_type::text FROM repositories \
         WHERE key = $1 AND key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

/// Live file paths of `repo` at or below `base`, sorted.
pub(super) async fn files_under(state: &SharedState, repo: Uuid, base: &str) -> Vec<String> {
    let prefix = if base.is_empty() {
        String::new()
    } else {
        format!("{base}/")
    };
    arsenal_store::query_scalar(
        "SELECT path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
         AND (path = $2 OR starts_with(path, $3)) ORDER BY path LIMIT $4",
    )
    .bind(repo)
    .bind(base)
    .bind(prefix)
    .bind(TREE_CAP)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default()
}

/// Copy the properties of `src` (and everything below it) of `from` onto the
/// mapped paths of `to`. Existing destination keys are replaced.
pub(crate) async fn copy_properties(
    state: &SharedState,
    from: Uuid,
    src: &str,
    to: Uuid,
    dst: &str,
) -> Result<(), arsenal_store::Error> {
    let rows: Vec<(String, String, String)> = arsenal_store::query_as(
        "SELECT path, key, value FROM compat_properties WHERE repository_id = $1 \
         AND ($2 = '' OR path = $2 OR starts_with(path, $2 || '/')) \
         ORDER BY path, key, created_at, value",
    )
    .bind(from)
    .bind(src)
    .fetch_all(&state.db)
    .await?;
    let mut by_path: BTreeMap<String, deploy::Properties> = BTreeMap::new();
    for (path, k, v) in rows.into_iter().filter(|(p, _, _)| under(src, p)) {
        let props = by_path.entry(map_path(src, dst, &path)).or_default();
        match props.iter_mut().find(|(existing, _)| *existing == k) {
            Some((_, vs)) => vs.push(v),
            None => props.push((k, vec![v])),
        }
    }
    let mut tx = state.db.begin().await?;
    for (path, props) in by_path {
        for (k, values) in props {
            arsenal_store::query(
                "DELETE FROM compat_properties WHERE repository_id = $1 AND path = $2 AND key = $3",
            )
            .bind(to)
            .bind(&path)
            .bind(&k)
            .execute(&mut *tx)
            .await?;
            arsenal_store::query(
                "INSERT INTO compat_properties (repository_id, path, key, value) \
                 SELECT $1, $2, $3, v FROM unnest($4::text[]) AS v ON CONFLICT DO NOTHING",
            )
            .bind(to)
            .bind(&path)
            .bind(&k)
            .bind(&values)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await
}

pub(super) async fn drop_properties(
    state: &SharedState,
    repo: Uuid,
    src: &str,
) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "DELETE FROM compat_properties WHERE repository_id = $1 \
         AND ($2 = '' OR path = $2 OR starts_with(path, $2 || '/'))",
    )
    .bind(repo)
    .bind(src)
    .execute(&state.db)
    .await
    .map(|_| ())
}

// --------------------------------------------------------------- handler ----

/// `POST /artifactory/api/{copy,move}/<src>?to=...`.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    request: Request,
    op: Op,
    src_raw: &str,
) -> Response {
    if request.method() != Method::POST {
        return error(
            StatusCode::METHOD_NOT_ALLOWED,
            format!("Method {} is not allowed here", request.method()),
        );
    }
    let query = parse_query(request.uri().query());
    let Some((src_key, src_path)) = split_target(src_raw) else {
        return error(StatusCode::BAD_REQUEST, "Invalid source path");
    };
    let Some(to_raw) = query
        .iter()
        .find(|(k, _)| k == "to")
        .and_then(|(_, v)| v.clone())
    else {
        return error(
            StatusCode::BAD_REQUEST,
            "Missing required query parameter 'to'",
        );
    };
    let Some((dst_key, to_path, trailing)) = parse_to(&to_raw) else {
        return error(
            StatusCode::BAD_REQUEST,
            format!("Invalid target '{to_raw}'"),
        );
    };
    let dry = is_dry(&query);
    let (parts, _) = request.into_parts();

    let src_label = format!("{src_key}:{src_path}");
    let missing_src = || {
        error(
            StatusCode::NOT_FOUND,
            format!("Could not find item at {src_label}"),
        )
    };
    let missing_dst = || {
        error(
            StatusCode::BAD_REQUEST,
            format!("Target repository {dst_key} does not exist"),
        )
    };
    // R21: the caller first, then read on the source and write on the
    // destination, before anything about either repository is answered. A
    // repository the caller cannot see answers exactly like a missing one.
    let (user, grant) = match resolve(state, auth, &parts, &src_path).await {
        Ok(found) => found,
        Err(refusal) => return refusal,
    };
    let (src_id, src_type) = match access::reach(
        state,
        user.as_ref(),
        &grant,
        &src_key,
        "read",
        std::slice::from_ref(&src_path),
    )
    .await
    {
        Ok(found) => found,
        Err(MultiDelete::Refused) => {
            return error(
                StatusCode::FORBIDDEN,
                access::ungranted_refusal("read", &src_key, &src_path),
            )
        }
        Err(_) => return missing_src(),
    };
    let dst_grant = grant.for_path(&to_path);
    let (dst_id, _) = match access::reach(
        state,
        user.as_ref(),
        &dst_grant,
        &dst_key,
        "write",
        std::slice::from_ref(&to_path),
    )
    .await
    {
        Ok(found) => found,
        Err(MultiDelete::Refused) => {
            return error(
                StatusCode::FORBIDDEN,
                access::ungranted_refusal("deploy", &dst_key, &to_path),
            )
        }
        Err(_) => return missing_dst(),
    };
    if src_type == "virtual" || src_type == "remote" {
        return error(
            StatusCode::BAD_REQUEST,
            format!(
                "Cannot {} items of {src_type} repository {src_key}",
                op_name(op)
            ),
        );
    }
    let files = files_under(state, src_id, &src_path).await;
    if files.is_empty() {
        return missing_src();
    }
    // R38: a move deletes every source file, so delete on each of them is
    // decided before anything is copied (also on a dry run): read + write
    // without delete is a clean 403 with nothing changed.
    if needs_delete(op) {
        match access::delete_refusal(state, user.as_ref(), &grant, src_id, &src_key, &files).await {
            Ok(()) => {}
            Err(Some(message)) => return error(StatusCode::FORBIDDEN, message),
            Err(None) => return missing_src(),
        }
    }
    let into = trailing
        || to_path.is_empty()
        || !files_under(state, dst_id, &to_path)
            .await
            .iter()
            .all(|p| p == &to_path);
    let dst_path = item_destination(&src_path, &to_path, into);
    if src_id == dst_id && under(&src_path, &dst_path) {
        return error(
            StatusCode::BAD_REQUEST,
            format!(
                "Cannot {} {src_label} onto itself or into itself",
                op_name(op)
            ),
        );
    }
    let dst_label = format!("{dst_key}:{dst_path}");

    let internal = |method: Method, key: &str, path: &str, body: Body| {
        let mut p = parts.clone_without_body();
        p.method = method;
        p.uri = format!(
            "/artifactory/{}/{}",
            urlencoding::encode(key),
            encode_path(path)
        )
        .parse()
        .unwrap_or_else(|_| "/artifactory/".parse().expect("static uri"));
        for h in [
            header::CONTENT_TYPE,
            header::CONTENT_LENGTH,
            header::TRANSFER_ENCODING,
            header::EXPECT,
        ] {
            p.headers.remove(h);
        }
        // M8 of the wave-core review: a copied `<file>.sha1` is a stored
        // file, never a client checksum sidecar to swallow.
        p.extensions.insert(super::InternalCopy);
        // REQ-INTEGRATIONS-007: the steps raise no deployed/deleted events.
        p.extensions.insert(events::Quiet);
        Request::from_parts(p, body)
    };
    let content_key = |k: &str| urlencoding::encode(k).into_owned();

    // The caller must be able to read what they copy, also on a dry run.
    let probe = internal(Method::HEAD, &src_key, &files[0], Body::empty());
    let head = content(
        state,
        auth,
        native.clone(),
        probe,
        &content_key(&src_key),
        &encode_path(&files[0]),
    )
    .await;
    if !head.status().is_success() {
        return failed(format!("{} {src_label} failed", op.verb()), head).await;
    }
    let summary = |n: usize| {
        format!(
            "{} {src_label} to {dst_label} completed successfully, {n} artifacts and 0 folders were {}",
            op.verb(),
            op.done()
        )
    };
    if dry {
        return messages(
            StatusCode::OK,
            "INFO",
            format!("Dry run for {}", summary(files.len())),
        );
    }

    let base = super::artifactory_base(&parts.headers, &parts.uri);
    let mut moved = Vec::new();
    for file in &files {
        let target = map_path(&src_path, &dst_path, file);
        let item = deploy::find_item(state, &src_key, file).await;
        let get = internal(Method::GET, &src_key, file, Body::empty());
        let read = content(
            state,
            auth,
            native.clone(),
            get,
            &content_key(&src_key),
            &encode_path(file),
        )
        .await;
        if read.status() != StatusCode::OK {
            return failed(format!("{} {src_key}:{file} failed", op.verb()), read).await;
        }
        let (rp, body) = read.into_parts();
        let mut put = internal(Method::PUT, &dst_key, &target, body);
        for h in [header::CONTENT_LENGTH, header::CONTENT_TYPE] {
            if let Some(v) = rp.headers.get(&h) {
                put.headers_mut().insert(h, v.clone());
            }
        }
        let written = content(
            state,
            auth,
            native.clone(),
            put,
            &content_key(&dst_key),
            &encode_path(&target),
        )
        .await;
        if !written.status().is_success() {
            return failed(
                format!(
                    "{} {src_key}:{file} to {dst_key}:{target} failed",
                    op.verb()
                ),
                written,
            )
            .await;
        }
        if let Some(item) = item {
            if op == Op::Move {
                moved.push((item, target));
            } else {
                let caller = user.as_ref();
                events::transferred(
                    state, caller, &base, "copied", &src_key, &item, &dst_key, &target,
                )
                .await;
            }
        }
    }
    let (sources, targets) = copy_meta::pairs(&files, |f| map_path(&src_path, &dst_path, f));
    if let Err(e) = copy_meta::carry_over(state, src_id, dst_id, &sources, &targets).await {
        tracing::warn!(error = %e, "Copied item metadata could not be kept");
    }
    if let Err(e) = copy_properties(state, src_id, &src_path, dst_id, &dst_path).await {
        tracing::warn!(error = %e, "Copied item properties could not be stored");
    }
    if op == Op::Move {
        for file in &files {
            let del = internal(Method::DELETE, &src_key, file, Body::empty());
            let gone = content(
                state,
                auth,
                native.clone(),
                del,
                &content_key(&src_key),
                &encode_path(file),
            )
            .await;
            if !gone.status().is_success() && gone.status() != StatusCode::NOT_FOUND {
                return failed(format!("moving {src_key}:{file} failed"), gone).await;
            }
        }
        if let Err(e) = drop_properties(state, src_id, &src_path).await {
            tracing::warn!(error = %e, "Moved item properties could not be removed");
        }
        for (item, target) in &moved {
            let caller = user.as_ref();
            events::transferred(
                state, caller, &base, "moved", &src_key, item, &dst_key, target,
            )
            .await;
        }
    }
    messages(StatusCode::OK, "INFO", summary(files.len()))
}

/// The caller of a copy or move and its path-scoped grant on the source
/// path (an empty grant when no path-scoped target applies). A presented
/// credential that does not resolve is the refusal to send.
async fn resolve(
    state: &SharedState,
    auth: &CompatAuthState,
    parts: &axum::http::request::Parts,
    src_path: &str,
) -> Result<(Option<AuthExtension>, PathGrant), Response> {
    let mut probe = Request::from_parts(parts.clone_without_body(), Body::empty());
    let grant = access::prepare(state, auth, &mut probe, src_path, None)
        .await?
        .unwrap_or_default();
    let user = access::caller(auth, &grant, parts).await?;
    Ok((user, grant))
}

/// Whether `op` removes its source, so needs `delete` on every source file.
fn needs_delete(op: Op) -> bool {
    op == Op::Move
}

fn op_name(op: Op) -> &'static str {
    match op {
        Op::Copy => "copy",
        Op::Move => "move",
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn op_is_read_from_the_api_path() {
        assert_eq!(Op::parse("copy/r/a.txt"), Some((Op::Copy, "r/a.txt")));
        assert_eq!(Op::parse("move/r"), Some((Op::Move, "r")));
        assert_eq!(Op::parse("copyx/r"), None);
        assert_eq!(Op::parse("storage/r"), None);
        assert_eq!(op_name(Op::Move), "move");
        assert_eq!(Op::Copy.done(), "copied");
    }

    #[test]
    fn to_accepts_encoded_and_unslashed_forms() {
        assert_eq!(
            parse_to("/dst/c/a.txt"),
            Some(("dst".into(), "c/a.txt".into(), false))
        );
        assert_eq!(
            parse_to("dst%2Fc%2Fa.txt"),
            Some(("dst".into(), "c/a.txt".into(), false))
        );
        assert_eq!(
            parse_to("/dst/tree/"),
            Some(("dst".into(), "tree".into(), true))
        );
        assert_eq!(parse_to("/dst"), Some(("dst".into(), String::new(), false)));
        assert_eq!(parse_to("/"), None);
        assert_eq!(parse_to("/dst/../etc"), None);
        assert_eq!(
            parse_to("/dst/a%20b+c"),
            Some(("dst".into(), "a b c".into(), false))
        );
    }

    #[test]
    fn only_a_move_needs_delete_on_the_source() {
        assert!(needs_delete(Op::Move));
        assert!(!needs_delete(Op::Copy));
    }

    #[test]
    fn dry_flag() {
        let q = |s: &str| parse_query(Some(s));
        assert!(is_dry(&q("to=/x&dry=1")));
        assert!(is_dry(&q("dry=true")));
        assert!(!is_dry(&q("dry=0")));
        assert!(!is_dry(&q("dry")));
        assert!(!is_dry(&q("to=/x")));
    }

    #[test]
    fn destination_is_inside_a_folder_target_and_the_target_otherwise() {
        assert_eq!(item_destination("w/a.txt", "c/a.txt", false), "c/a.txt");
        assert_eq!(item_destination("w/a.txt", "c", true), "c/a.txt");
        assert_eq!(item_destination("w", "tree", false), "tree");
        assert_eq!(item_destination("w", "tree", true), "tree/w");
        assert_eq!(item_destination("w", "", true), "w");
        assert_eq!(item_destination("", "x", true), "x");
    }

    #[test]
    fn paths_map_below_the_destination() {
        assert_eq!(map_path("w", "tree", "w/sub/d.txt"), "tree/sub/d.txt");
        assert_eq!(map_path("w/a.txt", "c/a.txt", "w/a.txt"), "c/a.txt");
        assert_eq!(map_path("", "x", "a/b"), "x/a/b");
        assert_eq!(map_path("w", "", "w/b"), "b");
        assert_eq!(map_path("w", "t", "other"), "t/other");
    }

    #[test]
    fn under_is_segment_aware() {
        assert!(under("", "a"));
        assert!(under("w", "w"));
        assert!(under("w", "w/x"));
        assert!(!under("w", "wx"));
        assert!(!under("w/x", "w"));
    }

    #[tokio::test]
    async fn answers_use_the_messages_shape() {
        let resp = error(StatusCode::BAD_REQUEST, "nope");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = read_capped(resp.into_body()).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["messages"][0]["level"], "ERROR");
        assert_eq!(v["messages"][0]["message"], "nope");

        let native = (
            StatusCode::FORBIDDEN,
            Json(json!({"errors":[{"status":403,"message":"denied"}]})),
        )
            .into_response();
        let resp = failed("copying r:a failed".into(), native).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let body = read_capped(resp.into_body()).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["messages"][0]["message"], "copying r:a failed: denied");
    }
}
