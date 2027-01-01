//! Repository-creation side effects (plan F0.8, hook H8).
//!
//! A new local (or federated) repository of some package types starts with
//! files Artifactory puts there on creation:
//!
//! - gems: a `rubygems-update` gem under `gems/` (LANG-017); the gems
//!   indexer builds the specs and compact indexes from it;
//! - CocoaPods: the CDN descriptor `CocoaPods-version.yml` (LANG-029);
//! - Bazel modules: `bazel_registry.json` (LANG-035);
//! - (Nix is the exception: its `nix-cache-info` is create-only, OS-032, so
//!   a new repository starts without one; the first read materialises
//!   [`nix_cache_info`], and a `PUT` before that stores the client's.)
//!
//! The descriptors are generated files ([`index::props::GENERATED`]); the
//! gem is a plain artifact, so deploying it schedules indexing. The client
//! API serves the descriptors from storage through [`stored_path`], which
//! also lets remotes and virtuals answer them through the content path.
//!
//! [`index::props::GENERATED`]: super::index::props::GENERATED

use bytes::Bytes;

use crate::api::SharedState;

use super::{hooks, index::store};

/// The bundled seed gem: `rubygems-update` `0.0.1`, a placeholder with one
/// comment file. Its version is below every real RubyGems release, so
/// `gem update --system` against the repository never installs it.
pub const SEED_GEM: &[u8] = include_bytes!("assets/rubygems-update-0.0.1.gem");

/// Where the seed gem is stored.
pub const SEED_GEM_PATH: &str = "gems/rubygems-update-0.0.1.gem";

/// One file a new repository starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seed {
    pub path: &'static str,
    pub data: Bytes,
    pub content_type: &'static str,
    /// Generated metadata (rewritten by the indexer, never indexed itself)
    /// rather than a package.
    pub generated: bool,
}

const COCOAPODS_VERSION: &str = "---\nmin: 1.0.0\nlast: 1.16.2\nprefix_lengths:\n- 1\n- 1\n- 1\n";
const BAZEL_REGISTRY: &str = "{\n  \"mirrors\": []\n}\n";
const NIX_CACHE_INFO: &str = "StoreDir: /nix/store\nWantMassQuery: 1\nPriority: 40\n";

/// `(client-API segment, path after the key, stored path, content)` of each
/// static descriptor.
const DESCRIPTORS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "pods",
        "CocoaPods-version.yml",
        ".pod/cdn/CocoaPods-version.yml",
        COCOAPODS_VERSION,
        "application/x-yaml",
    ),
    (
        "bazelmodules",
        "bazel_registry.json",
        "bazel_registry.json",
        BAZEL_REGISTRY,
        "application/json",
    ),
    (
        "nix",
        "nix-cache-info",
        "nix-cache-info",
        NIX_CACHE_INFO,
        "text/x-nix-cache-info",
    ),
];

/// The client-API segment of a package type.
fn segment_of(package_type: &str) -> Option<&'static str> {
    match package_type {
        "cocoapods" => Some("pods"),
        "bazelmodules" => Some("bazelmodules"),
        "nix" => Some("nix"),
        _ => None,
    }
}

/// The files a new repository of `rclass` / `package_type` starts with.
/// Only repositories with storage of their own (local, federated) get any.
pub fn seeds(rclass: &str, package_type: &str) -> Vec<Seed> {
    if !matches!(rclass, "local" | "federated") {
        return vec![];
    }
    if package_type == "nix" {
        return vec![];
    }
    if package_type == "gems" {
        return vec![Seed {
            path: SEED_GEM_PATH,
            data: Bytes::from_static(SEED_GEM),
            content_type: "application/octet-stream",
            generated: false,
        }];
    }
    let Some(segment) = segment_of(package_type) else {
        return vec![];
    };
    DESCRIPTORS
        .iter()
        .filter(|(s, ..)| *s == segment)
        .map(|(_, _, stored, body, ct)| Seed {
            path: stored,
            data: Bytes::from_static(body.as_bytes()),
            content_type: ct,
            generated: true,
        })
        .collect()
}

/// The default `nix-cache-info` (OS-021), materialised on the first read
/// of a Nix repository that has none (OS-032).
pub fn nix_cache_info() -> Seed {
    Seed {
        path: "nix-cache-info",
        data: Bytes::from_static(NIX_CACHE_INFO.as_bytes()),
        content_type: "text/x-nix-cache-info",
        generated: true,
    }
}

/// The stored path a client-API read of `<segment>/<key>/<rest>` is served
/// from, when it names a static descriptor.
pub fn stored_path(segment: &str, rest: &str) -> Option<&'static str> {
    DESCRIPTORS
        .iter()
        .find(|(s, r, ..)| *s == segment && *r == rest)
        .map(|(_, _, stored, ..)| *stored)
}

/// Exact client-API routes for descriptors of segments the client API does
/// not map (none left: Nix mounts its whole segment).
pub const EXTRA_ROUTES: &[&str] = &[];

/// H8: write the seed files of a freshly created repository. Failures are
/// logged, never fatal: the repository exists either way, and a reindex
/// rebuilds generated files.
pub async fn on_created(state: &SharedState, key: &str, rclass: &str, package_type: &str) {
    // A lookup before the create may have cached "no such repository".
    hooks::invalidate(key).await;
    if package_type.eq_ignore_ascii_case("nuget") {
        super::lang::nuget::on_created(state, key).await;
    }
    if package_type.eq_ignore_ascii_case("composer") {
        super::lang::composer::on_created(state, key).await;
    }
    for seed in seeds(rclass, &package_type.to_ascii_lowercase()) {
        let written = if seed.generated {
            store::write(state, key, seed.path, seed.data, seed.content_type).await
        } else {
            store::put(state, key, seed.path, seed.data, seed.content_type)
                .await
                .map(|_| ())
        };
        match written {
            Ok(()) if !seed.generated => hooks::after_deploy(state, key, seed.path),
            Ok(()) => {}
            Err(e) => {
                tracing::warn!(error = %e, key, path = seed.path, "Could not seed a new repository")
            }
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::rubygems::RubygemsHandler;

    #[test]
    fn the_seed_gem_is_a_valid_rubygems_update_gem() {
        let spec = RubygemsHandler::extract_gemspec(&Bytes::from_static(SEED_GEM)).unwrap();
        assert_eq!(spec.name, "rubygems-update");
        assert_eq!(spec.version, "0.0.1");
        assert!(spec.platform.is_none() || spec.platform.as_deref() == Some("ruby"));
        assert!(SEED_GEM_PATH.ends_with(&format!("{}-{}.gem", spec.name, spec.version)));
    }

    #[test]
    fn gems_locals_get_the_seed_gem() {
        for rclass in ["local", "federated"] {
            let s = seeds(rclass, "gems");
            assert_eq!(s.len(), 1);
            assert_eq!(s[0].path, SEED_GEM_PATH);
            assert!(!s[0].generated);
        }
    }

    #[test]
    fn descriptors_per_package_type() {
        let one = |pkg: &str| {
            let s = seeds("local", pkg);
            assert_eq!(s.len(), 1, "{pkg}");
            assert!(s[0].generated);
            (s[0].path, String::from_utf8(s[0].data.to_vec()).unwrap())
        };
        let (p, body) = one("cocoapods");
        assert_eq!(p, ".pod/cdn/CocoaPods-version.yml");
        for k in ["min:", "last:", "prefix_lengths:"] {
            assert!(body.contains(k), "{k}");
        }
        let (p, body) = one("bazelmodules");
        assert_eq!(p, "bazel_registry.json");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(v["mirrors"].is_array());
        assert!(
            seeds("local", "nix").is_empty(),
            "nix-cache-info is create-only"
        );
        let nix = nix_cache_info();
        assert_eq!(nix.path, "nix-cache-info");
        assert_eq!(stored_path("nix", "nix-cache-info"), Some(nix.path));
        let body = String::from_utf8(nix.data.to_vec()).unwrap();
        for l in ["StoreDir: /nix/store", "WantMassQuery: 1", "Priority: 40"] {
            assert!(body.lines().any(|x| x == l), "{l}");
        }
    }

    #[test]
    fn nothing_for_other_types_or_classes() {
        assert!(seeds("local", "generic").is_empty());
        assert!(seeds("local", "maven").is_empty());
        for rclass in ["remote", "virtual"] {
            for pkg in ["gems", "cocoapods", "bazelmodules", "nix"] {
                assert!(seeds(rclass, pkg).is_empty(), "{rclass} {pkg}");
            }
        }
    }

    #[test]
    fn client_reads_of_descriptors_map_to_storage() {
        assert_eq!(
            stored_path("pods", "CocoaPods-version.yml"),
            Some(".pod/cdn/CocoaPods-version.yml")
        );
        assert_eq!(
            stored_path("bazelmodules", "bazel_registry.json"),
            Some("bazel_registry.json")
        );
        assert_eq!(stored_path("nix", "nix-cache-info"), Some("nix-cache-info"));
        assert_eq!(stored_path("pods", "all_pods.txt"), None);
        assert_eq!(stored_path("nix", "bazel_registry.json"), None);
        assert_eq!(stored_path("gems", "versions"), None);
    }

    #[test]
    fn extra_routes_cover_unmapped_descriptor_segments() {
        for (segment, rest, ..) in DESCRIPTORS {
            let mapped = super::super::api::target(segment).is_some()
                || super::super::api::COMPAT_SEGMENTS.contains(segment);
            let routed = EXTRA_ROUTES
                .iter()
                .any(|r| *r == format!("/artifactory/api/{segment}/{{key}}/{rest}"));
            assert!(mapped || routed, "{segment}/{rest} is unreachable");
        }
    }
}
