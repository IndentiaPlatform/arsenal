//! Nexus repository formats and types ↔ the fork's `RepositoryFormat` /
//! `RepositoryType`.
//!
//! Nexus says `hosted|proxy|group` where the fork says
//! `local|remote|virtual`, and spells several formats differently (see
//! [`crate::compat::nexus::format`] for the native → Nexus direction).

use crate::models::repository::{RepositoryFormat, RepositoryType};

/// A Nexus repository type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NexusType {
    Hosted,
    Proxy,
    Group,
}

impl NexusType {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "hosted" => Some(Self::Hosted),
            "proxy" => Some(Self::Proxy),
            "group" => Some(Self::Group),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hosted => "hosted",
            Self::Proxy => "proxy",
            Self::Group => "group",
        }
    }

    /// The native `repo_type` the create request carries.
    pub fn native(self) -> &'static str {
        match self {
            Self::Hosted => "local",
            Self::Proxy => "remote",
            Self::Group => "virtual",
        }
    }

    /// The Nexus type of a native repository type (staging is hosted).
    pub fn of(t: &RepositoryType) -> Self {
        match t {
            RepositoryType::Remote => Self::Proxy,
            RepositoryType::Virtual => Self::Group,
            RepositoryType::Local | RepositoryType::Staging => Self::Hosted,
        }
    }
}

const ALL: &[NexusType] = &[NexusType::Hosted, NexusType::Proxy, NexusType::Group];
const PROXY_ONLY: &[NexusType] = &[NexusType::Proxy];
const HOSTED_ONLY: &[NexusType] = &[NexusType::Hosted];
const HOSTED_PROXY: &[NexusType] = &[NexusType::Hosted, NexusType::Proxy];

/// One Nexus format: its native format key and the types Nexus offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NexusFormat {
    pub name: &'static str,
    pub native: &'static str,
    pub types: &'static [NexusType],
}

macro_rules! fmt {
    ($name:literal, $native:literal, $types:expr) => {
        NexusFormat {
            name: $name,
            native: $native,
            types: $types,
        }
    };
}

/// Every Nexus format the REST API creates repositories for.
pub const FORMATS: &[NexusFormat] = &[
    fmt!("alpine", "alpine", ALL),
    fmt!("ansiblegalaxy", "ansible", ALL),
    fmt!("apt", "debian", HOSTED_PROXY),
    fmt!("cargo", "cargo", ALL),
    fmt!("cocoapods", "cocoapods", PROXY_ONLY),
    fmt!("composer", "composer", ALL),
    fmt!("conan", "conan", ALL),
    fmt!("conda", "conda_native", ALL),
    fmt!("docker", "docker", ALL),
    fmt!("gitlfs", "gitlfs", HOSTED_ONLY),
    fmt!("go", "go", ALL),
    fmt!("helm", "helm", ALL),
    fmt!("huggingface", "huggingface", PROXY_ONLY),
    fmt!("maven2", "maven", ALL),
    fmt!("npm", "npm", ALL),
    fmt!("nuget", "nuget", ALL),
    fmt!("oci", "docker", ALL),
    fmt!("p2", "p2", PROXY_ONLY),
    fmt!("pub", "pub", ALL),
    fmt!("pypi", "pypi", ALL),
    fmt!("r", "cran", ALL),
    fmt!("raw", "generic", ALL),
    fmt!("rubygems", "rubygems", ALL),
    fmt!("swift", "swift", ALL),
    fmt!("terraform", "terraform", ALL),
    fmt!("yum", "rpm", ALL),
];

/// The format named `name` in a REST path (`/v1/repositories/{format}/...`).
/// Nexus calls maven `maven` in the path and `maven2` in documents.
pub fn by_path(name: &str) -> Option<&'static NexusFormat> {
    let name = if name == "maven" { "maven2" } else { name };
    FORMATS.iter().find(|f| f.name == name)
}

/// The format named `name` in a document (`"format": "maven2"`).
pub fn by_name(name: &str) -> Option<&'static NexusFormat> {
    FORMATS.iter().find(|f| f.name == name)
}

/// The Nexus format of a native repository without a side row.
pub fn of_native(format: &RepositoryFormat) -> &'static str {
    crate::compat::nexus::format::of(format)
}

/// True when Nexus offers `t` for `format`.
pub fn supports(format: &NexusFormat, t: NexusType) -> bool {
    format.types.contains(&t)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_round_trip() {
        for t in ALL {
            assert_eq!(NexusType::parse(t.as_str()), Some(*t));
        }
        assert_eq!(NexusType::parse("local"), None);
        assert_eq!(NexusType::of(&RepositoryType::Local), NexusType::Hosted);
        assert_eq!(NexusType::of(&RepositoryType::Remote), NexusType::Proxy);
        assert_eq!(NexusType::of(&RepositoryType::Virtual), NexusType::Group);
        assert_eq!(NexusType::of(&RepositoryType::Staging), NexusType::Hosted);
        assert_eq!(NexusType::Proxy.native(), "remote");
    }

    #[test]
    fn path_names_and_native_keys() {
        assert_eq!(by_path("maven").unwrap().name, "maven2");
        assert_eq!(by_path("maven2").unwrap().native, "maven");
        assert_eq!(by_path("raw").unwrap().native, "generic");
        assert_eq!(by_path("yum").unwrap().native, "rpm");
        assert_eq!(by_path("r").unwrap().native, "cran");
        assert!(by_path("generic").is_none());
        assert!(by_name("maven").is_none());
    }

    #[test]
    fn native_keys_map_back_to_the_format() {
        for f in FORMATS.iter().filter(|f| f.name != "oci") {
            assert_eq!(
                crate::compat::nexus::format::from_handler_key(f.native),
                f.name,
                "{}",
                f.native
            );
        }
    }

    #[test]
    fn per_format_types() {
        let p2 = by_path("p2").unwrap();
        assert!(supports(p2, NexusType::Proxy));
        assert!(!supports(p2, NexusType::Hosted));
        let lfs = by_path("gitlfs").unwrap();
        assert!(supports(lfs, NexusType::Hosted));
        assert!(!supports(lfs, NexusType::Group));
        assert!(supports(by_path("raw").unwrap(), NexusType::Group));
    }

    #[test]
    fn plan_mapping_table() {
        let table = [
            ("apt", "debian"),
            ("maven2", "maven"),
            ("raw", "generic"),
            ("docker", "docker"),
            ("oci", "docker"),
            ("alpine", "alpine"),
            ("ansiblegalaxy", "ansible"),
            ("cargo", "cargo"),
            ("cocoapods", "cocoapods"),
            ("composer", "composer"),
            ("conan", "conan"),
            ("conda", "conda_native"),
            ("gitlfs", "gitlfs"),
            ("go", "go"),
            ("helm", "helm"),
            ("huggingface", "huggingface"),
            ("npm", "npm"),
            ("nuget", "nuget"),
            ("p2", "p2"),
            ("pypi", "pypi"),
            ("pub", "pub"),
            ("r", "cran"),
            ("rubygems", "rubygems"),
            ("swift", "swift"),
            ("terraform", "terraform"),
            ("yum", "rpm"),
        ];
        assert_eq!(FORMATS.len(), table.len());
        for (nexus, native) in table {
            let f = by_name(nexus).unwrap_or_else(|| panic!("{nexus}"));
            assert_eq!(f.native, native, "{nexus}");
            // the native key parses as a native format
            assert!(
                RepositoryFormat::ALL.iter().any(|f| f.as_key() == native),
                "{native}"
            );
        }
        for name in ["cocoapods", "huggingface", "p2"] {
            assert_eq!(by_name(name).unwrap().types, PROXY_ONLY, "{name}");
        }
        assert_eq!(by_name("gitlfs").unwrap().types, HOSTED_ONLY);
    }

    #[test]
    fn native_variants_reach_a_nexus_format() {
        use RepositoryFormat as F;
        for (native, nexus) in [
            (F::Podman, "docker"),
            (F::Oras, "docker"),
            (F::HelmOci, "docker"),
            (F::Poetry, "pypi"),
            (F::Yarn, "npm"),
            (F::Pnpm, "npm"),
            (F::Gradle, "maven2"),
            (F::Opentofu, "terraform"),
            (F::Chocolatey, "nuget"),
            (F::Ansible, "ansiblegalaxy"),
        ] {
            assert_eq!(of_native(&native), nexus, "{native:?}");
            assert!(by_name(nexus).is_some());
        }
    }

    #[test]
    fn native_formats_map_back() {
        assert_eq!(of_native(&RepositoryFormat::Generic), "raw");
        assert_eq!(of_native(&RepositoryFormat::Maven), "maven2");
    }
}
