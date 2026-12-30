//! System repositories the original creates by itself (plan 1.6).
//!
//! - `artifactory-build-info`: the local repository build runs are stored in
//!   (`<name>/<number>-<millis>.json`, REQ-AF-BUILDS-004). It is a native
//!   generic local with a compat row of package type `buildinfo`; it answers
//!   `GET api/repositories/artifactory-build-info` but is left out of the plain
//!   repository list, like on the original.
//! - `auto-trashcan`: not a row at all, a pseudo-key the trash view resolves
//!   onto the fork's soft delete (see `storage_ext`).
//!
//! [`ensure`] runs once at startup and is idempotent.

use serde_json::Map;

use crate::api::SharedState;
use crate::error::Result;
use crate::models::repository::{RepositoryFormat, RepositoryType, RepositoryVisibility};
use crate::services::repository_service::CreateRepositoryRequest;

use super::build_runs::DEFAULT_BUILD_REPO;
use super::repos::model::{PackageType, RClass};

/// Key of the trash pseudo-repository.
pub const TRASH_REPO: &str = "auto-trashcan";

/// Wire name of the build-info package type.
pub const BUILDINFO: &str = "buildinfo";

/// Whether `key` is a system repository the plain repository list leaves out.
pub fn is_hidden(key: &str) -> bool {
    key == DEFAULT_BUILD_REPO || key == TRASH_REPO
}

/// Package types only system repositories carry, so a stored compat row
/// still renders them. Creating such a repository through the API is a
/// separate rule (plan 2.2.1).
pub fn package_type(name: &str) -> Option<PackageType> {
    name.eq_ignore_ascii_case(BUILDINFO).then_some(PackageType {
        name: BUILDINFO,
        display: "BuildInfo",
        format: RepositoryFormat::Generic,
    })
}

/// Where the build-info repository's files live: the configured storage
/// backend, under the key (filesystem: a subdirectory of the storage root).
fn storage_path(backend: &str, root: &str, key: &str) -> String {
    if backend == "filesystem" {
        format!("{root}/{key}")
    } else {
        key.to_string()
    }
}

fn build_info_request(backend: &str, root: &str) -> CreateRepositoryRequest {
    CreateRepositoryRequest {
        key: DEFAULT_BUILD_REPO.to_string(),
        name: DEFAULT_BUILD_REPO.to_string(),
        description: Some("Build Info repository".to_string()),
        format: RepositoryFormat::Generic,
        repo_type: RepositoryType::Local,
        storage_backend: backend.to_string(),
        storage_path: storage_path(backend, root, DEFAULT_BUILD_REPO),
        upstream_url: None,
        visibility: RepositoryVisibility::Private,
        quota_bytes: None,
        promotion_only: false,
        versioning_enabled: false,
        format_key: None,
        project_id: None,
        trusted_gpg_key: None,
        curation_allow_unverified: None,
        created_by: None,
    }
}

/// Create the system repositories that are missing. Errors are returned
/// (the caller logs them; the instance still starts).
pub async fn ensure(state: &SharedState) -> Result<()> {
    let service = state.create_repository_service();
    let repo = match service.get_by_key(DEFAULT_BUILD_REPO).await {
        Ok(repo) => repo,
        Err(crate::error::AppError::NotFound(_)) => {
            let req = build_info_request(&state.config.storage_backend, &state.config.storage_path);
            match service.create(req).await {
                Ok(repo) => repo,
                // Another replica created it in between.
                Err(crate::error::AppError::Conflict(_)) => {
                    service.get_by_key(DEFAULT_BUILD_REPO).await?
                }
                Err(e) => return Err(e),
            }
        }
        Err(e) => return Err(e),
    };
    if !super::repos::store::has_row(&state.db, repo.id).await? {
        let pkg = package_type(BUILDINFO).expect("buildinfo is a system package type");
        super::repos::store::save(&state.db, repo.id, RClass::Local, &pkg, &Map::new()).await?;
    }
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_keys_are_the_system_repositories_only() {
        assert!(is_hidden("artifactory-build-info"));
        assert!(is_hidden("auto-trashcan"));
        assert!(!is_hidden("my-build-info"));
        assert!(!is_hidden("Artifactory-Build-Info-x"));
    }

    #[test]
    fn buildinfo_is_a_system_package_type() {
        let p = package_type("BuildInfo").unwrap();
        assert_eq!(p.name, "buildinfo");
        assert_eq!(p.format, RepositoryFormat::Generic);
        assert!(package_type("generic").is_none());
        // The package-type table knows it too (creation rules: pkg_extra).
        assert_eq!(PackageType::parse("buildinfo"), Some(p));
    }

    #[test]
    fn the_build_repo_is_a_private_generic_local_under_the_storage_root() {
        let r = build_info_request("filesystem", "/data");
        assert_eq!(r.key, "artifactory-build-info");
        assert_eq!(r.storage_path, "/data/artifactory-build-info");
        assert_eq!(r.repo_type, RepositoryType::Local);
        assert_eq!(r.visibility, RepositoryVisibility::Private);
        assert_eq!(
            build_info_request("s3", "/data").storage_path,
            "artifactory-build-info"
        );
    }

    #[tokio::test]
    async fn ensure_is_idempotent_and_writes_the_compat_row() {
        use std::sync::Arc;
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let storage: Arc<dyn crate::storage::StorageBackend> = Arc::new(
            crate::storage::filesystem::FilesystemStorage::new("/tmp/test-compat-system-repos"),
        );
        let registry = Arc::new(crate::storage::StorageRegistry::new(
            std::collections::HashMap::new(),
            "filesystem".to_string(),
        ));
        let state: SharedState = Arc::new(crate::api::AppState::new(
            crate::config::Config::test_config(),
            db,
            storage,
            registry,
        ));
        ensure(&state).await.unwrap();
        ensure(&state).await.unwrap();
        let (count, pkg): (i64, String) = arsenal_store::query_as(
            "SELECT count(*), max(c.package_type) FROM repositories r \
             JOIN compat_repo_config c ON c.repository_id = r.id WHERE r.key = $1",
        )
        .bind(DEFAULT_BUILD_REPO)
        .fetch_one(&state.db)
        .await
        .unwrap();
        assert_eq!((count, pkg.as_str()), (1, "buildinfo"));
    }
}
