//! `?list` and `?lastModified` on the storage API (plan 3.2, 3.3;
//! REQ-AF-STORAGE-003, REQ-AF-STORAGE-004).
//!
//! The flat file list itself is the MVP's (`storage.rs::file_list`, shared
//! with the PyPI and OCI trees); this module adds `includeRootPath=1` (the
//! listed folder itself as `uri: "/"`) and derives `?lastModified` from the
//! same list, so hosted, remote-cache and container trees answer alike.

use axum::{
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};

use super::super::error::ArtifactoryError;
use super::super::storage::{self, Node};
use super::{ApiResult, Request};

fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Puts the listed folder itself first in `body.files` as `uri: "/"`
/// (`includeRootPath=1`); a body without `files` is left alone.
pub fn add_root_path(body: &mut Value, created: DateTime<Utc>) {
    if let Some(files) = body.get_mut("files").and_then(Value::as_array_mut) {
        if files.iter().any(|f| f["uri"] == "/") {
            return;
        }
        files.insert(
            0,
            json!({
                "uri": "/",
                "size": -1,
                "lastModified": ts(created),
                "folder": true,
            }),
        );
    }
}

/// The most recently modified file of a deep file list: its folder-relative
/// path (no leading slash) and its `lastModified`. Ties go to the first in
/// list order (sorted by path). The timestamps are RFC 3339 UTC with a fixed
/// millisecond precision, so they compare as strings.
pub fn newest_file(body: &Value) -> Option<(String, String)> {
    let mut best: Option<(&str, &str)> = None;
    for f in body.get("files")?.as_array()? {
        if f["folder"].as_bool().unwrap_or(false) {
            continue;
        }
        let (Some(uri), Some(lm)) = (f["uri"].as_str(), f["lastModified"].as_str()) else {
            continue;
        };
        if best.is_none_or(|(_, b)| lm > b) {
            best = Some((uri, lm));
        }
    }
    best.map(|(uri, lm)| (uri.trim_start_matches('/').to_string(), lm.to_string()))
}

/// `folder` joined with a folder-relative path.
pub fn join(folder: &str, rel: &str) -> String {
    match (folder.is_empty(), rel.is_empty()) {
        (true, _) => rel.to_string(),
        (_, true) => folder.to_string(),
        _ => format!("{folder}/{rel}"),
    }
}

/// The `?lastModified` body.
pub fn last_modified_body(uri: String, last_modified: String) -> Value {
    json!({ "uri": uri, "lastModified": last_modified })
}

/// `GET ?list[&deep][&listFolders][&mdTimestamps][&includeRootPath]` (003).
pub(in crate::compat) async fn list(req: &Request<'_>, node: &Node) -> ApiResult<Response> {
    let Node::Folder(created, _) = node else {
        return Err(ArtifactoryError::bad_request(format!(
            "Expected a folder but found a file: {}/{}",
            req.target.key, req.path
        )));
    };
    let mut body = storage::file_list(
        req.state, req.target, req.base, req.path, *created, req.query,
    )
    .await?;
    if req.flag("includeRootPath") {
        add_root_path(&mut body, *created);
    }
    Ok(Json(body).into_response())
}

/// `GET ?lastModified` (004): a file names itself, a folder the newest file
/// below it (the folder itself when it holds no file).
pub(in crate::compat) async fn last_modified(
    req: &Request<'_>,
    node: &Node,
) -> ApiResult<Response> {
    let key = &req.target.key;
    let (path, lm) = match node {
        Node::File(item, _) => (req.path.to_string(), ts(item.created)),
        Node::Folder(created, _) => {
            let deep = vec![("deep".to_string(), Some("1".to_string()))];
            let body =
                storage::file_list(req.state, req.target, req.base, req.path, *created, &deep)
                    .await?;
            match newest_file(&body) {
                Some((rel, lm)) => (join(req.path, &rel), lm),
                None => (req.path.to_string(), ts(*created)),
            }
        }
    };
    let uri = storage::storage_uri(req.base, key, &path);
    Ok(Json(last_modified_body(uri, lm)).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn root_path_goes_first_once() {
        let mut body = json!({"files": [{"uri": "/a", "folder": true, "size": -1}]});
        add_root_path(&mut body, at("2026-12-01T10:00:00Z"));
        assert_eq!(body["files"][0]["uri"], "/");
        assert_eq!(body["files"][0]["folder"], true);
        assert_eq!(body["files"][0]["size"], -1);
        assert_eq!(body["files"][0]["lastModified"], "2026-12-01T10:00:00.000Z");
        add_root_path(&mut body, at("2026-12-01T10:00:00Z"));
        assert_eq!(body["files"].as_array().unwrap().len(), 2);
        let mut none = json!({"uri": "x"});
        add_root_path(&mut none, at("2026-12-01T10:00:00Z"));
        assert!(none.get("files").is_none());
    }

    #[test]
    fn newest_file_skips_folders_and_keeps_first_tie() {
        let body = json!({"files": [
            {"uri": "/", "folder": true, "lastModified": "2027-01-01T00:00:00.000Z"},
            {"uri": "/a/old.txt", "folder": false, "lastModified": "2026-12-01T10:00:00.000Z"},
            {"uri": "/b/new.txt", "folder": false, "lastModified": "2026-12-01T10:00:02.000Z"},
            {"uri": "/c/same.txt", "folder": false, "lastModified": "2026-12-01T10:00:02.000Z"},
            {"uri": "/broken", "folder": false},
        ]});
        assert_eq!(
            newest_file(&body),
            Some(("b/new.txt".into(), "2026-12-01T10:00:02.000Z".into()))
        );
        assert_eq!(newest_file(&json!({"files": []})), None);
        assert_eq!(newest_file(&json!({})), None);
    }

    #[test]
    fn join_and_body() {
        assert_eq!(join("", "a/b"), "a/b");
        assert_eq!(join("d", ""), "d");
        assert_eq!(join("d", "a/b"), "d/a/b");
        assert_eq!(
            last_modified_body("u".into(), "t".into()),
            json!({"uri": "u", "lastModified": "t"})
        );
    }
}
