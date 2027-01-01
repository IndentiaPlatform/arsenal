//! Maven remote options (plan J5): `fetchJarsEagerly`,
//! `fetchSourcesEagerly` and `listRemoteFolderItems`.
//!
//! * **Eager fetch.** A successful remote read of `<a>-<v>.pom` prefetches
//!   `<a>-<v>.jar` (`fetchJarsEagerly`), a read of `<a>-<v>.jar` prefetches
//!   `<a>-<v>-sources.jar` (`fetchSourcesEagerly`). The prefetch runs in the
//!   background through the native proxy cache with no caller identity (the
//!   system fills its own cache), so the bytes land in `<key>-cache`.
//! * **Remote folder listing.** A folder read (`.../`) on a remote with
//!   `listRemoteFolderItems:false` lists only what the cache holds, and is
//!   `404` when nothing below the folder is cached. With `true` the native
//!   route answers from the upstream listing.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::StreamExt;

use crate::api::handlers::proxy_helpers::build_remote_repo_with_format;
use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::models::repository::RepositoryFormat;

use super::super::hooks::FmtRepo;

fn flag(repo: &FmtRepo, key: &str) -> bool {
    repo.config
        .get(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// The sibling an eager-fetch option prefetches after a read of `path`.
///
/// Only the main artifact of a maven-2 coordinate counts: the file name must
/// be `<artifactId>-<version>.<ext>` with `artifactId` and `version` the two
/// folders above it, so classifier files (`-sources.jar`, `-javadoc.jar`)
/// and metadata never trigger a fetch.
pub fn eager_sibling(path: &str, jars: bool, sources: bool) -> Option<String> {
    let mut parts = path.rsplitn(4, '/');
    let file = parts.next()?;
    let version = parts.next()?;
    let artifact = parts.next()?;
    parts.next()?; // a groupId folder is required
    let stem = format!("{artifact}-{version}");
    let dir = &path[..path.len() - file.len()];
    match file.strip_prefix(stem.as_str())? {
        ".pom" if jars => Some(format!("{dir}{stem}.jar")),
        ".jar" if sources => Some(format!("{dir}{stem}-sources.jar")),
        _ => None,
    }
}

/// `after_read` of a remote maven repository: start the eager fetch a
/// successful read calls for.
pub async fn after_read(
    state: &SharedState,
    repo: &FmtRepo,
    path: &str,
    response: Response,
) -> Response {
    if repo.rclass != "remote" || response.status() != StatusCode::OK {
        return response;
    }
    let jars = flag(repo, "fetchJarsEagerly");
    let sources = flag(repo, "fetchSourcesEagerly");
    if let Some(sibling) = eager_sibling(path, jars, sources) {
        prefetch(state, repo, sibling);
    }
    response
}

fn in_flight() -> &'static Mutex<HashSet<(String, String)>> {
    static SET: OnceLock<Mutex<HashSet<(String, String)>>> = OnceLock::new();
    SET.get_or_init(Default::default)
}

/// Fill the proxy cache with `path` in the background; one fetch per
/// `(repository, path)` at a time, none when the cache already holds it.
fn prefetch(state: &SharedState, repo: &FmtRepo, path: String) {
    let Some(proxy) = state.proxy_service.clone() else {
        return;
    };
    let entry = (repo.key.clone(), path.clone());
    if !in_flight().lock().expect("eager set").insert(entry.clone()) {
        return;
    }
    let (db, id, key) = (state.db.clone(), repo.id, repo.key.clone());
    tokio::spawn(async move {
        if !proxy.is_cache_fresh(&key, &path).await {
            let upstream: Option<Option<String>> =
                arsenal_store::query_scalar("SELECT upstream_url FROM repositories WHERE id = $1")
                    .bind(id)
                    .fetch_optional(&db)
                    .await
                    .ok();
            if let Some(Some(url)) = upstream {
                let remote = build_remote_repo_with_format(id, &key, &url, RepositoryFormat::Maven);
                match proxy.fetch_artifact_streaming(&remote, &path).await {
                    Ok(fetched) => {
                        let mut body = fetched.body;
                        while let Some(chunk) = body.next().await {
                            if chunk.is_err() {
                                break;
                            }
                        }
                    }
                    Err(e) => tracing::debug!(error = %e, key, path, "eager fetch failed"),
                }
            }
        }
        in_flight().lock().expect("eager set").remove(&entry);
    });
}

/// Whether a read path names a folder (`""` = the root, or a trailing `/`).
pub fn is_folder(path: &str) -> bool {
    path.is_empty() || path.ends_with('/')
}

/// The direct children of `folder` (with its trailing `/`, `""` = root)
/// among cached `paths`: file names, and sub-folder names with a `/`.
pub fn children(folder: &str, paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = paths
        .iter()
        .filter_map(|p| p.strip_prefix(folder))
        .filter(|rest| !rest.is_empty())
        .map(|rest| match rest.split_once('/') {
            Some((dir, _)) => format!("{dir}/"),
            None => rest.to_string(),
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A plain Artifactory-style HTML listing of `entries` under `title`.
pub fn listing_html(title: &str, entries: &[String]) -> String {
    let title = html_escape(title);
    let mut html = format!(
        "<!DOCTYPE html>\n<html>\n<head><meta name=\"robots\" content=\"noindex\" />\n\
         <title>Index of {title}</title>\n</head>\n<body>\n<h1>Index of {title}</h1>\n\
         <pre>Name\n<hr/><a href=\"../\">../</a>\n"
    );
    for e in entries {
        let e = html_escape(e);
        html.push_str(&format!("<a href=\"{e}\">{e}</a>\n"));
    }
    html.push_str("</pre>\n<hr/></body>\n</html>\n");
    html
}

/// `before_read` of a remote maven repository: with
/// `listRemoteFolderItems:false` a folder read lists the cache only.
pub async fn before_read(state: &SharedState, repo: &FmtRepo, path: &str) -> Option<Response> {
    if repo.rclass != "remote" || !is_folder(path) || flag(repo, "listRemoteFolderItems") {
        return None;
    }
    let cached = match &state.proxy_service {
        Some(proxy) => proxy.list_cached_paths(&repo.key).await,
        None => Vec::new(),
    };
    let entries = children(path, &cached);
    // The root of a repository always exists: an empty cache lists nothing
    // there instead of a folder that "could not be found".
    if entries.is_empty() && !path.is_empty() {
        return Some(
            ArtifactoryError::not_found(format!(
                "Could not find folder '{}' in remote repository '{}'",
                path.trim_end_matches('/'),
                repo.key
            ))
            .into_response(),
        );
    }
    let body = listing_html(&format!("{}/{}", repo.key, path), &entries);
    Some(
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            Body::from(body),
        )
            .into_response(),
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

    fn repo(rclass: &str, config: serde_json::Value) -> FmtRepo {
        FmtRepo {
            id: Uuid::nil(),
            key: "r".into(),
            rclass: rclass.into(),
            package_type: "maven".into(),
            config,
        }
    }

    #[test]
    fn eager_siblings_follow_the_main_artifact_only() {
        let pom = "junit/junit/4.12/junit-4.12.pom";
        let jar = "junit/junit/4.12/junit-4.12.jar";
        assert_eq!(eager_sibling(pom, true, false).as_deref(), Some(jar));
        assert_eq!(eager_sibling(pom, false, true), None);
        assert_eq!(
            eager_sibling(jar, false, true).as_deref(),
            Some("junit/junit/4.12/junit-4.12-sources.jar")
        );
        assert_eq!(eager_sibling(jar, true, false), None);
        for other in [
            "junit/junit/4.12/junit-4.12-sources.jar",
            "junit/junit/4.12/junit-4.12-javadoc.jar",
            "junit/junit/4.12/junit-4.12.pom.sha1",
            "junit/junit/maven-metadata.xml",
            "junit/4.12/junit-4.12.pom",
            "junit-4.12.pom",
            "",
        ] {
            assert_eq!(eager_sibling(other, true, true), None, "{other}");
        }
    }

    #[test]
    fn folders_list_their_direct_children() {
        assert!(is_folder(""));
        assert!(is_folder("a/b/"));
        assert!(!is_folder("a/b"));
        let cached: Vec<String> = ["g/a/1/a-1.jar", "g/a/1/a-1.pom", "g/a/2/a-2.pom", "h/x"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(children("g/a/1/", &cached), ["a-1.jar", "a-1.pom"]);
        assert_eq!(children("g/a/", &cached), ["1/", "2/"]);
        assert_eq!(children("", &cached), ["g/", "h/"]);
        assert!(children("z/", &cached).is_empty());
        let html = listing_html("r/g/a/<1>/", &["a-1.jar".into()]);
        assert!(html.contains("<a href=\"a-1.jar\">a-1.jar</a>"));
        assert!(html.contains("Index of r/g/a/&lt;1&gt;/"));
    }

    #[tokio::test]
    async fn folder_reads_are_gated_on_remotes_without_listing() {
        let state = crate::compat::tests::test_state();
        let off = repo("remote", json!({}));
        let got = before_read(&state, &off, "g/a/1/").await.expect("refused");
        assert_eq!(got.status(), StatusCode::NOT_FOUND);
        let root = before_read(&state, &off, "").await.expect("listed");
        assert_eq!(root.status(), StatusCode::OK);
        let on = repo("remote", json!({"listRemoteFolderItems": true}));
        assert!(before_read(&state, &on, "g/a/1/").await.is_none());
        assert!(before_read(&state, &off, "g/a/1/a-1.jar").await.is_none());
        let local = repo("local", json!({}));
        assert!(before_read(&state, &local, "g/a/1/").await.is_none());
    }

    #[tokio::test]
    async fn eager_fetch_leaves_the_response_alone() {
        let state = crate::compat::tests::test_state();
        let r = repo("remote", json!({"fetchJarsEagerly": true}));
        let resp = StatusCode::OK.into_response();
        let out = after_read(&state, &r, "g/a/1/a-1.pom", resp).await;
        assert_eq!(out.status(), StatusCode::OK);
        let resp = StatusCode::NOT_FOUND.into_response();
        let out = after_read(&state, &r, "g/a/1/a-1.pom", resp).await;
        assert_eq!(out.status(), StatusCode::NOT_FOUND);
    }
}
