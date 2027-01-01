//! Nexus format names of the fork's repository formats.
//!
//! Nexus names its formats `maven2`, `raw`, `docker`, `apt`, `yum`, `r`, ...
//! where the fork says `maven`, `generic`, `oci`, `debian`, `rpm`, `cran`.
//! Privilege names, permission strings and the repository documents all use
//! the Nexus spelling.

use crate::models::repository::RepositoryFormat;

/// The Nexus format of a native format handler key
/// ([`RepositoryFormat::handler_key`]); a key Nexus has no name for keeps its
/// own.
pub fn from_handler_key(key: &str) -> &str {
    match key {
        "maven" => "maven2",
        "generic" => "raw",
        "oci" | "docker" => "docker",
        "debian" => "apt",
        "rpm" => "yum",
        "cran" => "r",
        "conda_native" => "conda",
        "ansible" => "ansiblegalaxy",
        other => other,
    }
}

/// The Nexus format of a native repository format.
pub fn of(format: &RepositoryFormat) -> &'static str {
    from_handler_key(format.handler_key())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_the_formats_nexus_spells_differently() {
        assert_eq!(of(&RepositoryFormat::Maven), "maven2");
        assert_eq!(of(&RepositoryFormat::Gradle), "maven2");
        assert_eq!(of(&RepositoryFormat::Generic), "raw");
        assert_eq!(of(&RepositoryFormat::Docker), "docker");
        assert_eq!(of(&RepositoryFormat::Podman), "docker");
        assert_eq!(of(&RepositoryFormat::Debian), "apt");
        assert_eq!(of(&RepositoryFormat::Rpm), "yum");
        assert_eq!(of(&RepositoryFormat::Cran), "r");
        assert_eq!(of(&RepositoryFormat::CondaNative), "conda");
    }

    #[test]
    fn keeps_shared_names() {
        assert_eq!(of(&RepositoryFormat::Npm), "npm");
        assert_eq!(of(&RepositoryFormat::Pypi), "pypi");
        assert_eq!(of(&RepositoryFormat::Nuget), "nuget");
        assert_eq!(of(&RepositoryFormat::Helm), "helm");
        assert_eq!(of(&RepositoryFormat::Cargo), "cargo");
        assert_eq!(from_handler_key("go"), "go");
    }
}
