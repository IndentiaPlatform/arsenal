//! System repositories of the wave (task 0.7): the release bundle
//! repositories `release-bundles-v2` / `<project>-release-bundles-v2`
//! (REQ-LIFECYCLE-022/023) and, through [`ensure_system_repo`], the cleanup
//! reports repository.
//!
//! Each is a native local repository plus a `compat_repo_config` row carrying
//! the Artifactory package type (and `projectKey`), created on first use. The
//! create is idempotent and race-safe: a concurrent create that wins the key
//! is simply re-read.

use arsenal_store::StorePool;
use serde_json::{json, Map};
use uuid::Uuid;

use crate::api::SharedState;
use crate::error::{AppError, Result};
use crate::models::repository::{Repository, RepositoryType, RepositoryVisibility};
use crate::services::repository_service::{CreateRepositoryRequest, RepositoryService};

use crate::compat::repos::model::{PackageType, RClass};
use crate::compat::repos::store;

/// Key of the bundle repository outside projects.
pub const BUNDLE_REPO: &str = "release-bundles-v2";

/// Package type of the bundle repositories.
pub const BUNDLE_PACKAGE_TYPE: &str = "releasebundles";

/// The project a client names, or `None` for "no project": an empty key,
/// or `default`, which `jf rba`/`rbp` send (`?project=default`) for bundles
/// outside projects.
pub fn real_project(project: Option<&str>) -> Option<&str> {
    project.filter(|p| !p.is_empty() && *p != "default")
}

/// The bundle repository key for `project` (REQ-LIFECYCLE-023). An empty
/// project key, or `default`, means "no project".
pub fn bundle_repo_key(project: Option<&str>) -> String {
    match real_project(project) {
        Some(p) => format!("{p}-{BUNDLE_REPO}"),
        None => BUNDLE_REPO.to_string(),
    }
}

/// What a system repository looks like: its key, Artifactory package type
/// and optional project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemRepo {
    pub key: String,
    pub package_type: &'static str,
    pub project: Option<String>,
    pub description: &'static str,
}

impl SystemRepo {
    /// The bundle repository of `project`.
    pub fn bundles(project: Option<&str>) -> Self {
        Self {
            key: bundle_repo_key(project),
            package_type: BUNDLE_PACKAGE_TYPE,
            project: real_project(project).map(str::to_string),
            description: "Release bundles v2 repository",
        }
    }

    /// The compat config stored for the repository: only what differs from
    /// the package type's defaults.
    pub fn compat_config(&self) -> Map<String, serde_json::Value> {
        let mut config = Map::new();
        if let Some(p) = &self.project {
            config.insert("projectKey".into(), json!(p));
        }
        config
    }

    fn package(&self) -> Result<PackageType> {
        PackageType::parse(self.package_type).ok_or_else(|| {
            AppError::Internal(format!("unknown package type {}", self.package_type))
        })
    }
}

/// The native storage path for a new repository, as the native create
/// handler computes it.
pub fn storage_path(backend: &str, base: &str, key: &str) -> String {
    if backend == "filesystem" {
        format!("{base}/{key}")
    } else {
        key.to_string()
    }
}

/// Ensure the bundle repository of `project` exists and return it.
pub async fn ensure_bundle_repo(state: &SharedState, project: Option<&str>) -> Result<Repository> {
    ensure_system_repo(state, &SystemRepo::bundles(project)).await
}

/// Ensure `spec` exists as a native local repository with its compat row.
pub async fn ensure_system_repo(state: &SharedState, spec: &SystemRepo) -> Result<Repository> {
    let path = storage_path(
        &state.config.storage_backend,
        &state.config.storage_path,
        &spec.key,
    );
    ensure_with(&state.db, &state.config.storage_backend, &path, spec).await
}

/// The body of [`ensure_system_repo`], over a bare pool so it is testable.
pub async fn ensure_with(
    db: &StorePool,
    storage_backend: &str,
    storage_path: &str,
    spec: &SystemRepo,
) -> Result<Repository> {
    let pkg = spec.package()?;
    let service = RepositoryService::new(db.clone());
    let repo = match service.get_by_key(&spec.key).await {
        Ok(repo) => return Ok(repo),
        Err(AppError::NotFound(_)) => {
            let project_id = match &spec.project {
                Some(p) => project_id(db, p).await?,
                None => None,
            };
            let created = service
                .create(CreateRepositoryRequest {
                    key: spec.key.clone(),
                    name: spec.key.clone(),
                    description: Some(spec.description.to_string()),
                    format: pkg.format.clone(),
                    repo_type: RepositoryType::Local,
                    storage_backend: storage_backend.to_string(),
                    storage_path: storage_path.to_string(),
                    upstream_url: None,
                    visibility: RepositoryVisibility::Internal,
                    quota_bytes: None,
                    promotion_only: false,
                    versioning_enabled: false,
                    format_key: None,
                    project_id,
                    trusted_gpg_key: None,
                    curation_allow_unverified: None,
                    created_by: None,
                })
                .await;
            match created {
                Ok(repo) => repo,
                // Lost the race to a concurrent first use: re-read.
                Err(AppError::Conflict(_)) => return service.get_by_key(&spec.key).await,
                Err(e) => return Err(e),
            }
        }
        Err(e) => return Err(e),
    };
    store::save(db, repo.id, RClass::Local, &pkg, &spec.compat_config()).await?;
    Ok(repo)
}

/// The native project id of `key`, if that project exists.
async fn project_id(db: &StorePool, key: &str) -> Result<Option<Uuid>> {
    arsenal_store::query_scalar("SELECT id FROM projects WHERE key = $1")
        .bind(key)
        .fetch_optional(db)
        .await
        .map_err(|e| AppError::Database(e.to_string()))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_repo_keys() {
        assert_eq!(bundle_repo_key(None), "release-bundles-v2");
        assert_eq!(bundle_repo_key(Some("")), "release-bundles-v2");
        assert_eq!(bundle_repo_key(Some("abc")), "abc-release-bundles-v2");
        // `jf rba` names the bundles outside projects `?project=default`
        assert_eq!(bundle_repo_key(Some("default")), "release-bundles-v2");
        assert_eq!(SystemRepo::bundles(Some("default")).project, None);
    }

    #[test]
    fn bundle_spec_carries_package_type_and_project() {
        let global = SystemRepo::bundles(None);
        assert_eq!(global.package_type, "releasebundles");
        assert!(global.compat_config().is_empty());
        let project = SystemRepo::bundles(Some("abc"));
        assert_eq!(project.key, "abc-release-bundles-v2");
        assert_eq!(project.compat_config()["projectKey"], "abc");
        assert_eq!(
            project.package().unwrap().format,
            crate::models::repository::RepositoryFormat::Generic
        );
    }

    #[test]
    fn storage_paths_follow_the_native_handler() {
        assert_eq!(storage_path("filesystem", "/data", "k"), "/data/k");
        assert_eq!(storage_path("s3", "/data", "k"), "k");
    }

    #[test]
    fn unknown_package_type_is_an_internal_error() {
        let spec = SystemRepo {
            key: "x".into(),
            package_type: "nope",
            project: None,
            description: "",
        };
        assert!(matches!(spec.package(), Err(AppError::Internal(_))));
    }

    #[tokio::test]
    async fn ensure_is_idempotent_and_writes_the_compat_row() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let suffix = Uuid::new_v4().simple().to_string();
        let project = format!("t{}", &suffix[..8]);
        let spec = SystemRepo::bundles(Some(&project));
        let first = ensure_with(&db, "filesystem", "/tmp/ak-lc-test", &spec)
            .await
            .unwrap();
        let second = ensure_with(&db, "filesystem", "/tmp/ak-lc-test", &spec)
            .await
            .unwrap();
        assert_eq!(first.id, second.id);
        let (pkg, config): (String, serde_json::Value) = arsenal_store::query_as(
            "SELECT package_type, config FROM compat_repo_config WHERE repository_id = $1",
        )
        .bind(first.id)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(pkg, "releasebundles");
        assert_eq!(config["projectKey"], project.as_str());
        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(first.id)
            .execute(&db)
            .await
            .unwrap();
    }
}
