//! Xray download blocking (plan task 4.5; REQ-SCAN-046, 048, 049).
//!
//! A read of a file is refused with `403` while its artifact has at least one
//! blocking violation: a violation of a rule with `block_download.active`,
//! raised by an active watch and not covered by an ignore rule. The decision
//! is read from `compat_xr_violations` on every request, so a lifted rule,
//! policy or watch (re-evaluated by the worker on the policy-change mark, or
//! cascaded away on a watch delete) serves the file again at once.
//!
//! Two hooks call in: [`refuse`] on the `/artifactory/<repo>/<path>` content
//! read (H5) with the exact stored path, and [`refuse_api`] on a format-API
//! file read (H6, `/artifactory/api/<fmt>/<repo>/<rest>`) by file name, since
//! the npm/PyPI client paths do not spell the stored path. Package metadata
//! (npm packument, `maven-metadata.xml`, the PyPI simple index) is never
//! refused. A database error never blocks: the read goes on as before.

use arsenal_store::StorePool;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;

use super::state::stored_key;

/// The `403` text of a refused download.
pub fn refusal_text(path: &str, repo: &str) -> String {
    format!(
        "Artifact download request rejected: {path} was not downloaded due to the download \
         blocking policy configured in Xray for {repo}."
    )
}

/// The refusal response.
pub fn refusal(path: &str, repo: &str) -> Response {
    ArtifactoryError::new(StatusCode::FORBIDDEN, refusal_text(path, repo)).into_response()
}

/// Whether `path` names package metadata, which blocking never refuses.
pub fn is_metadata(path: &str) -> bool {
    let path = path.trim_end_matches('/');
    let name = path.rsplit('/').next().unwrap_or(path);
    name.starts_with("maven-metadata.xml")
        || path == "simple"
        || path.starts_with("simple/")
        || name == "package.json"
}

/// The file name a format-API read asks for, or `None` for metadata and for
/// anything that does not name a file (an npm packument, a directory).
pub fn api_file_name(rest: &str) -> Option<&str> {
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    if rest.is_empty() || rest.ends_with('/') || is_metadata(rest) {
        return None;
    }
    let name = rest.rsplit('/').next()?;
    // An npm packument has no `-/` segment; only tarball reads do.
    let npm_packument = !rest.contains("/-/") && !rest.contains('/');
    (!name.is_empty() && name.contains('.') && !npm_packument).then_some(name)
}

/// The stored path a format-API read asks for, and the file name to match
/// when the client path does not spell the stored one. An npm tarball read
/// (`<package>/-/<file>`) is the stored path itself, so it matches exactly:
/// by name, `p-1.0.0.tgz` would also hit `@s/p/-/p-1.0.0.tgz`.
fn api_lookup<'a>(rest: &str, name: &'a str) -> (String, &'a str) {
    let path = rest.split(['?', '#']).next().unwrap_or(rest);
    if path.contains("/-/") {
        let decoded = urlencoding::decode(path).map_or_else(|_| path.into(), |d| d.into_owned());
        (decoded.trim_matches('/').to_string(), "")
    } else {
        (path.to_string(), name)
    }
}

/// The repository keys an addressed key is stored under.
fn keys_of(repo: &str) -> Vec<String> {
    std::iter::once(repo.to_string())
        .chain(stored_key(repo).map(str::to_string))
        .collect()
}

/// A blocking violation of an active watch on a live artifact of one of the
/// addressed repositories (or, for a virtual, of its members, at any depth)
/// whose ignore rule, if any, no longer applies (deleted or expired: the
/// worker re-evaluates those on its next round, the read is refused now).
const BLOCKED: &str = "WITH RECURSIVE keys(id) AS ( \
       SELECT id FROM repositories WHERE key = ANY($1) \
       UNION SELECT m.member_repo_id FROM virtual_repo_members m JOIN keys k ON k.id = m.virtual_repo_id) \
     SELECT a.path FROM compat_xr_violations v \
     JOIN compat_xr_watches w ON w.id = v.watch_id AND w.active = true \
     JOIN artifacts a ON a.id = v.artifact_id AND a.is_deleted = false \
     JOIN keys k ON k.id = a.repository_id \
     LEFT JOIN compat_xr_ignore_rules g ON g.id = v.ignore_rule_id \
     WHERE v.is_blocking \
       AND (v.ignore_rule_id IS NULL OR g.id IS NULL OR g.deleted_at IS NOT NULL \
            OR g.expires_at <= now()) \
       AND (a.path = $2 OR ($3 <> '' AND right(a.path, length($3) + 1) = '/' || $3)) \
     LIMIT 1";

/// The stored path of a blocked artifact of `repo` at `path` (exact), or
/// ending in `/<name>` when `name` is non-empty.
pub async fn blocked_path(
    db: &StorePool,
    repo: &str,
    path: &str,
    name: &str,
) -> arsenal_store::Result<Option<String>> {
    arsenal_store::query_scalar(BLOCKED)
        .bind(keys_of(repo))
        .bind(path.trim_matches('/'))
        .bind(name)
        .fetch_optional(db)
        .await
}

async fn decide(state: &SharedState, repo: &str, path: &str, name: &str) -> Option<Response> {
    match blocked_path(&state.db, repo, path, name).await {
        Ok(found) => found.map(|p| refusal(&p, repo)),
        Err(e) => {
            tracing::warn!(error = %e, repo, path, "xray blocking check failed; serving");
            None
        }
    }
}

/// H5: the `403` for a GET/HEAD of a blocked file at `repo`/`path`.
pub async fn refuse(
    state: &SharedState,
    method: &Method,
    repo: &str,
    path: &str,
) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) || is_metadata(path) {
        return None;
    }
    decide(state, repo, path, "").await
}

/// H6: the `403` for a format-API GET/HEAD of a blocked file of `repo`.
pub async fn refuse_api(
    state: &SharedState,
    method: &Method,
    repo: &str,
    rest: &str,
) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let name = api_file_name(rest)?;
    let (path, name) = api_lookup(rest, name);
    decide(state, repo, &path, name).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusal_text_is_the_originals() {
        assert_eq!(
            refusal_text("lodash/-/lodash-4.17.15.tgz", "r"),
            "Artifact download request rejected: lodash/-/lodash-4.17.15.tgz was not \
             downloaded due to the download blocking policy configured in Xray for r."
        );
    }

    #[test]
    fn metadata_is_never_a_blockable_file() {
        for p in [
            "org/x/maven-metadata.xml",
            "org/x/maven-metadata.xml.sha1",
            "simple",
            "simple/urllib3/",
            "x/package.json",
        ] {
            assert!(is_metadata(p), "{p}");
        }
        for p in ["lodash/-/lodash-4.17.15.tgz", "org/x/1/x-1.jar"] {
            assert!(!is_metadata(p), "{p}");
        }
    }

    #[test]
    fn api_file_names_only_for_files() {
        assert_eq!(
            api_file_name("lodash/-/lodash-4.17.15.tgz"),
            Some("lodash-4.17.15.tgz")
        );
        assert_eq!(api_file_name("@s/p/-/p-1.0.0.tgz?x=1"), Some("p-1.0.0.tgz"));
        assert_eq!(
            api_file_name("packages/ab/cd/urllib3-1.24.1-py2.py3-none-any.whl"),
            Some("urllib3-1.24.1-py2.py3-none-any.whl")
        );
        for r in [
            "lodash",
            "lodash.merge",
            "@s%2fp",
            "simple/urllib3/",
            "",
            "a/",
        ] {
            assert_eq!(api_file_name(r), None, "{r}");
        }
    }

    #[test]
    fn npm_tarball_reads_match_their_exact_path() {
        assert_eq!(
            api_lookup("@s%2fp/-/p-1.0.0.tgz?x", "p-1.0.0.tgz"),
            ("@s/p/-/p-1.0.0.tgz".to_string(), "")
        );
        assert_eq!(
            api_lookup("p/-/p-1.0.0.tgz", "p-1.0.0.tgz"),
            ("p/-/p-1.0.0.tgz".to_string(), "")
        );
        let whl = "packages/ab/cd/u-1-py3-none-any.whl";
        assert_eq!(
            api_lookup(whl, "u-1-py3-none-any.whl"),
            (whl.to_string(), "u-1-py3-none-any.whl")
        );
    }

    #[test]
    fn cache_keys_include_the_stored_key() {
        assert_eq!(keys_of("r"), vec!["r"]);
        assert_eq!(keys_of("r-cache"), vec!["r-cache", "r"]);
    }

    #[tokio::test]
    async fn non_reads_are_never_refused() {
        // No database is touched for a write: the method check comes first.
        let state = crate::compat::tests::test_state();
        for m in [Method::PUT, Method::DELETE, Method::POST] {
            assert!(refuse(&state, &m, "r", "a.tgz").await.is_none());
            assert!(refuse_api(&state, &m, "r", "a/-/a-1.tgz").await.is_none());
        }
        // Metadata reads are not looked up either.
        assert!(refuse(&state, &Method::GET, "r", "a/maven-metadata.xml")
            .await
            .is_none());
        assert!(refuse_api(&state, &Method::GET, "r", "lodash")
            .await
            .is_none());
    }

    /// One public repository of `format` holding one artifact at `path`,
    /// with one blocking violation of an active watch (ids: repo, policy,
    /// watch).
    async fn seed_blocked(
        db: &StorePool,
        key: &str,
        format: &str,
        path: &str,
    ) -> (uuid::Uuid, uuid::Uuid, uuid::Uuid) {
        let repo: uuid::Uuid = arsenal_store::query_scalar(
            "INSERT INTO repositories (key, name, format, repo_type, storage_backend, storage_path, \
             is_public) VALUES ($1, $1, $2::repository_format, 'local', 'filesystem', '/tmp/none', \
             true) RETURNING id",
        )
        .bind(key)
        .bind(format)
        .fetch_one(db)
        .await
        .unwrap();
        let art: uuid::Uuid = arsenal_store::query_scalar(
            "INSERT INTO artifacts (repository_id, path, name, version, size_bytes, checksum_sha256, \
             content_type, storage_key) VALUES ($1, $2, 'p', '1.0.0', 6, $3, \
             'application/octet-stream', 'p') RETURNING id",
        )
        .bind(repo)
        .bind(path)
        .bind("d".repeat(64))
        .fetch_one(db)
        .await
        .unwrap();
        let pid: uuid::Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_xr_policies (name, type, rules, author, created_at, modified_at) \
             VALUES ($1, 'security', '[]'::jsonb, 'admin', now(), now()) RETURNING id",
        )
        .bind(format!("{key}-pol"))
        .fetch_one(db)
        .await
        .unwrap();
        let wid: uuid::Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_xr_watches (name, active, resources) VALUES ($1, true, '[]'::jsonb) \
             RETURNING id",
        )
        .bind(format!("{key}-w"))
        .fetch_one(db)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO compat_xr_violations (watch_id, policy_id, rule_name, kind, issue_id, \
             artifact_id, severity, is_blocking) VALUES ($1, $2, 'r', 'security', 'X-1', $3, 'High', true)",
        )
        .bind(wid)
        .bind(pid)
        .bind(art)
        .execute(db)
        .await
        .unwrap();
        (repo, pid, wid)
    }

    async fn unseed(db: &StorePool, (repo, pid, wid): (uuid::Uuid, uuid::Uuid, uuid::Uuid)) {
        for (sql, id) in [
            ("DELETE FROM compat_xr_watches WHERE id = $1", wid),
            ("DELETE FROM compat_xr_policies WHERE id = $1", pid),
            ("DELETE FROM repositories WHERE id = $1", repo),
        ] {
            arsenal_store::query(sql)
                .bind(id)
                .execute(db)
                .await
                .unwrap();
        }
    }

    /// GET `uri` through the whole compat router, anonymously: the status
    /// and the body text.
    async fn get_through_router(db: &StorePool, uri: &str) -> (StatusCode, String) {
        use axum::body::{to_bytes, Body};
        use tower::ServiceExt;
        let state = crate::compat::tests::test_state_with_pool(db.clone());
        let app =
            crate::compat::router(&state, crate::compat::tests::test_native()).with_state(state);
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Plan task 4.6 (REQ-SCAN-047): the hook sits in front of the path each
    /// real client reads a file by (`npm install`, `pip install`,
    /// `mvn dependency:get`); the native routes behind are empty, so only the
    /// hook can answer `403`, and an unblocked file of the same repository
    /// gets past it.
    #[tokio::test]
    async fn every_client_read_path_is_refused_before_the_format_route() {
        let Some(db) = crate::testing::try_pool_with(4).await else {
            return;
        };
        let n = uuid::Uuid::new_v4().simple().to_string();
        let cases = [
            (
                "npm",
                format!("p{n}/-/p{n}-1.0.0.tgz"),
                format!("/artifactory/api/npm/xbc-npm-{n}/p{n}/-/p{n}-1.0.0.tgz"),
                format!("/artifactory/api/npm/xbc-npm-{n}/q{n}/-/q{n}-1.0.0.tgz"),
            ),
            (
                "pypi",
                format!("p{n}/1.0.0/p{n}-1.0.0-py3-none-any.whl"),
                format!(
                    "/artifactory/api/pypi/xbc-pypi-{n}/packages/packages/ab/cd/p{n}-1.0.0-py3-none-any.whl"
                ),
                format!(
                    "/artifactory/api/pypi/xbc-pypi-{n}/packages/packages/ab/cd/q{n}-1.0.0-py3-none-any.whl"
                ),
            ),
            (
                "maven",
                format!("org/x{n}/p/1.0.0/p-1.0.0.jar"),
                format!("/artifactory/xbc-maven-{n}/org/x{n}/p/1.0.0/p-1.0.0.jar"),
                format!("/artifactory/xbc-maven-{n}/org/x{n}/p/1.0.0/p-1.0.0.pom"),
            ),
        ];
        for (format, stored, blocked_uri, other_uri) in cases {
            let key = format!("xbc-{format}-{n}");
            let ids = seed_blocked(&db, &key, format, &stored).await;
            let (status, body) = get_through_router(&db, &blocked_uri).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{format}: {body}");
            assert!(
                body.contains(&refusal_text(&stored, &key)),
                "{format}: {body}"
            );
            let (status, body) = get_through_router(&db, &other_uri).await;
            assert_ne!(status, StatusCode::FORBIDDEN, "{format}: {body}");
            unseed(&db, ids).await;
        }
    }

    #[tokio::test]
    async fn blocked_path_follows_the_violation_state() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let n = uuid::Uuid::new_v4().simple().to_string();
        let key = format!("xbl-{n}");
        let path = format!("p{n}/-/p{n}-1.0.0.tgz");
        let ids = seed_blocked(&db, &key, "npm", &path).await;
        let wid = ids.2;
        let file = format!("p{n}-1.0.0.tgz");
        arsenal_store::query(
            "UPDATE compat_xr_violations SET is_blocking = false WHERE watch_id = $1",
        )
        .bind(wid)
        .execute(&db)
        .await
        .unwrap();
        // A non-blocking violation: served.
        assert_eq!(blocked_path(&db, &key, &path, "").await.unwrap(), None);
        arsenal_store::query(
            "UPDATE compat_xr_violations SET is_blocking = true WHERE watch_id = $1",
        )
        .bind(wid)
        .execute(&db)
        .await
        .unwrap();
        // Blocked by exact path, by file name, and through the cache key.
        let want = Some(path.clone());
        assert_eq!(blocked_path(&db, &key, &path, "").await.unwrap(), want);
        assert_eq!(blocked_path(&db, &key, "x", &file).await.unwrap(), want);
        let cache = format!("{key}-cache");
        assert_eq!(blocked_path(&db, &cache, &path, "").await.unwrap(), want);
        // Another file of the repository is not blocked (per artifact).
        assert_eq!(
            blocked_path(&db, &key, "q/-/q-1.tgz", "q-1.tgz")
                .await
                .unwrap(),
            None
        );
        // A live ignore rule lifts the block; once it expires or is deleted
        // the read is refused again, before any re-evaluation.
        let rule: uuid::Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_xr_ignore_rules (author, notes, filters) \
             VALUES ('admin', 'n', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        arsenal_store::query(
            "UPDATE compat_xr_violations SET ignore_rule_id = $2 WHERE watch_id = $1",
        )
        .bind(wid)
        .bind(rule)
        .execute(&db)
        .await
        .unwrap();
        assert_eq!(blocked_path(&db, &key, &path, "").await.unwrap(), None);
        for lapse in [
            "UPDATE compat_xr_ignore_rules SET expires_at = now() - interval '1 minute' WHERE id = $1",
            "UPDATE compat_xr_ignore_rules SET expires_at = NULL, deleted_at = now() WHERE id = $1",
        ] {
            arsenal_store::query(lapse).bind(rule).execute(&db).await.unwrap();
            assert_eq!(blocked_path(&db, &key, &path, "").await.unwrap(), want);
        }
        arsenal_store::query("DELETE FROM compat_xr_ignore_rules WHERE id = $1")
            .bind(rule)
            .execute(&db)
            .await
            .unwrap();
        // A read through a virtual that has the repository as a member.
        let virt = format!("{key}-virtual");
        let vid: uuid::Uuid = arsenal_store::query_scalar(
            "INSERT INTO repositories (key, name, format, repo_type, storage_backend, storage_path, \
             is_public) VALUES ($1, $1, 'npm', 'virtual', 'filesystem', '/tmp/none', true) \
             RETURNING id",
        )
        .bind(&virt)
        .fetch_one(&db)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO virtual_repo_members (virtual_repo_id, member_repo_id, priority) \
             VALUES ($1, $2, 1)",
        )
        .bind(vid)
        .bind(ids.0)
        .execute(&db)
        .await
        .unwrap();
        assert_eq!(blocked_path(&db, &virt, &path, "").await.unwrap(), want);
        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(vid)
            .execute(&db)
            .await
            .unwrap();
        // An inactive watch does not block.
        arsenal_store::query("UPDATE compat_xr_watches SET active = false WHERE id = $1")
            .bind(wid)
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(blocked_path(&db, &key, &path, "").await.unwrap(), None);
        // Deleting the watch removes the violation.
        arsenal_store::query("UPDATE compat_xr_watches SET active = true WHERE id = $1")
            .bind(wid)
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(blocked_path(&db, &key, &path, "").await.unwrap(), want);
        arsenal_store::query("DELETE FROM compat_xr_watches WHERE id = $1")
            .bind(wid)
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(blocked_path(&db, &key, &path, "").await.unwrap(), None);
        unseed(&db, ids).await;
    }
}
