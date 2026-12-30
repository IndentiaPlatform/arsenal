//! WebDAV `PROPFIND` on repository content (REQ-LATER-MISC-002).
//!
//! `PROPFIND /artifactory/<repo>/<path>` with `Depth: 0` describes the item
//! itself, any other depth also the immediate children of a folder. The
//! answer is `207` `application/xml` with a `D:multistatus` holding one
//! `D:response` per item: `D:href` `/artifactory/<repo>/<path>` (folders with
//! a trailing slash), `D:resourcetype` (`D:collection` for a folder),
//! `D:getcontentlength` and `D:getlastmodified`. The data is the storage
//! API's view ([`crate::compat::storage::dav_view`]), so visibility is the
//! same: an unreadable repository or a missing path answers `404`.
//!
//! Hook H2 in `compat/content/mod.rs::content()` sends every `PROPFIND`
//! here; `LOCK`/`UNLOCK` keep the content dispatcher's `405`.

use axum::extract::Request;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::api::middleware::auth::{extract_token, try_resolve_auth_outcome, AuthOutcome};
use crate::api::SharedState;
use crate::compat::auth::CompatAuthState;

/// Whether `method` is the WebDAV `PROPFIND`.
pub fn is_propfind(method: &Method) -> bool {
    method.as_str() == "PROPFIND"
}

/// One `D:response` of the multistatus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DavEntry {
    /// Repository-relative path, decoded, without leading or trailing slash.
    pub path: String,
    pub folder: bool,
    pub size: i64,
    pub modified: Option<DateTime<Utc>>,
}

/// `Depth: 0` lists the item alone; `1`, `infinity` or no header also the
/// immediate children (never deeper).
pub fn wants_children(depth: Option<&str>) -> bool {
    !matches!(depth.map(str::trim), Some("0"))
}

/// The entries of a storage view: the item from its info body, then the
/// children from the `?list` body (their `uri` is `/`-rooted relative to
/// the folder).
pub fn entries(path: &str, info: &Value, list: Option<&Value>) -> Vec<DavEntry> {
    let path = path.trim_matches('/');
    let folder = info.get("children").is_some();
    let mut out = vec![DavEntry {
        path: path.to_string(),
        folder,
        size: if folder { 0 } else { size_of(info) },
        modified: time_of(info),
    }];
    let files = list
        .and_then(|l| l.get("files"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for f in files {
        let rel = f
            .get("uri")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim_matches('/');
        if rel.is_empty() {
            continue;
        }
        let folder = f.get("folder").and_then(Value::as_bool).unwrap_or(false);
        out.push(DavEntry {
            path: if path.is_empty() {
                rel.to_string()
            } else {
                format!("{path}/{rel}")
            },
            folder,
            size: if folder { 0 } else { size_of(f).max(0) },
            modified: time_of(f),
        });
    }
    out
}

fn size_of(v: &Value) -> i64 {
    match v.get("size") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn time_of(v: &Value) -> Option<DateTime<Utc>> {
    let raw = v
        .get("lastModified")
        .or_else(|| v.get("created"))?
        .as_str()?;
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// `/artifactory/<key>/<path>`, each segment percent-encoded, folders with
/// a trailing slash.
pub fn href(key: &str, entry: &DavEntry) -> String {
    let mut out = format!("/artifactory/{}", urlencoding::encode(key));
    for seg in entry.path.split('/').filter(|s| !s.is_empty()) {
        out.push('/');
        out.push_str(&urlencoding::encode(seg));
    }
    if entry.folder {
        out.push('/');
    }
    out
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The `D:multistatus` document.
pub fn multistatus(key: &str, entries: &[DavEntry]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<D:multistatus xmlns:D=\"DAV:\">\n",
    );
    for e in entries {
        let name = e.path.rsplit('/').next().unwrap_or_default();
        let kind = if e.folder { "<D:collection/>" } else { "" };
        let modified = e
            .modified
            .map(|t| t.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
            .unwrap_or_default();
        out.push_str(&format!(
            "<D:response>\n<D:href>{}</D:href>\n<D:propstat>\n<D:prop>\n\
             <D:displayname>{}</D:displayname>\n<D:resourcetype>{kind}</D:resourcetype>\n\
             <D:getcontentlength>{}</D:getcontentlength>\n\
             <D:getlastmodified>{modified}</D:getlastmodified>\n</D:prop>\n\
             <D:status>HTTP/1.1 200 OK</D:status>\n</D:propstat>\n</D:response>\n",
            xml_escape(&href(key, e)),
            xml_escape(name),
            e.size,
        ));
    }
    out.push_str("</D:multistatus>\n");
    out
}

/// Answer a `PROPFIND` on `<key>/<path>` (both decoded). Takes the request
/// by value: a borrowed body held across an await is not `Send`.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    request: Request,
    key: &str,
    path: &str,
) -> Response {
    let user =
        match try_resolve_auth_outcome(&auth.auth_service, extract_token(&request), true).await {
            AuthOutcome::Resolved(user) => user,
            outcome => return crate::compat::npm_api::refusal(request.uri().path(), outcome),
        };
    let depth = request.headers().get("depth").and_then(|v| v.to_str().ok());
    let base = format!(
        "{}/artifactory",
        crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri())
        )
        .trim_end_matches('/')
    );
    let path = path.trim_matches('/');
    let view =
        crate::compat::storage::dav_view(state, &user, &base, key, path, wants_children(depth));
    let (info, list) = match view.await {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let body = multistatus(key, &entries(path, &info, list.as_ref()));
    let mut resp = (StatusCode::MULTI_STATUS, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    resp
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn propfind_is_recognised_lock_is_not() {
        assert!(is_propfind(&Method::from_bytes(b"PROPFIND").unwrap()));
        assert!(!is_propfind(&Method::from_bytes(b"LOCK").unwrap()));
        assert!(!is_propfind(&Method::GET));
    }

    #[test]
    fn depth_zero_alone_skips_children() {
        assert!(!wants_children(Some("0")));
        assert!(!wants_children(Some(" 0 ")));
        assert!(wants_children(Some("1")));
        assert!(wants_children(Some("infinity")));
        assert!(wants_children(None));
    }

    #[test]
    fn folder_entries_name_children_under_the_folder() {
        let info = json!({"repo": "r", "path": "/dir", "lastModified": "2026-12-04T10:00:00.000Z", "children": []});
        let list = json!({"files": [
            {"uri": "/a.txt", "size": 5, "lastModified": "2026-12-04T11:00:00.000Z", "folder": false},
            {"uri": "/sub", "size": -1, "lastModified": "2026-12-04T10:00:00.000Z", "folder": true},
        ]});
        let e = entries("dir/", &info, Some(&list));
        assert_eq!(e.len(), 3);
        assert_eq!((e[0].path.as_str(), e[0].folder), ("dir", true));
        assert_eq!(
            (e[1].path.as_str(), e[1].size, e[1].folder),
            ("dir/a.txt", 5, false)
        );
        assert_eq!(
            (e[2].path.as_str(), e[2].size, e[2].folder),
            ("dir/sub", 0, true)
        );
        assert_eq!(href("r", &e[0]), "/artifactory/r/dir/");
        assert_eq!(href("r", &e[1]), "/artifactory/r/dir/a.txt");
    }

    #[test]
    fn file_entry_reads_the_string_size() {
        let info =
            json!({"path": "/x y.bin", "size": "42", "lastModified": "2026-12-04T10:00:00.000Z"});
        let e = entries("x y.bin", &info, None);
        assert_eq!(e.len(), 1);
        assert_eq!((e[0].size, e[0].folder), (42, false));
        assert_eq!(href("r", &e[0]), "/artifactory/r/x%20y.bin");
    }

    #[test]
    fn root_children_have_no_leading_slash() {
        let info = json!({"children": []});
        let list = json!({"files": [{"uri": "/f", "size": 1, "folder": false}]});
        let e = entries("", &info, Some(&list));
        assert_eq!(href("r", &e[0]), "/artifactory/r/");
        assert_eq!(e[1].path, "f");
    }

    #[test]
    fn multistatus_carries_href_type_length_and_date() {
        let t = DateTime::parse_from_rfc3339("2026-12-04T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let doc = multistatus(
            "r",
            &[
                DavEntry {
                    path: "dir".into(),
                    folder: true,
                    size: 0,
                    modified: Some(t),
                },
                DavEntry {
                    path: "dir/a&b.txt".into(),
                    folder: false,
                    size: 7,
                    modified: None,
                },
            ],
        );
        assert!(doc.starts_with("<?xml"));
        assert!(doc.contains("<D:multistatus xmlns:D=\"DAV:\">"));
        assert!(doc.contains("<D:href>/artifactory/r/dir/</D:href>"));
        assert!(doc.contains("<D:resourcetype><D:collection/></D:resourcetype>"));
        assert!(doc.contains("<D:href>/artifactory/r/dir/a%26b.txt</D:href>"));
        assert!(doc.contains("<D:displayname>a&amp;b.txt</D:displayname>"));
        assert!(doc.contains("<D:getcontentlength>7</D:getcontentlength>"));
        assert!(
            doc.contains("<D:getlastmodified>Fri, 04 Dec 2026 10:00:00 GMT</D:getlastmodified>")
        );
        assert_eq!(doc.matches("<D:response>").count(), 2);
    }
}
