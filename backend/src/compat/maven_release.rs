//! The `[RELEASE]` token of a Maven download path (REQ-INTEGRATIONS-030).
//!
//! `GET /artifactory/<maven local>/<g>/<a>/[RELEASE]/<a>-[RELEASE].jar`
//! serves the file of the highest release (non-SNAPSHOT) version under
//! `<g>/<a>/`, by Maven version order and independent of deploy order. The
//! token is replaced in the folder and the file name before the read is
//! planned; a path without a release version is left as it is (the read then
//! answers `404`).
//!
//! Hook: one call to [`apply`] in `content::content`, after the repository
//! lookup.

use arsenal_store::StorePool;
use axum::http::Method;

use super::content::rewrite::RepoKind;

use crate::formats::maven_version::MavenVersion;

/// The token as written in a path.
pub const TOKEN: &str = "[RELEASE]";

/// The token as a client may percent-encode it.
const ENCODED: [&str; 2] = ["%5BRELEASE%5D", "%5brelease%5d"];

/// The `<g>/<a>/` folder whose versions a token path asks about: the path
/// up to the `[RELEASE]` folder segment. `None` when no folder segment is
/// the token (a token only in the file name is not resolved).
pub fn artifact_folder(path: &str) -> Option<String> {
    let trimmed = path.trim_start_matches('/');
    let segments: Vec<&str> = trimmed.split('/').collect();
    let at = segments[..segments.len().saturating_sub(1)]
        .iter()
        .position(|s| *s == TOKEN)?;
    if at == 0 {
        return None;
    }
    Some(format!("{}/", segments[..at].join("/")))
}

/// The highest release version among `versions` (SNAPSHOTs and empty names
/// skipped).
pub fn release_version(versions: &[String]) -> Option<&String> {
    versions
        .iter()
        .filter(|v| !v.is_empty() && !v.ends_with("-SNAPSHOT"))
        .max_by(|a, b| MavenVersion::parse(a).cmp(&MavenVersion::parse(b)))
}

/// `text` with every form of the token replaced by `version`.
pub fn substitute(text: &str, version: &str) -> String {
    let mut out = text.replace(TOKEN, version);
    for enc in ENCODED {
        out = out.replace(enc, version);
    }
    out
}

/// Most version folders one `[RELEASE]` read considers. The read runs
/// before any permission check, anonymous included, so the scan is bounded
/// (review 2026-12-06, finding 21).
const MAX_VERSIONS: i64 = 5000;

/// The version folders directly under `folder` holding at least one file
/// (at most [`MAX_VERSIONS`]).
async fn versions(db: &StorePool, key: &str, folder: &str) -> Vec<String> {
    arsenal_store::query_scalar(
        "SELECT DISTINCT split_part(substr(a.path, length($2) + 1), '/', 1) \
         FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         WHERE r.key = $1 AND a.is_deleted = false AND starts_with(a.path, $2) \
         AND strpos(substr(a.path, length($2) + 1), '/') > 0 \
         LIMIT $3",
    )
    .bind(key)
    .bind(folder)
    .bind(MAX_VERSIONS)
    .fetch_all(db)
    .await
    .unwrap_or_default()
}

/// The decoded and raw paths of a read with the token resolved, or `None`
/// when the path has no token folder or no release version exists.
pub async fn resolve(db: &StorePool, key: &str, path: &str, raw: &str) -> Option<(String, String)> {
    let folder = artifact_folder(path)?;
    let found = versions(db, key, &folder).await;
    let version = release_version(&found)?.clone();
    Some((substitute(path, &version), substitute(raw, &version)))
}

/// The read's `(decoded, raw)` paths with the token resolved for a GET/HEAD
/// in a local Maven repository; unchanged otherwise.
pub async fn apply(
    db: &StorePool,
    method: &Method,
    repo: Option<&RepoKind>,
    key: &str,
    path: String,
    raw: String,
) -> (String, String) {
    let eligible = matches!(*method, Method::GET | Method::HEAD)
        && path.contains(TOKEN)
        && repo.is_some_and(|r| {
            r.repo_type == "local" && matches!(r.format.as_str(), "maven" | "gradle")
        });
    if !eligible {
        return (path, raw);
    }
    match resolve(db, key, &path, &raw).await {
        Some(done) => done,
        None => (path, raw),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn folder_is_the_path_before_the_token_folder() {
        assert_eq!(
            artifact_folder("org/ep/lib/[RELEASE]/lib-[RELEASE].jar").as_deref(),
            Some("org/ep/lib/")
        );
        assert_eq!(
            artifact_folder("/org/ep/lib/[RELEASE]/lib-[RELEASE].jar").as_deref(),
            Some("org/ep/lib/")
        );
        assert_eq!(artifact_folder("org/ep/lib/1.0/lib-[RELEASE].jar"), None);
        assert_eq!(artifact_folder("[RELEASE]/x.jar"), None);
        assert_eq!(artifact_folder("org/ep/lib/1.0/lib-1.0.jar"), None);
    }

    #[test]
    fn release_follows_version_order_not_deploy_order() {
        assert_eq!(release_version(&s(&["1.1", "1.0"])).unwrap(), "1.1");
        assert_eq!(release_version(&s(&["1.0", "1.1"])).unwrap(), "1.1");
        assert_eq!(release_version(&s(&["1.9", "1.10"])).unwrap(), "1.10");
        assert_eq!(
            release_version(&s(&["1.0", "2.0-SNAPSHOT", "1.0-rc1"])).unwrap(),
            "1.0"
        );
        assert_eq!(release_version(&s(&["2.0-SNAPSHOT"])), None);
        assert_eq!(release_version(&[]), None);
    }

    #[test]
    fn substitute_replaces_plain_and_encoded_tokens() {
        assert_eq!(
            substitute("a/b/[RELEASE]/b-[RELEASE].jar", "1.1"),
            "a/b/1.1/b-1.1.jar"
        );
        assert_eq!(
            substitute("a/b/%5BRELEASE%5D/b-%5brelease%5d.jar", "1.1"),
            "a/b/1.1/b-1.1.jar"
        );
    }
}
