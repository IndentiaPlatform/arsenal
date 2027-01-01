//! Package-type registry, class matrix, defaults and validation
//! (H4, H5, H7; plan F0.2).
//!
//! Pure functions except [`check`], which gathers the few facts validation
//! needs from the database (existing key pairs, virtual members) and then
//! calls the pure [`validate`].

use std::collections::HashSet;

use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::model::{PackageType, RClass};
use crate::models::repository::RepositoryFormat;

/// Package types the MVP table lacks: `(wire name, display name, fork
/// format)`. Types without a fork format of their own are served as
/// generic; the compat row keeps the real name (H4).
pub fn extra_package_types() -> impl Iterator<Item = (&'static str, &'static str, RepositoryFormat)>
{
    use RepositoryFormat as F;
    [
        ("ivy", "Ivy", F::Sbt),
        ("hex", "Hex", F::Hex),
        ("bazelmodules", "BazelModules", F::Bazel),
        ("machinelearning", "MachineLearning", F::Mlmodel),
        ("bower", "Bower", F::Bower),
        ("agentplugins", "AgentPlugins", F::AgentPlugins),
        ("luarocks", "LuaRocks", F::Generic),
        ("nix", "Nix", F::Generic),
        ("vcs", "VCS", F::Generic),
        ("skills", "Skills", F::Generic),
        ("agentpackages", "AgentPackages", F::Generic),
        ("nimmodel", "NimModel", F::Generic),
        ("terraformbackend", "TerraformBackend", F::Generic),
        ("support", "Support", F::Generic), // H23 (wave rest): jfrog-support-bundle
        ("buildinfo", "BuildInfo", F::Generic), // H26 (wave rest): <project>-build-info
    ]
    .into_iter()
}

/// The stored name of a package type given under an alias: `yum` is an RPM
/// repository (OS-001), `bazel` a generic one (LANG-003). `name` is lower
/// case.
pub fn canonical_name(name: &str) -> &str {
    match name {
        "yum" => "rpm",
        "bazel" => "generic",
        other => other,
    }
}

/// The fork format a repository of `pkg` in `rclass` is created with.
/// Usually the package type's own format; where the native handler refuses
/// the class (Agent Plugins virtuals, #5289 phase 2) the repository is a
/// fork generic one and the compat row keeps the real type (CLOUD-001).
pub fn native_format(rclass: RClass, pkg: &PackageType) -> RepositoryFormat {
    match (&pkg.format, rclass) {
        (RepositoryFormat::AgentPlugins, RClass::Virtual) => RepositoryFormat::Generic,
        (f, _) => f.clone(),
    }
}

/// Language package types (LANG-001..003).
const LANG_TYPES: [&str; 13] = [
    "go",
    "cargo",
    "nuget",
    "gems",
    "composer",
    "pub",
    "hex",
    "swift",
    "cocoapods",
    "conan",
    "cran",
    "luarocks",
    "bazelmodules",
];

/// Remotes that fetch from a VCS host and carry the `vcs*` keys.
fn has_vcs_keys(pkg: &str) -> bool {
    LANG_TYPES.contains(&pkg) || matches!(pkg, "terraform" | "vcs" | "bower")
}

fn is_maven_family(pkg: &str) -> bool {
    matches!(pkg, "maven" | "gradle" | "ivy" | "sbt")
}

/// Valid `vcsGitProvider` values (LANG-002, CLOUD-033).
pub const VCS_GIT_PROVIDERS: [&str; 8] = [
    "GITHUB",
    "GITHUBENTERPRISE",
    "BITBUCKET",
    "OLDSTASH",
    "STASH",
    "ARTIFACTORY",
    "GITLAB",
    "CUSTOM",
];

/// Valid `optionalIndexCompressionFormats` entries (OS-002).
pub const INDEX_COMPRESSION_FORMATS: [&str; 4] = ["bz2", "xz", "lzma", "zst"];

/// Retrieval cache floor of a Chocolatey community upstream (LANG-015).
pub const CHOCOLATEY_MIN_CACHE_SECS: i64 = 14400;

/// The hex.pm public key a Hex remote verifies registry resources with.
pub const HEX_PM_PUBLIC_KEY: &str = "-----BEGIN PUBLIC KEY-----
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEApqREcFDt5vV21JVe2QNB
Edvzk6w36aNFhlGWN/dLuL7vxwdvdXkmA0ve0f/zd9q63kzt2vYEEXiwVEghNe8n
7f/YCz9d5BC2ZHIgPgbT4/wVIjB5wlBx7oQMmAD6/aRXQ8Hb/TpQjM9Z8Bu8ixNd
1vR+6aaeyq9z9FEYoMPA/Z6s7Ozc2iiw9qUgfXI8FswpZ8CpYYxvjBZ/fYH/1pQu
6vDl6dEZVyoh33CVTCcNcxzcAk1pM/tfIKRx/oU6BwqrNSCNDSU5Ap9Bt94HEXbN
fpe9kAsaa6pM9lF1IhMOB/hl4eFXtZyCtkPCydwX8PZW4OJUo4kc2bCwLb3EOzuR
GQIDAQAB
-----END PUBLIC KEY-----
";

/// Members a virtual of `pkg` takes beyond its own format (H18 in
/// `PackageType::accepts_member`): a P2 virtual aggregates local Maven or
/// Generic repositories, since P2 has no local class (JVM-014).
pub fn extra_member(pkg: &str, member: &RepositoryFormat) -> bool {
    use RepositoryFormat as F;
    pkg == "p2" && matches!(member, F::Maven | F::Gradle | F::Sbt | F::Generic)
}

/// Classes a package type may be created in; `None` means all four.
pub fn allowed_classes(pkg: &str) -> Option<&'static [RClass]> {
    use RClass::*;
    Some(match pkg {
        "opkg" => &[Local, Remote, Federated],
        "vagrant" | "machinelearning" | "skills" => &[Local, Federated],
        "p2" => &[Remote, Virtual],
        "vcs" | "nimmodel" => &[Remote],
        "terraformbackend" => &[Local],
        _ => return None,
    })
}

/// The class-matrix refusal of `pkg` in `rclass` (OS-001, JVM-014,
/// CLOUD-001), if any.
pub fn class_refusal(rclass: RClass, pkg: &PackageType) -> Option<String> {
    let allowed = allowed_classes(pkg.name)?;
    if allowed.contains(&rclass) {
        return None;
    }
    Some(match (pkg.name, rclass) {
        ("terraformbackend", RClass::Federated) => format!(
            "Package type {} is unsupported as federated repository",
            pkg.display
        ),
        _ => format!(
            "Package type {} is unsupported in {} repositories",
            pkg.display,
            rclass.as_str()
        ),
    })
}

/// Overlay the format-specific defaults onto the MVP's `defaults` map (H5).
/// The map is also the whitelist of storable fields, so every key a format
/// stores must appear here.
pub fn overlay_defaults(rclass: RClass, pkg: &PackageType, m: &mut Map<String, Value>) {
    let name = pkg.name;
    let hosted = matches!(rclass, RClass::Local | RClass::Federated);
    let mut put = |k: &str, v: Value| {
        m.insert(k.to_string(), v);
    };
    if is_maven_family(name) {
        put("repoLayoutRef", json!("maven-2-default"));
        if rclass == RClass::Remote {
            // JVM-008: a plain Maven upstream reports handleSnapshots:false.
            put("handleSnapshots", json!(false));
        }
    }
    if LANG_TYPES.contains(&name) {
        put("forceNugetAuthentication", json!(false));
        put("forceConanAuthentication", json!(false));
        put("cargoInternalIndex", json!(true));
        if hosted {
            put("enforceLayout", json!(true));
            put("enableComposerV1Indexing", json!(false));
        }
    }
    if rclass == RClass::Remote && has_vcs_keys(name) {
        put("vcsGitProvider", json!("GITHUB"));
        put("vcsType", json!("GIT"));
        // No `vcsGitDownloadUrl` default: the original omits it until set,
        // and the Terraform provider reads an empty one back as drift
        // against its null (REQ-TF-102). It stays storable as a type field
        // (`repos::type_fields`).
        put("gitRegistryUrl", json!("https://index.crates.io"));
        put("composerRegistryUrl", json!("https://packagist.org"));
        put(
            "podsSpecsRepoUrl",
            json!("https://github.com/CocoaPods/Specs"),
        );
        put("podsCdnUrl", json!(""));
        put("cargoInternalIndex", json!(true));
        put("cargoAnonymousAccess", json!(false));
    }
    match (name, rclass) {
        ("hex", RClass::Remote) => put("hexPublicKey", json!(HEX_PM_PUBLIC_KEY)),
        ("nuget", RClass::Remote) => {
            for k in [
                "downloadContextPath",
                "feedContextPath",
                "v3FeedUrl",
                "symbolServerUrl",
            ] {
                put(k, json!(""));
            }
        }
        ("p2", RClass::Remote | RClass::Virtual) => put("forceP2Authentication", json!(false)),
        ("bower", RClass::Remote) => put("bowerRegistryUrl", json!("https://registry.bower.io")),
        ("bower", RClass::Virtual) => put("externalDependenciesRemoteRepo", json!("")),
        ("terraform", RClass::Remote) => {
            put(
                "terraformRegistryUrl",
                json!("https://registry.terraform.io"),
            );
            put(
                "terraformProvidersUrl",
                json!("https://releases.hashicorp.com"),
            );
        }
        ("helm", RClass::Remote) => put("chartsBaseUrl", json!("")),
        ("huggingfaceml" | "machinelearning", _) => put("mlRepoLayout", json!(true)),
        ("generic", RClass::Remote) => put("retrieveSha256FromServer", json!(false)),
        ("conda", RClass::Virtual) => put("virtualRetrievalCachePeriodSecs", json!(7200)),
        _ => {}
    }
    if name == "debian" {
        if rclass != RClass::Remote {
            put("optionalIndexCompressionFormats", json!([]));
        }
        if hosted {
            put("debianTrivialLayout", json!(false));
            put("ddebSupported", json!(false));
        }
        if rclass == RClass::Virtual {
            put("debianDefaultArchitectures", json!("i386,amd64"));
        }
    }
    if matches!(name, "debian" | "rpm" | "opkg" | "alpine" | "hex" | "conda")
        && rclass != RClass::Remote
    {
        put("primaryKeyPairRef", Value::Null);
        put("secondaryKeyPairRef", Value::Null);
    }
}

/// Facts from outside the request body that validation needs.
#[derive(Debug, Default, Clone)]
pub struct Known {
    /// Names of the existing key pairs.
    pub keypairs: HashSet<String>,
    /// Requested virtual members whose config has `debianTrivialLayout:true`.
    pub trivial_debian_members: Vec<String>,
}

fn non_empty_str<'a>(body: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    body.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Validate a create (`stored` is `None`) or an update (`stored` is the
/// current non-core config) of a repository against the format rules (H7).
pub fn validate(
    key: &str,
    rclass: RClass,
    pkg: &PackageType,
    body: &Map<String, Value>,
    stored: Option<&Map<String, Value>>,
    known: &Known,
) -> Result<(), String> {
    if let Some(m) = class_refusal(rclass, pkg) {
        return Err(m);
    }
    if pkg.name == "helmoci" && key.contains('_') {
        return Err(format!(
            "Repository key '{key}' of a Helm OCI repository cannot contain '_'"
        ));
    }
    let creating = stored.is_none();
    if creating
        && rclass == RClass::Remote
        && pkg.name == "nuget"
        && non_empty_str(body, "downloadContextPath").is_none()
    {
        return Err("A NuGet remote repository requires a downloadContextPath".to_string());
    }
    if rclass == RClass::Remote {
        let chocolatey = body
            .get("url")
            .and_then(Value::as_str)
            .and_then(|u| url::Url::parse(u).ok())
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            .is_some_and(|h| h == "community.chocolatey.org");
        let period = body.get("retrievalCachePeriodSecs").and_then(Value::as_i64);
        if let (true, Some(p)) = (chocolatey, period) {
            if p < CHOCOLATEY_MIN_CACHE_SECS {
                return Err(format!(
                    "The metadata retrieval cache period of a Chocolatey community \
                     repository must be at least {CHOCOLATEY_MIN_CACHE_SECS} seconds"
                ));
            }
        }
    }
    if let Some(p) = body.get("vcsGitProvider").filter(|v| !v.is_null()) {
        let ok = p
            .as_str()
            .is_some_and(|p| VCS_GIT_PROVIDERS.contains(&p.to_ascii_uppercase().as_str()));
        if !ok {
            return Err(format!(
                "Invalid vcsGitProvider {p}; valid providers are {}",
                VCS_GIT_PROVIDERS.join(", ")
            ));
        }
    }
    if let Some(v) = body
        .get("optionalIndexCompressionFormats")
        .filter(|v| !v.is_null())
    {
        let ok = v.as_array().is_some_and(|items| {
            items.iter().all(|i| {
                i.as_str()
                    .is_some_and(|s| INDEX_COMPRESSION_FORMATS.contains(&s))
            })
        });
        if !ok {
            return Err(format!(
                "Invalid optionalIndexCompressionFormats; the valid formats are {}",
                INDEX_COMPRESSION_FORMATS.join(", ")
            ));
        }
    }
    for field in ["primaryKeyPairRef", "secondaryKeyPairRef"] {
        let Some(name) = non_empty_str(body, field) else {
            continue;
        };
        if pkg.name == "alpine" && rclass == RClass::Remote {
            let which = if field == "primaryKeyPairRef" {
                "Primary"
            } else {
                "Secondary"
            };
            return Err(format!("Remote repository doesn't support {which} KeyPair"));
        }
        if !known.keypairs.contains(name) {
            return Err(format!("Unable to find KeyPair '{name}'"));
        }
    }
    if pkg.name == "helm" {
        if let Some(stored) = stored {
            for f in ["forceMetadataNameVersion", "forceNonDuplicateChart"] {
                let Some(new) = body.get(f).filter(|v| !v.is_null()) else {
                    continue;
                };
                let old = stored.get(f).cloned().unwrap_or(json!(false));
                if *new != old {
                    return Err(format!("Cannot change enforce layout field {f}"));
                }
            }
        }
    }
    if rclass == RClass::Virtual && pkg.name == "debian" {
        if let Some(m) = known.trivial_debian_members.first() {
            return Err(format!(
                "Repository {m} uses the trivial layout and cannot be a member of a \
                 Debian virtual repository"
            ));
        }
    }
    Ok(())
}

/// Requested virtual member keys of a body.
fn member_keys(body: &Map<String, Value>) -> Vec<String> {
    body.get("repositories")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Gather what [`validate`] needs and run it (hook H7).
pub async fn check(
    state: &SharedState,
    key: &str,
    rclass: RClass,
    pkg: &PackageType,
    body: &Map<String, Value>,
    stored: Option<&Map<String, Value>>,
) -> Result<(), ArtifactoryError> {
    let mut known = Known {
        keypairs: super::keypairs::names(state).await?,
        ..Known::default()
    };
    if rclass == RClass::Virtual && pkg.name == "debian" {
        let members = member_keys(body);
        if !members.is_empty() {
            known.trivial_debian_members = arsenal_store::query_scalar(
                "SELECT r.key FROM repositories r \
                 JOIN compat_repo_config c ON c.repository_id = r.id \
                 WHERE r.key = ANY($1) AND c.config->>'debianTrivialLayout' = 'true'",
            )
            .bind(&members)
            .fetch_all(&state.db)
            .await
            .map_err(|e| crate::error::AppError::Database(e.to_string()))?;
        }
    }
    validate(key, rclass, pkg, body, stored, &known).map_err(ArtifactoryError::bad_request)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::repos::model::defaults;

    fn pkg(name: &str) -> PackageType {
        PackageType::parse(name).unwrap()
    }

    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn extra_types_parse_and_aliases_canonicalise() {
        assert_eq!(pkg("ivy").format, RepositoryFormat::Sbt);
        assert_eq!(pkg("Hex").format, RepositoryFormat::Hex);
        assert_eq!(pkg("luarocks").format, RepositoryFormat::Generic);
        assert_eq!(pkg("luarocks").name, "luarocks");
        assert_eq!(pkg("yum").name, "rpm");
        assert_eq!(pkg("bazel").name, "generic");
        // the MVP entry stays first for a shared fork format
        assert_eq!(PackageType::of(&RepositoryFormat::Generic).name, "generic");
        assert_eq!(canonical_name("go"), "go");
    }

    #[test]
    fn native_format_falls_back_where_the_fork_refuses_the_class() {
        let ap = pkg("agentplugins");
        assert_eq!(
            native_format(RClass::Virtual, &ap),
            RepositoryFormat::Generic
        );
        assert_eq!(
            native_format(RClass::Local, &ap),
            RepositoryFormat::AgentPlugins
        );
        assert_eq!(
            native_format(RClass::Virtual, &pkg("go")),
            RepositoryFormat::Go
        );
    }

    #[test]
    fn p2_virtuals_take_maven_and_generic_members() {
        use RepositoryFormat as F;
        for f in [F::P2, F::Maven, F::Gradle, F::Generic] {
            assert!(pkg("p2").accepts_member(&f), "{f:?}");
        }
        assert!(!pkg("p2").accepts_member(&F::Npm));
        assert!(!pkg("maven").accepts_member(&F::Generic));
        assert!(!extra_member("debian", &F::Maven));
    }

    #[test]
    fn class_matrix() {
        use RClass::*;
        for c in [Local, Remote, Virtual, Federated] {
            for t in ["debian", "rpm", "alpine", "conda", "nix", "go", "helm"] {
                assert!(class_refusal(c, &pkg(t)).is_none(), "{t}");
            }
        }
        assert!(class_refusal(Virtual, &pkg("opkg")).is_some());
        assert!(class_refusal(Remote, &pkg("vagrant")).is_some());
        let m = class_refusal(Local, &pkg("p2")).unwrap();
        assert!(m.contains("P2") && m.contains("unsupported in local"));
        assert!(class_refusal(Remote, &pkg("vcs")).is_none());
        assert!(class_refusal(Local, &pkg("nimmodel")).is_some());
        assert!(class_refusal(Local, &pkg("skills")).is_none());
        assert!(class_refusal(Virtual, &pkg("machinelearning")).is_some());
        assert!(class_refusal(Federated, &pkg("terraformbackend"))
            .unwrap()
            .contains("unsupported as federated repository"));
        assert!(class_refusal(Remote, &pkg("terraformbackend")).is_some());
    }

    #[test]
    fn maven_family_defaults() {
        for t in ["gradle", "ivy", "sbt", "maven"] {
            let l = defaults(RClass::Local, &pkg(t));
            assert_eq!(l["repoLayoutRef"], "maven-2-default", "{t}");
            assert_eq!(l["handleSnapshots"], true);
            let f = defaults(RClass::Federated, &pkg(t));
            assert_eq!(f["snapshotVersionBehavior"], "unique");
            let r = defaults(RClass::Remote, &pkg(t));
            assert_eq!(r["handleSnapshots"], false);
        }
        assert_eq!(
            defaults(RClass::Remote, &pkg("generic"))["handleSnapshots"],
            true
        );
    }

    #[test]
    fn language_defaults() {
        let r = defaults(RClass::Remote, &pkg("go"));
        assert_eq!(r["vcsGitProvider"], "GITHUB");
        assert_eq!(r["gitRegistryUrl"], "https://index.crates.io");
        assert_eq!(r["cargoInternalIndex"], true);
        assert!(r.get("hexPublicKey").is_none());
        let h = defaults(RClass::Remote, &pkg("hex"));
        assert!(h["hexPublicKey"]
            .as_str()
            .unwrap()
            .starts_with("-----BEGIN PUBLIC KEY-----"));
        let n = defaults(RClass::Remote, &pkg("nuget"));
        assert_eq!(n["downloadContextPath"], "");
        let l = defaults(RClass::Local, &pkg("nuget"));
        assert_eq!(l["enforceLayout"], true);
        assert_eq!(l["enableComposerV1Indexing"], false);
        assert_eq!(l["forceConanAuthentication"], false);
        assert!(l.get("vcsGitProvider").is_none());
        let t = defaults(RClass::Remote, &pkg("terraform"));
        assert_eq!(t["terraformRegistryUrl"], "https://registry.terraform.io");
        assert_eq!(t["vcsGitProvider"], "GITHUB");
        assert_eq!(defaults(RClass::Remote, &pkg("vcs"))["vcsType"], "GIT");
        assert!(defaults(RClass::Remote, &pkg("npm"))
            .get("vcsGitProvider")
            .is_none());
    }

    #[test]
    fn os_and_cloud_defaults() {
        let d = defaults(RClass::Local, &pkg("debian"));
        assert_eq!(d["debianTrivialLayout"], false);
        assert_eq!(d["optionalIndexCompressionFormats"], json!([]));
        assert!(d["primaryKeyPairRef"].is_null());
        let o = defaults(RClass::Local, &pkg("opkg"));
        assert!(o.contains_key("primaryKeyPairRef") && o.contains_key("secondaryKeyPairRef"));
        let v = defaults(RClass::Virtual, &pkg("debian"));
        assert_eq!(v["debianDefaultArchitectures"], "i386,amd64");
        assert!(v.get("debianTrivialLayout").is_none());
        assert_eq!(
            defaults(RClass::Remote, &pkg("p2"))["forceP2Authentication"],
            false
        );
        assert_eq!(
            defaults(RClass::Remote, &pkg("bower"))["bowerRegistryUrl"],
            "https://registry.bower.io"
        );
        assert_eq!(
            defaults(RClass::Remote, &pkg("generic"))["retrieveSha256FromServer"],
            false
        );
        assert_eq!(
            defaults(RClass::Virtual, &pkg("conda"))["virtualRetrievalCachePeriodSecs"],
            7200
        );
        assert_eq!(
            defaults(RClass::Local, &pkg("huggingfaceml"))["mlRepoLayout"],
            true
        );
        assert_eq!(defaults(RClass::Remote, &pkg("helm"))["chartsBaseUrl"], "");
    }

    fn check_body(
        key: &str,
        rclass: RClass,
        t: &str,
        body: Value,
        stored: Option<Value>,
    ) -> Result<(), String> {
        let stored = stored.map(obj);
        validate(
            key,
            rclass,
            &pkg(t),
            &obj(body),
            stored.as_ref(),
            &Known::default(),
        )
    }

    #[test]
    fn validation_rules() {
        use RClass::*;
        let e = check_body(
            "k",
            Remote,
            "nuget",
            json!({"url": "https://www.nuget.org/"}),
            None,
        );
        assert!(e.unwrap_err().contains("downloadContextPath"));
        assert!(check_body(
            "k",
            Remote,
            "nuget",
            json!({"downloadContextPath": "api/v2/package"}),
            None
        )
        .is_ok());
        // an update of a nuget remote need not resend it
        assert!(check_body("k", Remote, "nuget", json!({}), Some(json!({}))).is_ok());
        let choco = |p: i64| {
            check_body(
                "k",
                Remote,
                "nuget",
                json!({"url": "https://community.chocolatey.org/",
                       "downloadContextPath": "x", "retrievalCachePeriodSecs": p}),
                None,
            )
        };
        assert!(choco(60).unwrap_err().contains("14400"));
        assert!(choco(14400).is_ok());
        assert!(check_body("k", Remote, "go", json!({"vcsGitProvider": "GITLAB"}), None).is_ok());
        assert!(check_body("k", Remote, "go", json!({"vcsGitProvider": "NOPE"}), None).is_err());
        assert!(check_body("k", Remote, "go", json!({"vcsGitProvider": 3}), None).is_err());
        let fmt = |v: Value| {
            check_body(
                "k",
                Local,
                "debian",
                json!({ "optionalIndexCompressionFormats": v }),
                None,
            )
        };
        assert!(fmt(json!(["bz2", "xz", "lzma", "zst"])).is_ok());
        assert!(fmt(json!(["zip"])).unwrap_err().contains("formats"));
        assert!(fmt(json!("xz")).is_err());
        let e = check_body(
            "k",
            Local,
            "debian",
            json!({"primaryKeyPairRef": "nokey"}),
            None,
        );
        assert!(e.unwrap_err().contains("Unable to find KeyPair"));
        assert!(check_body("k", Local, "debian", json!({"primaryKeyPairRef": ""}), None).is_ok());
        let mut known = Known::default();
        known.keypairs.insert("kp".into());
        let body = obj(json!({"primaryKeyPairRef": "kp"}));
        assert!(validate("k", Local, &pkg("debian"), &body, None, &known).is_ok());
        assert_eq!(
            validate("k", Remote, &pkg("alpine"), &body, None, &known).unwrap_err(),
            "Remote repository doesn't support Primary KeyPair"
        );
        assert!(check_body("k_x", Local, "helmoci", json!({}), None).is_err());
        assert!(check_body("k_x", Local, "helm", json!({}), None).is_ok());
        let e = check_body(
            "k",
            Local,
            "helm",
            json!({"forceNonDuplicateChart": true}),
            Some(json!({})),
        );
        assert!(e
            .unwrap_err()
            .contains("Cannot change enforce layout field"));
        assert!(check_body(
            "k",
            Local,
            "helm",
            json!({"forceNonDuplicateChart": false}),
            Some(json!({}))
        )
        .is_ok());
        assert!(check_body("k", Local, "p2", json!({}), None).is_err());
        let known = Known {
            trivial_debian_members: vec!["t".into()],
            ..Known::default()
        };
        assert!(validate("k", Virtual, &pkg("debian"), &Map::new(), None, &known).is_err());
    }

    #[test]
    fn member_keys_of_a_body() {
        assert_eq!(
            member_keys(&obj(json!({"repositories": ["a", 1, "b"]}))),
            vec!["a".to_string(), "b".to_string()]
        );
        assert!(member_keys(&obj(json!({}))).is_empty());
    }
}
