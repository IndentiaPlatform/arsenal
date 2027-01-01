//! System repositories the original always has and this wave owns (task
//! 4.11): `jfrog-support-bundle`, the local repository (package type
//! `support`) support bundles are stored in (REQ-JF-CLI-LATER-036). Its key is
//! also one of the reserved keys of [`super::repo_rules::RESERVED_KEYS`]
//! (REQ-LATER-MISC-005), so a client can never create it itself.
//!
//! [`ensure`] runs once at startup (one line in `main.rs`, before serving),
//! through the lifecycle wave's idempotent [`ensure_system_repo`]. After the
//! core merge this list moves into core's `system_repos.rs` (R.1).

use crate::api::SharedState;
use crate::compat::lifecycle::repo::{ensure_system_repo, SystemRepo};

/// Key of the support-bundle repository.
pub const SUPPORT_BUNDLE_REPO: &str = "jfrog-support-bundle";

/// Package type of the support-bundle repository (registered in
/// `compat/formats/types.rs::extra_package_types`, hook H23).
pub const SUPPORT_PACKAGE_TYPE: &str = "support";

/// The system repositories of this wave.
pub fn specs() -> Vec<SystemRepo> {
    vec![SystemRepo {
        key: SUPPORT_BUNDLE_REPO.to_string(),
        package_type: SUPPORT_PACKAGE_TYPE,
        project: None,
        description: "Support bundles repository",
    }]
}

/// Create every missing system repository. A failure is logged, never fatal:
/// the instance still serves everything else.
pub async fn ensure(state: &SharedState) {
    for spec in specs() {
        if let Err(e) = ensure_system_repo(state, &spec).await {
            tracing::warn!(repo = %spec.key, error = %e, "could not create system repository");
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::repo_rules::{reserved, RESERVED_KEYS};
    use crate::compat::repos::model::PackageType;
    use crate::models::repository::RepositoryFormat;

    #[test]
    fn support_bundle_repo_is_a_reserved_generic_support_repo() {
        let specs = specs();
        assert_eq!(specs.len(), 1);
        let spec = &specs[0];
        assert_eq!(spec.key, "jfrog-support-bundle");
        assert!(spec.project.is_none());
        assert!(spec.compat_config().is_empty());
        assert!(RESERVED_KEYS.contains(&spec.key.as_str()));
        assert!(reserved(&spec.key).is_some());
        let pkg = PackageType::parse(spec.package_type).expect("support is a known package type");
        assert_eq!(pkg.name, "support");
        assert_eq!(pkg.display, "Support");
        assert_eq!(pkg.format, RepositoryFormat::Generic);
    }

    #[tokio::test]
    async fn ensure_creates_the_repo_once() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let spec = &specs()[0];
        let first = crate::compat::lifecycle::repo::ensure_with(&db, "filesystem", "/tmp/x", spec)
            .await
            .unwrap();
        let again = crate::compat::lifecycle::repo::ensure_with(&db, "filesystem", "/tmp/x", spec)
            .await
            .unwrap();
        assert_eq!(first.id, again.id);
        assert_eq!(first.key, SUPPORT_BUNDLE_REPO);
        let pkg: String = arsenal_store::query_scalar(
            "SELECT package_type FROM compat_repo_config WHERE repository_id = $1",
        )
        .bind(first.id)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(pkg, SUPPORT_PACKAGE_TYPE);
    }
}
