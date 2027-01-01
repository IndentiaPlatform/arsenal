//! Cleanup policy model: the package types a package policy can target
//! (REQ-AF-CLEANUP-009, 018).

use axum::{http::StatusCode, routing::get, Json, Router};

use crate::compat::auth::CompatUser;
use crate::models::repository::RepositoryFormat;

/// `$CU`: the cleanup API root.
pub const CU: &str = "/artifactory/api/cleanup";

/// The package types a package policy accepts, exactly the set
/// `GET $CU/packages/supportedPackages` answers (REQ-AF-CLEANUP-009). RPM is
/// `yum`; `rpm` itself is refused.
pub const SUPPORTED_PACKAGE_TYPES: [&str; 39] = [
    "agentplugins",
    "alpine",
    "ansible",
    "bower",
    "cargo",
    "chef",
    "cocoapods",
    "composer",
    "conan",
    "conda",
    "cran",
    "debian",
    "docker",
    "gems",
    "generic",
    "go",
    "gradle",
    "helm",
    "helmoci",
    "hex",
    "huggingfaceml",
    "machinelearning",
    "maven",
    "nix",
    "npm",
    "nuget",
    "oci",
    "puppet",
    "pypi",
    "sbt",
    "swift",
    "terraform",
    "terraformbackend",
    "vagrant",
    "yum",
    "luarocks",
    "bazelmodules",
    "opkg",
    "skills",
];

/// Package types the original knows but refuses for cleanup policies.
const UNSUPPORTED_PACKAGE_TYPES: [&str; 2] = ["gitlfs", "vcs"];

/// Check one `packageTypes` entry; the error is the `400` message.
pub fn check_package_type(name: &str) -> Result<&'static str, String> {
    if let Some(t) = SUPPORTED_PACKAGE_TYPES.iter().find(|t| **t == name) {
        return Ok(t);
    }
    if UNSUPPORTED_PACKAGE_TYPES.contains(&name) {
        return Err(format!(
            "Package type '{name}' is not configured to be supported"
        ));
    }
    Err(format!("invalid packageType: '{name}'"))
}

/// The fork format whose repositories a supported package type targets, for
/// the repository-type match. `None` when the fork has no such format, so
/// only wildcard repository entries can apply.
pub fn format_of(name: &str) -> Option<RepositoryFormat> {
    use RepositoryFormat as F;
    Some(match name {
        "agentplugins" => F::AgentPlugins,
        "alpine" => F::Alpine,
        "ansible" => F::Ansible,
        "bower" => F::Bower,
        "cargo" => F::Cargo,
        "chef" => F::Chef,
        "cocoapods" => F::Cocoapods,
        "composer" => F::Composer,
        "conan" => F::Conan,
        "conda" => F::CondaNative,
        "cran" => F::Cran,
        "debian" => F::Debian,
        "docker" | "oci" => F::Docker,
        "gems" => F::Rubygems,
        "generic" => F::Generic,
        "go" => F::Go,
        "gradle" => F::Gradle,
        "helm" => F::Helm,
        "helmoci" => F::HelmOci,
        "hex" => F::Hex,
        "huggingfaceml" => F::Huggingface,
        "machinelearning" => F::Mlmodel,
        "maven" => F::Maven,
        "npm" => F::Npm,
        "nuget" => F::Nuget,
        "puppet" => F::Puppet,
        "pypi" => F::Pypi,
        "sbt" => F::Sbt,
        "swift" => F::Swift,
        "terraform" | "terraformbackend" => F::Terraform,
        "vagrant" => F::Vagrant,
        "yum" => F::Rpm,
        "bazelmodules" => F::Bazel,
        "opkg" => F::Opkg,
        _ => return None,
    })
}

/// The package-type routes.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route(
        &format!("{CU}/packages/supportedPackages"),
        get(supported_packages),
    )
}

/// `GET $CU/packages/supportedPackages` (REQ-AF-CLEANUP-018): any
/// authenticated caller; anonymous gets `401`.
async fn supported_packages(_: CompatUser) -> (StatusCode, Json<Vec<&'static str>>) {
    (StatusCode::OK, Json(SUPPORTED_PACKAGE_TYPES.to_vec()))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use crate::compat::auth::CompatPrincipal;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    #[test]
    fn every_documented_type_is_accepted() {
        for t in SUPPORTED_PACKAGE_TYPES {
            assert_eq!(check_package_type(t), Ok(t));
        }
        let mut sorted = SUPPORTED_PACKAGE_TYPES.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), SUPPORTED_PACKAGE_TYPES.len(), "no duplicates");
    }

    #[test]
    fn refused_types_carry_their_message() {
        for t in ["gitlfs", "vcs"] {
            let e = check_package_type(t).unwrap_err();
            assert!(e.contains("not configured to be supported"), "{e}");
        }
        for t in ["rpm", "bogus", "", "Generic"] {
            let e = check_package_type(t).unwrap_err();
            assert!(e.contains("invalid packageType"), "{t}: {e}");
        }
    }

    #[test]
    fn formats_follow_the_fork() {
        assert_eq!(format_of("yum"), Some(RepositoryFormat::Rpm));
        assert_eq!(format_of("oci"), Some(RepositoryFormat::Docker));
        assert_eq!(format_of("gems"), Some(RepositoryFormat::Rubygems));
        assert_eq!(format_of("generic"), Some(RepositoryFormat::Generic));
        for t in ["nix", "luarocks", "skills", "rpm"] {
            assert_eq!(format_of(t), None, "{t}");
        }
        let mapped = SUPPORTED_PACKAGE_TYPES
            .iter()
            .filter(|t| format_of(t).is_some())
            .count();
        assert_eq!(mapped, SUPPORTED_PACKAGE_TYPES.len() - 3);
    }

    async fn call(principal: Option<CompatPrincipal>) -> (StatusCode, Value) {
        let app: Router = routes();
        let mut req = Request::builder()
            .uri(format!("{CU}/packages/supportedPackages"))
            .body(Body::empty())
            .unwrap();
        if let Some(p) = principal {
            req.extensions_mut().insert(p);
        }
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    async fn supported_packages_needs_a_user() {
        let (s, _) = call(None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let user = CompatPrincipal::User(AuthExtension {
            username: "u".into(),
            ..Default::default()
        });
        let (s, b) = call(Some(user)).await;
        assert_eq!(s, StatusCode::OK);
        let list: Vec<&str> = b
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(list, SUPPORTED_PACKAGE_TYPES.to_vec());
    }
}
