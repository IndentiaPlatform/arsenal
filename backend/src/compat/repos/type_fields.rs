//! Per-package-type repository fields the jfrog/artifactory Terraform provider
//! sends (REQ-TF-101..103), stored when given and read back unchanged so a
//! second plan is a no-op. Like `model::OPTIONAL_FIELDS` they have no default:
//! absent until supplied. Only the configuration round-trips; no behaviour of
//! the fork reads them (cargo keeps its native index, remotes their native
//! upstream handling).
//!
//! Field names are the provider's JSON tags (tf wave, PLAN-tools 3.1).

/// Storable per-type fields without a default. Keys a generic repository
/// already defaults are not here (cargo/NuGet/Conan and the debian index
/// keys: `config_extra`), except the two the per-type notes name,
/// since a default makes a key storable.
pub const TYPE_FIELDS: [&str; 21] = [
    // bower / composer / cocoapods / go / vcs remotes
    "bowerRegistryUrl",
    "composerRegistryUrl",
    "podsSpecsRepoUrl",
    "vcsGitProvider",
    "vcsGitDownloadUrl",
    // cargo
    "gitRegistryUrl",
    // helm
    "chartsBaseUrl",
    // debian / rpm
    "debianDefaultArchitectures",
    // debian remotes (core defaults it for locals and virtuals only)
    "optionalIndexCompressionFormats",
    "yumGroupFileNames",
    "primaryKeyPairRef",
    "secondaryKeyPairRef",
    // hex remotes (REQ-TF-105): the registry's public key; the key pair
    // reference travels as `primaryKeyPairRef`
    "hexPublicKey",
    // nuget
    "feedContextPath",
    "downloadContextPath",
    "v3FeedUrl",
    "symbolServerUrl",
    // conan
    // terraform remotes
    "terraformRegistryUrl",
    "terraformProvidersUrl",
    // remotes in general
    // (generic remotes default it, `formats::types`; other remotes store it here)
    "retrieveSha256FromServer",
    "mismatchingMimeTypesOverrideList",
];

/// Whether `field` is one of [`TYPE_FIELDS`].
pub fn is_type_field(field: &str) -> bool {
    TYPE_FIELDS.contains(&field)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::repos::model::{self, PackageType, RClass, CORE_FIELDS};
    use serde_json::{json, Map, Value};

    #[test]
    fn type_fields_are_neither_core_nor_defaulted() {
        for f in TYPE_FIELDS {
            assert!(!CORE_FIELDS.contains(&f), "{f}");
            for rclass in [RClass::Local, RClass::Remote, RClass::Virtual] {
                // wave core defaults it on locals and virtuals of every type
                // (`config_extra`); a debian remote only stores it from here
                if f == "optionalIndexCompressionFormats" && rclass != RClass::Remote {
                    continue;
                }
                // generic remotes default it (`formats::types`)
                if f == "retrieveSha256FromServer" && rclass == RClass::Remote {
                    continue;
                }
                let pkg = PackageType::parse("generic").unwrap();
                assert!(!model::defaults(rclass, &pkg).contains_key(f), "{f}");
            }
        }
        assert!(is_type_field("vcsGitProvider"));
        assert!(!is_type_field("nosuchField"));
    }

    #[test]
    fn provider_type_fields_round_trip() {
        let body: Map<String, Value> = json!({
            "cargoInternalIndex": true,
            "vcsGitProvider": "GITHUB",
            "optionalIndexCompressionFormats": ["bz2", "lzma"],
            "nosuchField": 1,
        })
        .as_object()
        .unwrap()
        .clone();
        let mut stored = Map::new();
        let pkg = PackageType::parse("cargo").unwrap();
        model::apply_fields(&mut stored, &body, RClass::Remote, &pkg).unwrap();
        assert_eq!(stored["cargoInternalIndex"], json!(true));
        assert_eq!(stored["vcsGitProvider"], json!("GITHUB"));
        assert_eq!(
            stored["optionalIndexCompressionFormats"],
            json!(["bz2", "lzma"])
        );
        assert!(!stored.contains_key("nosuchField"));
    }
}
