//! Repository layouts known to the compat layer (H6, plan F0.2).
//!
//! The built-in layouts of the original (JVM-002, LANG-003). There is no
//! `gradle-default`: the original refuses it, Gradle repositories use
//! `maven-2-default`. `ansible-default`, `nix-default` and
//! `terraform-provider-default` are the wave-tools layouts the TF provider
//! names for those package types (REQ-TF-101..104).

/// Every layout a `repoLayoutRef` / `remoteRepoLayoutRef` may name.
pub const LAYOUTS: [&str; 21] = [
    "ansible-default",
    "bower-default",
    "build-default",
    "cargo-default",
    "composer-default",
    "conan-default",
    "go-default",
    "ivy-default",
    "maven-1-default",
    "maven-2-default",
    "nix-default",
    "npm-default",
    "nuget-default",
    "puppet-default",
    "sbt-default",
    "sbt-ivy-default",
    "simple-default",
    "swift-default",
    "terraform-module-default",
    "terraform-provider-default",
    "vcs-default",
];

/// The canonical spelling of a known layout, matched case-insensitively.
pub fn canonical(name: &str) -> Option<&'static str> {
    LAYOUTS
        .iter()
        .find(|l| l.eq_ignore_ascii_case(name))
        .copied()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_layouts_without_gradle_default() {
        assert_eq!(canonical("SBT-Ivy-Default"), Some("sbt-ivy-default"));
        assert_eq!(canonical("maven-1-default"), Some("maven-1-default"));
        assert_eq!(canonical("conan-default"), Some("conan-default"));
        assert_eq!(canonical("gradle-default"), None);
        assert_eq!(canonical("nosuch"), None);
    }

    #[test]
    fn tools_layouts_for_the_tf_provider_package_types() {
        assert_eq!(canonical("ansible-default"), Some("ansible-default"));
        assert_eq!(canonical("nix-default"), Some("nix-default"));
        assert_eq!(
            canonical("terraform-provider-default"),
            Some("terraform-provider-default")
        );
    }
}
