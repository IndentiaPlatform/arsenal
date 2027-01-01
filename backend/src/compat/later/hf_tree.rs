//! Hugging Face file tree of a hosted `huggingfaceml` repository
//! (REQ-JF-CLI-LATER-026, hook H22b in `compat/formats/cloud/huggingface.rs::serve`).
//!
//! `huggingface_hub` 1.x (`snapshot_download`, hence `jf hf download`) first
//! asks `api/models/<id>/tree/<commit>?recursive=true` and then resolves every
//! listed file. The compat module stores a hosted revision in the ML layout
//! (`models/<org>/<name>/<rev>_<stamp>/model/<file>`), which the native tree
//! route does not know, so it answered `[]` and the download fetched 0 files.
//! This answers the tree from the revision's current folder in the hub's
//! shape: `[{"type":"file","oid","size","path"}]`, plus `directory` entries
//! when not recursive. One page, no `Link` header.

use std::collections::BTreeSet;

use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::cloud::huggingface::{info_folder, root, Kind, REVISION_SHA1};
use crate::compat::formats::hooks::FmtRepo;
use crate::compat::formats::lang::readable;

/// A tree request: `api/<kinds>/<org>/<name>/tree/<rev>[/<sub path>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeReq {
    pub kind: Kind,
    pub id: String,
    pub rev: String,
    pub sub: String,
    pub recursive: bool,
}

fn plain(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['\\', '\0'])
}

/// Parse a tree request (GET/HEAD only); `None` leaves it to the caller.
pub fn parse(method: &Method, rest: &str, query: Option<&str>) -> Option<TreeReq> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let segs: Vec<String> = rest
        .trim_matches('/')
        .split('/')
        .map(|s| urlencoding::decode(s).map_or_else(|_| s.to_string(), |d| d.into_owned()))
        .collect();
    let kind = match segs.get(..2)? {
        [a, k] if a == "api" && k == "models" => Kind::Model,
        [a, k] if a == "api" && k == "datasets" => Kind::Dataset,
        _ => return None,
    };
    // org / name / tree / rev [/ sub...]
    let (org, name, t, rev) = (segs.get(2)?, segs.get(3)?, segs.get(4)?, segs.get(5)?);
    if t != "tree"
        || ![org, name, rev]
            .iter()
            .all(|s| plain(s) && !s.contains('/'))
    {
        return None;
    }
    let sub = &segs[6..];
    if !sub.iter().all(|s| plain(s)) {
        return None;
    }
    let recursive = query.unwrap_or_default().split('&').any(|kv| {
        matches!(
            kv.split_once('=').unwrap_or((kv, "")),
            ("recursive", "true" | "1" | "True")
        )
    });
    Some(TreeReq {
        kind,
        id: format!("{org}/{name}"),
        rev: rev.clone(),
        sub: sub.join("/"),
        recursive,
    })
}

/// The newest folder holding revision `rev` (a branch name, or the commit
/// id carried by its info file), from `(info path, commit)` rows.
pub fn pick_folder(
    rows: &[(String, Option<String>)],
    root: &str,
    kind: Kind,
    rev: &str,
) -> Option<String> {
    let by_sha = rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit());
    rows.iter()
        .filter_map(|(path, sha)| {
            let (r, ts) = info_folder(root, kind, path)?;
            let hit =
                r == rev || (by_sha && sha.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(rev)));
            hit.then(|| (ts, path.rsplit_once('/').map(|(f, _)| f.to_string())))
        })
        .max_by_key(|(ts, _)| *ts)
        .and_then(|(_, f)| f)
}

/// The tree entries under `sub` of a folder's files `(relative path, size, sha1)`.
pub fn entries(files: &[(String, i64, Option<String>)], sub: &str, recursive: bool) -> Vec<Value> {
    let prefix = if sub.is_empty() {
        String::new()
    } else {
        format!("{sub}/")
    };
    let mut dirs = BTreeSet::new();
    let mut out = Vec::new();
    for (path, size, sha1) in files {
        let Some(below) = path.strip_prefix(&prefix) else {
            continue;
        };
        match below.split_once('/') {
            Some((dir, _)) if !recursive => {
                dirs.insert(format!("{prefix}{dir}"));
            }
            split => {
                if let Some((parents, _)) = split.and(below.rsplit_once('/')) {
                    let mut acc = prefix.clone();
                    for part in parents.split('/') {
                        acc.push_str(part);
                        dirs.insert(acc.clone());
                        acc.push('/');
                    }
                }
                out.push(json!({
                    "type": "file",
                    "oid": sha1.clone().unwrap_or_default(),
                    "size": size,
                    "path": path,
                }));
            }
        }
    }
    let mut all: Vec<Value> = dirs
        .into_iter()
        .map(|d| json!({"type": "directory", "oid": "", "size": 0, "path": d}))
        .collect();
    all.extend(out);
    all
}

fn hub_404(code: &str, message: String) -> Response {
    let mut resp = (
        StatusCode::NOT_FOUND,
        axum::Json(json!({ "error": message })),
    )
        .into_response();
    if let Ok(v) = axum::http::HeaderValue::from_str(code) {
        resp.headers_mut().insert("x-error-code", v);
    }
    resp
}

/// Answer the tree of a hosted repository.
pub async fn serve(state: &SharedState, repo: &FmtRepo, t: TreeReq, request: Request) -> Response {
    if let Err(refusal) = readable(request.headers(), &repo.key).await {
        return refusal;
    }
    let root = root(t.kind, &t.id);
    let info_name = t.kind.info_file();
    let infos: Result<Vec<(String, Option<String>)>, _> = arsenal_store::query_as(
        "SELECT a.path, p.value FROM artifacts a \
         LEFT JOIN compat_properties p ON p.repository_id = a.repository_id \
           AND p.path = a.path AND p.key = $4 \
         WHERE a.repository_id = $1 AND NOT a.is_deleted \
           AND starts_with(a.path, $2) AND a.name = $3",
    )
    .bind(repo.id)
    .bind(format!("{root}/"))
    .bind(&info_name)
    .bind(REVISION_SHA1)
    .fetch_all(&state.db)
    .await;
    let infos = match infos {
        Ok(r) => r,
        Err(e) => {
            return ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                .into_response()
        }
    };
    let Some(folder) = pick_folder(&infos, &root, t.kind, &t.rev) else {
        return if infos.is_empty() {
            hub_404("RepoNotFound", format!("Repository {} not found", t.id))
        } else {
            hub_404(
                "RevisionNotFound",
                format!("Revision {} not found in {}", t.rev, t.id),
            )
        };
    };
    let files_root = format!("{folder}/{}/", t.kind.singular());
    let rows: Result<Vec<(String, i64, Option<String>)>, _> = arsenal_store::query_as(
        "SELECT substr(path, $3), size_bytes, checksum_sha1::text FROM artifacts \
         WHERE repository_id = $1 AND NOT is_deleted AND starts_with(path, $2) ORDER BY path",
    )
    .bind(repo.id)
    .bind(&files_root)
    .bind(files_root.chars().count() as i32 + 1)
    .fetch_all(&state.db)
    .await;
    match rows {
        Ok(files) => axum::Json(entries(&files, &t.sub, t.recursive)).into_response(),
        Err(e) => {
            ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tree_requests_only() {
        let t = parse(
            &Method::GET,
            "api/models/o/n/tree/main",
            Some("recursive=true&expand=false"),
        )
        .unwrap();
        assert_eq!(
            t,
            TreeReq {
                kind: Kind::Model,
                id: "o/n".into(),
                rev: "main".into(),
                sub: String::new(),
                recursive: true
            }
        );
        let t = parse(&Method::GET, "/api/datasets/o/d/tree/v1/a/b", None).unwrap();
        assert_eq!(
            (t.kind, t.sub.as_str(), t.recursive),
            (Kind::Dataset, "a/b", false)
        );
        assert!(parse(&Method::POST, "api/models/o/n/tree/main", None).is_none());
        assert!(parse(&Method::GET, "api/models/o/n/revision/main", None).is_none());
        assert!(parse(&Method::GET, "api/models/o/n/tree/..", None).is_none());
        assert!(parse(&Method::GET, "api/models/o/n/tree/main/../x", None).is_none());
        assert!(parse(&Method::GET, "api/spaces/o/n/tree/main", None).is_none());
    }

    #[test]
    fn picks_the_newest_folder_by_branch_or_commit() {
        let info = Kind::Model.info_file();
        let sha = "a".repeat(40);
        let rows = vec![
            (
                format!("models/o/n/v1_2026-01-01T00:00:00.000Z/{info}"),
                Some("b".repeat(40)),
            ),
            (
                format!("models/o/n/v1_2026-02-01T00:00:00.000Z/{info}"),
                Some(sha.clone()),
            ),
            (format!("models/o/n/main_1/{info}"), None),
            (
                "models/o/n/v1_2026-03-01T00:00:00.000Z/model/x".into(),
                None,
            ),
        ];
        let newest = "models/o/n/v1_2026-02-01T00:00:00.000Z";
        assert_eq!(
            pick_folder(&rows, "models/o/n", Kind::Model, "v1").as_deref(),
            Some(newest)
        );
        assert_eq!(
            pick_folder(&rows, "models/o/n", Kind::Model, &sha).as_deref(),
            Some(newest)
        );
        assert_eq!(
            pick_folder(&rows, "models/o/n", Kind::Model, "main").as_deref(),
            Some("models/o/n/main_1")
        );
        assert_eq!(pick_folder(&rows, "models/o/n", Kind::Model, "v2"), None);
    }

    #[test]
    fn lists_files_and_directories() {
        let files = vec![
            ("config.json".to_string(), 8, Some("s1".to_string())),
            ("sub/deep/w.bin".to_string(), 3, None),
        ];
        let rec = entries(&files, "", true);
        let paths: Vec<_> = rec
            .iter()
            .map(|e| {
                format!(
                    "{}:{}",
                    e["type"].as_str().unwrap(),
                    e["path"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            paths,
            [
                "directory:sub",
                "directory:sub/deep",
                "file:config.json",
                "file:sub/deep/w.bin"
            ]
        );
        assert_eq!(rec[2]["oid"], "s1");
        assert_eq!(rec[2]["size"], 8);
        let top = entries(&files, "", false);
        assert_eq!(top.len(), 2);
        assert_eq!(top[0]["path"], "sub");
        assert_eq!(top[1]["path"], "config.json");
        let sub = entries(&files, "sub", false);
        assert_eq!(sub.len(), 1);
        assert_eq!(sub[0]["path"], "sub/deep");
        assert!(entries(&files, "nope", true).is_empty());
    }
}
