//! Virtual-level gates of a compat read through a virtual (R22, item 8 of
//! the 2026-11-24b review).
//!
//! A compat read through a virtual may walk the members itself
//! (`read_members`), and each member's native route then enforces the
//! member's curation, never the virtual's. A package the virtual's curation
//! blocks would be fetched upstream through a remote member that has
//! curation off and served. The virtual's curation, and that of every nested
//! virtual the walk goes through, is therefore decided here, before any
//! member is read, with the same package identity the native routes derive.

use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use crate::api::handlers::proxy_helpers::{evaluate_curation, CurationBlock, CurationTarget};
use crate::api::SharedState;

use super::super::auth::CompatAuthState;
use super::super::error::ArtifactoryError;
use super::access::{self, MultiDelete};
use crate::compat::security::path_grants::PathGrant;

/// The package identity (and version, when the native route passes one) a
/// curation rule names for `path` in a repository of `format`. `None`: the
/// path names no package (metadata, sidecars, anything generic), so there
/// is nothing to curate, as on the native routes.
pub fn package_of(format: &str, path: &str) -> Option<(String, Option<String>)> {
    let path = path.trim_start_matches('/');
    match format {
        // `groupId:artifactId` and the version, as `maven::download` derives them.
        "maven" | "gradle" => crate::api::handlers::maven::maven_curation_target(path),
        // The npm tarball seam passes the name only (`npm::serve_tarball`).
        f if crate::compat::npm::is_npm(f) => {
            crate::compat::npm::tarball_coords(path).map(|(name, _)| (name, None))
        }
        // The Artifactory PyPI layout `<name>/<version>/<file>`: the PEP 503
        // name and the version, as the native download seam passes them.
        "pypi" => pypi_file(path),
        _ => None,
    }
}

fn pypi_file(path: &str) -> Option<(String, Option<String>)> {
    let parts: Vec<&str> = path.split('/').collect();
    let [name, version, file] = parts.as_slice() else {
        return None;
    };
    let distribution = [".whl", ".tar.gz", ".zip", ".tar.bz2", ".egg"]
        .iter()
        .any(|ext| file.trim_end_matches(".metadata").ends_with(ext));
    let reserved = matches!(*name, "simple" | "pypi" | ".pypi");
    (distribution && !reserved && !name.is_empty() && !version.is_empty()).then(|| {
        (
            crate::api::handlers::pypi::normalize_pep503(name),
            Some(version.to_string()),
        )
    })
}

/// The first block any of `virtuals` (in order) puts on `package`. A failed
/// configuration read or rule evaluation fails closed, as on the native
/// routes.
async fn first_block(
    state: &SharedState,
    virtuals: &[String],
    package: &str,
    version: Option<&str>,
) -> Option<CurationBlock> {
    let rows: Vec<(Uuid, String, bool, String, String)> = match arsenal_store::query_as(
        "SELECT id, key, curation_enabled, curation_default_action, format::text \
         FROM repositories WHERE key = ANY($1) AND repo_type = 'virtual'",
    )
    .bind(virtuals)
    .fetch_all(&state.db)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(error = %e, package, "virtual curation lookup failed; failing closed");
            return Some(CurationBlock::unavailable(package));
        }
    };
    for key in virtuals {
        let Some((id, key, enabled, default_action, format)) =
            rows.iter().find(|(_, k, ..)| k == key)
        else {
            continue;
        };
        if !*enabled {
            continue;
        }
        let target = CurationTarget {
            id: *id,
            key,
            repo_type: "virtual",
            curation_enabled: true,
            default_action,
            format: Some(format),
        };
        if let Err(block) = evaluate_curation(&state.db, target, package, version).await {
            return Some(block);
        }
    }
    None
}

/// The refusal a read of `path` through virtual `virtuals[0]` (and the
/// nested `virtuals[1..]`) gets from their curation, decided before any
/// member is read. A caller who cannot read the virtual learns nothing
/// about its curation: it gets the read's own "not found".
#[allow(clippy::too_many_arguments)]
pub async fn virtual_gate(
    state: &SharedState,
    auth: &CompatAuthState,
    grant: &PathGrant,
    parts: &Parts,
    virtuals: &[String],
    format: &str,
    path: &str,
) -> Option<Response> {
    let (package, version) = package_of(format, path)?;
    let block = first_block(state, virtuals, &package, version.as_deref()).await?;
    let user = match access::caller(auth, grant, parts).await {
        Ok(user) => user,
        Err(refusal) => return Some(refusal),
    };
    let root = virtuals.first()?;
    let paths = [path.to_string()];
    match access::reach(state, user.as_ref(), grant, root, "read", &paths).await {
        Err(MultiDelete::Hidden) => {
            Some(ArtifactoryError::not_found("Could not find resource").into_response())
        }
        _ => Some(block.into_rest_response()),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maven_files_name_group_artifact_and_version() {
        assert_eq!(
            package_of("maven", "/org/acme/lib/1.0/lib-1.0.jar"),
            Some(("org.acme:lib".to_string(), Some("1.0".to_string())))
        );
        assert_eq!(
            package_of("gradle", "org/acme/lib/1.0/lib-1.0.pom").map(|p| p.0),
            Some("org.acme:lib".to_string())
        );
        assert_eq!(package_of("maven", "org/acme/lib/maven-metadata.xml"), None);
    }

    #[test]
    fn npm_tarballs_name_the_package_without_a_version() {
        assert_eq!(
            package_of("npm", "lodash/-/lodash-4.17.15.tgz"),
            Some(("lodash".to_string(), None))
        );
        assert_eq!(
            package_of("npm", "@types/node/-/@types/node-20.1.0.tgz"),
            Some(("@types/node".to_string(), None))
        );
        assert_eq!(package_of("npm", "lodash"), None);
    }

    #[test]
    fn pypi_distributions_name_the_pep503_project_and_version() {
        assert_eq!(
            package_of("pypi", "PyYAML/6.0/PyYAML-6.0.tar.gz"),
            Some(("pyyaml".to_string(), Some("6.0".to_string())))
        );
        assert_eq!(
            package_of("pypi", "my_pkg/1.0/my_pkg-1.0-py3-none-any.whl.metadata"),
            Some(("my-pkg".to_string(), Some("1.0".to_string())))
        );
        assert_eq!(package_of("pypi", "simple/requests/x.whl"), None);
        assert_eq!(package_of("pypi", "requests/2.0/README.txt"), None);
    }

    #[test]
    fn generic_paths_name_no_package() {
        assert_eq!(package_of("generic", "org/acme/lib/1.0/lib-1.0.jar"), None);
    }
}
