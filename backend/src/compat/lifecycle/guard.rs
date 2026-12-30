//! Content write guard (task 0.8, hook 2 in `compat::content::content`).
//!
//! - A direct `PUT`/`DELETE` into a `releasebundles` repository is refused
//!   with `400` (REQ-LIFECYCLE-022): its files belong to bundle versions.
//! - A `PUT`/`DELETE` of a file a promotion placed (a `compat_lc_promoted_files`
//!   row of a live bundle) is refused with `409` naming the bundle
//!   (REQ-LIFECYCLE-019). A folder delete is refused when it contains one.
//!
//! Reads pass untouched; a write costs one indexed lookup.

use arsenal_store::StorePool;
use axum::{
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};

use super::error::ArtifactoryError;
use super::repo::BUNDLE_PACKAGE_TYPE;
use crate::api::SharedState;

/// What the database says about the write target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Target {
    /// The compat package type of the repository, if it has one.
    pub package_type: Option<String>,
    /// `(name, version)` of a live bundle whose promotion placed the path.
    pub protecting_bundle: Option<(String, String)>,
}

/// Whether `method` writes content and so needs the guard.
pub fn is_write(method: &Method) -> bool {
    matches!(*method, Method::PUT | Method::DELETE)
}

/// The refusal for a write to `repo`/`path`, given what the lookup found.
pub fn decide(
    method: &Method,
    repo: &str,
    path: &str,
    target: &Target,
) -> Option<ArtifactoryError> {
    if !is_write(method) {
        return None;
    }
    if target.package_type.as_deref() == Some(BUNDLE_PACKAGE_TYPE) {
        let verb = if *method == Method::PUT {
            "Deploying"
        } else {
            "Deleting"
        };
        return Some(ArtifactoryError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "{verb} artifacts directly in the release bundles repository '{repo}' is not \
                 allowed; manage release bundle versions through the lifecycle API"
            ),
        ));
    }
    let (name, version) = target.protecting_bundle.as_ref()?;
    Some(ArtifactoryError::new(
        StatusCode::CONFLICT,
        format!(
            "The artifact '{repo}/{path}' was promoted by release bundle '{name}' version \
             '{version}' and cannot be overwritten or deleted"
        ),
    ))
}

/// Strip leading slashes; promoted paths are stored relative to the repo root.
pub fn normalize(path: &str) -> &str {
    path.trim_start_matches('/').trim_end_matches('/')
}

/// Look up the repository's package type and a protecting bundle for `path`
/// (exact match, or anything below it for a folder delete).
pub async fn lookup(
    db: &StorePool,
    repo: &str,
    path: &str,
    folder: bool,
) -> arsenal_store::Result<Target> {
    let path = normalize(path);
    let row: Option<(Option<String>, Option<String>, Option<String>)> = arsenal_store::query_as(
        r#"WITH r AS (SELECT id FROM repositories WHERE key = $1) SELECT (SELECT c.package_type FROM compat_repo_config c WHERE c.repository_id = (SELECT id FROM r)), b.name, b.version FROM (SELECT 1) one LEFT JOIN ( SELECT b.name, b.version FROM compat_lc_promoted_files f JOIN compat_lc_promotions p ON p.id = f.promotion_id JOIN compat_lc_bundles b ON b.id = p.bundle_id AND b.deleted_at IS NULL WHERE f.repository_id = (SELECT id FROM r) AND (f.path = $2 OR ($3 AND left(f.path, length($2) + 1) = $2 || '/')) LIMIT 1 ) b ON true"#,
    )
    .bind(repo)
    .bind(path)
    .bind(folder || path.is_empty())
    .fetch_optional(db)
    .await?;
    Ok(row
        .map(|(package_type, name, version)| Target {
            package_type,
            protecting_bundle: name.zip(version),
        })
        .unwrap_or_default())
}

/// The refusal for a write of `repo`/`path` the lifecycle forbids, if any.
///
/// Shared by every write path into a repository, whichever API it came
/// through: the Artifactory content dispatch (hook 2), the formats client
/// routes and their store helpers, and the Nexus content routes, asset
/// deletes and cleanup runs (merge review finding 5). A `DELETE` covers
/// everything below `path` (a folder delete).
pub async fn refusal(
    db: &StorePool,
    repo: &str,
    path: &str,
    method: &Method,
) -> Option<ArtifactoryError> {
    if !is_write(method) {
        return None;
    }
    let folder = *method == Method::DELETE;
    match lookup(db, repo, path, folder).await {
        Ok(target) => decide(method, repo, normalize(path), &target),
        Err(e) => {
            tracing::warn!(error = %e, repo, path, "lifecycle content guard lookup failed");
            None
        }
    }
}

/// [`refusal`] as one line of text (for helpers that report `String` errors).
pub async fn refusal_text(
    db: &StorePool,
    repo: &str,
    path: &str,
    method: &Method,
) -> Option<String> {
    refusal(db, repo, path, method)
        .await
        .map(|e| e.messages.join("; "))
}

/// Whether deleting the file `repo`/`path` is forbidden (cleanup runs skip it).
pub async fn delete_refused(db: &StorePool, repo: &str, path: &str) -> bool {
    match lookup(db, repo, path, false).await {
        Ok(target) => decide(&Method::DELETE, repo, normalize(path), &target).is_some(),
        Err(e) => {
            // Fail closed for an unattended delete: keep the file.
            tracing::warn!(error = %e, repo, path, "lifecycle guard lookup failed; file kept");
            true
        }
    }
}

/// Hook 2: the refusal for a content write the lifecycle forbids, if any.
pub async fn before_content(
    state: &SharedState,
    repo: &str,
    path: &str,
    method: &Method,
) -> Option<Response> {
    refusal(&state.db, repo, path, method)
        .await
        .map(|e| e.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn bundle_repo() -> Target {
        Target {
            package_type: Some(BUNDLE_PACKAGE_TYPE.into()),
            protecting_bundle: None,
        }
    }

    fn protected() -> Target {
        Target {
            package_type: Some("generic".into()),
            protecting_bundle: Some(("rb".into(), "1".into())),
        }
    }

    #[test]
    fn reads_always_pass() {
        for m in [Method::GET, Method::HEAD, Method::OPTIONS, Method::POST] {
            assert!(decide(&m, "r", "a", &bundle_repo()).is_none());
            assert!(decide(&m, "r", "a", &protected()).is_none());
        }
    }

    #[test]
    fn writes_into_a_bundle_repo_answer_400() {
        for m in [Method::PUT, Method::DELETE] {
            let e = decide(&m, "release-bundles-v2", "n/1/x", &bundle_repo()).unwrap();
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
            assert!(e.messages[0].contains("release-bundles-v2"));
        }
    }

    #[test]
    fn writes_of_a_promoted_file_answer_409_naming_the_bundle() {
        for m in [Method::PUT, Method::DELETE] {
            let e = decide(&m, "prod", "a/b.txt", &protected()).unwrap();
            assert_eq!(e.status, StatusCode::CONFLICT);
            assert!(e.messages[0].contains("'rb'") && e.messages[0].contains("'1'"));
        }
    }

    #[test]
    fn plain_writes_pass() {
        assert!(decide(&Method::PUT, "r", "a", &Target::default()).is_none());
        let generic = Target {
            package_type: Some("generic".into()),
            protecting_bundle: None,
        };
        assert!(decide(&Method::DELETE, "r", "a", &generic).is_none());
    }

    #[test]
    fn normalize_strips_slashes() {
        assert_eq!(normalize("/a/b/"), "a/b");
        assert_eq!(normalize("a"), "a");
    }

    #[tokio::test]
    async fn lookup_finds_package_type_and_live_protecting_bundle() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let suffix = Uuid::new_v4().simple().to_string();
        let project = format!("g{}", &suffix[..8]);
        let spec = super::super::repo::SystemRepo::bundles(Some(&project));
        let repo = super::super::repo::ensure_with(&db, "filesystem", "/tmp/ak-lc-guard", &spec)
            .await
            .unwrap();

        let t = lookup(&db, &repo.key, "n/1/x", false).await.unwrap();
        assert_eq!(t.package_type.as_deref(), Some(BUNDLE_PACKAGE_TYPE));
        assert!(t.protecting_bundle.is_none());

        let bundle: Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_lc_bundles (repository_key, name, version, created_by, created_millis) \
             VALUES ($1, $2, '1', 'admin', 0) RETURNING id",
        )
        .bind(&repo.key)
        .bind(format!("rb-{suffix}"))
        .fetch_one(&db)
        .await
        .unwrap();
        let promotion: Uuid = arsenal_store::query_scalar(
            "INSERT INTO compat_lc_promotions (bundle_id, environment, created_by, created_millis) \
             VALUES ($1, 'PROD', 'admin', 0) RETURNING id",
        )
        .bind(bundle)
        .fetch_one(&db)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO compat_lc_promoted_files (promotion_id, repository_id, repository_key, path, sha256) \
             VALUES ($1, $2, $3, 'a/imm.txt', 'x')",
        )
        .bind(promotion)
        .bind(repo.id)
        .bind(&repo.key)
        .execute(&db)
        .await
        .unwrap();

        let exact = lookup(&db, &repo.key, "/a/imm.txt", false).await.unwrap();
        assert_eq!(
            exact.protecting_bundle,
            Some((format!("rb-{suffix}"), "1".to_string()))
        );
        assert!(lookup(&db, &repo.key, "a", false)
            .await
            .unwrap()
            .protecting_bundle
            .is_none());
        assert!(lookup(&db, &repo.key, "a", true)
            .await
            .unwrap()
            .protecting_bundle
            .is_some());
        assert!(lookup(&db, &repo.key, "a/imm", true)
            .await
            .unwrap()
            .protecting_bundle
            .is_none());

        arsenal_store::query("UPDATE compat_lc_bundles SET deleted_at = now() WHERE id = $1")
            .bind(bundle)
            .execute(&db)
            .await
            .unwrap();
        assert!(lookup(&db, &repo.key, "a/imm.txt", false)
            .await
            .unwrap()
            .protecting_bundle
            .is_none());

        let missing = lookup(&db, &format!("nosuch-{suffix}"), "a", false)
            .await
            .unwrap();
        assert_eq!(missing, Target::default());

        arsenal_store::query("DELETE FROM compat_lc_bundles WHERE id = $1")
            .bind(bundle)
            .execute(&db)
            .await
            .unwrap();
        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(repo.id)
            .execute(&db)
            .await
            .unwrap();
    }
}
