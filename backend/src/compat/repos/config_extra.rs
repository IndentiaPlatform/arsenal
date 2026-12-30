//! Configuration keys and defaults beyond the MVP default table
//! (PLAN-core 2.3, REQ-AF-REPOS-030 031 037 040 047).
//!
//! [`extend_defaults`] is called once at the end of `model::defaults()`: it
//! adds the keys a class (and, later, a package type) reports by default.
//! Every key added here also becomes storable, because `defaults()` is the
//! whitelist `model::apply_fields` checks a request against.

use serde_json::{json, Map, Value};

use super::model::{PackageType, RClass};
use crate::compat::error::ArtifactoryError;
use crate::error::AppError;
use crate::models::repository::RepositoryType;
use crate::services::repository_service::RepositoryService;

/// The npm virtual key naming the remote that external dependencies are
/// fetched through (REQ-AF-REPOS-031).
pub const EXTERNAL_REMOTE_FIELD: &str = "externalDependenciesRemoteRepo";

/// Adds this module's defaults for `rclass`/`pkg` to `m` (existing keys win).
pub fn extend_defaults(m: &mut Map<String, Value>, rclass: RClass, pkg: &PackageType) {
    let extra = match rclass {
        RClass::Remote => {
            let mut m = remote_common();
            m.extend(package_keys());
            m.extend(remote_package_defaults(pkg));
            m
        }
        RClass::Virtual => virtual_defaults(pkg),
        RClass::Local | RClass::Federated => local_defaults(),
    };
    for (k, v) in extra {
        m.entry(k).or_insert(v);
    }
}

/// Keys every virtual reports (REQ-AF-REPOS-031), whatever its package type,
/// plus the per-package ones.
fn virtual_defaults(pkg: &PackageType) -> Map<String, Value> {
    let mut m = obj(json!({
        "cachingLocalForeignLayersEnabled": false,
        "useNamespaces": false,
        "ddebSupported": false,
        "optionalIndexCompressionFormats": [],
        "forceNugetAuthentication": false,
        "forceConanAuthentication": false,
        "cargoAnonymousAccess": false,
        "cargoInternalIndex": true,
        "signedUrlTtl": 90,
    }));
    match pkg.name {
        "debian" => {
            m.insert("debianDefaultArchitectures".into(), json!("i386,amd64"));
        }
        "npm" | "bower" => {
            m.insert(EXTERNAL_REMOTE_FIELD.into(), Value::Null);
        }
        _ => {}
    }
    m
}

/// Keys a write may set although no class reports them by default
/// (REQ-AF-REPOS-037: an rpm repository has no `yumGroupFileNames` until one
/// is sent; REQ-AF-REPOS-047: a remote has no MIME override list until one
/// is sent).
pub fn is_optional(field: &str) -> bool {
    matches!(
        field,
        "yumGroupFileNames" | "mismatchingMimeTypesOverrideList"
    )
}

/// A cargo repository cannot be *created* on the legacy Git index
/// (REQ-AF-REPOS-037 039). An update may switch the internal index off: the
/// repository is kept and only its index refused (REQ-AF-FORMATS-LANG-010,
/// LANG-063; `formats::lang::cargo`).
pub fn check_create(stored: &Map<String, Value>, pkg: &PackageType) -> Result<(), String> {
    if pkg.name == "cargo" && stored.get("cargoInternalIndex") == Some(&Value::Bool(false)) {
        return Err(
            "Cargo repositories using the legacy Git index are no longer supported; \
             set cargoInternalIndex to true"
                .into(),
        );
    }
    Ok(())
}

/// Values a write may send but the class does not keep, applied after the
/// body was merged into `stored`: a debian virtual never supports ddebs
/// (REQ-AF-REPOS-040).
pub fn normalize(
    stored: &mut Map<String, Value>,
    rclass: RClass,
    pkg: &PackageType,
) -> Result<(), String> {
    if rclass == RClass::Virtual && pkg.name == "debian" {
        stored.remove("ddebSupported");
    }
    if rclass == RClass::Remote {
        // a remote never handles snapshots, whatever was sent (REQ-AF-REPOS-040)
        stored.remove("handleSnapshots");
    }
    Ok(())
}

/// The external-dependencies remote of a virtual must name an existing remote
/// repository (REQ-AF-REPOS-031); an empty value means "none".
pub async fn check_external_remote(
    service: &RepositoryService,
    config: &Map<String, Value>,
) -> Result<(), ArtifactoryError> {
    let Some(key) = external_remote(config) else {
        return Ok(());
    };
    let missing =
        || ArtifactoryError::bad_request(format!("Remote repository {key} does not exist"));
    match service.get_by_key(key).await {
        Ok(r) if r.repo_type == RepositoryType::Remote => Ok(()),
        Ok(_) | Err(AppError::NotFound(_)) => Err(missing()),
        Err(e) => Err(e.into()),
    }
}

/// The non-empty external-dependencies remote stored in `config`.
fn external_remote(config: &Map<String, Value>) -> Option<&str> {
    config
        .get(EXTERNAL_REMOTE_FIELD)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|k| !k.is_empty())
}

/// Package keys local (and federated) repositories report on top of
/// [`package_keys`] (REQ-AF-REPOS-037 039).
fn local_defaults() -> Map<String, Value> {
    let mut m = obj(json!({
        "debianTrivialLayout": false,
        "ddebSupported": false,
        "optionalIndexCompressionFormats": [],
        "enableComposerV1Indexing": false,
    }));
    m.extend(package_keys());
    m
}

/// Package keys local, federated and remote repositories share
/// (REQ-AF-REPOS-037 039 040).
fn package_keys() -> Map<String, Value> {
    obj(json!({
        "cargoAnonymousAccess": false,
        "cargoInternalIndex": true,
        "forceNugetAuthentication": false,
        "forceConanAuthentication": false,
    }))
}

/// Keys a remote of `pkg` reports (REQ-AF-REPOS-040): docker tag bounds,
/// terraform registry and providers endpoints.
fn remote_package_defaults(pkg: &PackageType) -> Map<String, Value> {
    if pkg.is_docker_family() {
        return obj(json!({"maxUniqueTags": 0}));
    }
    match pkg.name {
        "terraform" => obj(json!({
            "terraformRegistryUrl": "https://registry.terraform.io",
            "terraformProvidersUrl": "https://releases.hashicorp.com",
        })),
        _ => Map::new(),
    }
}

/// Network keys every remote reports (REQ-AF-REPOS-030): no custom headers,
/// content synchronisation switched off throughout.
fn remote_common() -> Map<String, Value> {
    obj(json!({
        "customHttpHeaders": [],
        "contentSynchronisation": {
            "enabled": false,
            "statistics": {"enabled": false},
            "properties": {"enabled": false},
            "source": {"originAbsenceDetection": false},
        },
    }))
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str) -> PackageType {
        PackageType::parse(name).unwrap()
    }

    #[test]
    fn remote_reports_empty_headers_and_sync_off() {
        let mut m = Map::new();
        extend_defaults(&mut m, RClass::Remote, &pkg("generic"));
        assert_eq!(m["customHttpHeaders"], json!([]));
        let sync = &m["contentSynchronisation"];
        assert_eq!(sync["enabled"], false);
        assert_eq!(sync["statistics"]["enabled"], false);
        assert_eq!(sync["properties"]["enabled"], false);
        assert_eq!(sync["source"]["originAbsenceDetection"], false);
    }

    #[test]
    fn virtual_reports_common_keys() {
        let mut m = Map::new();
        extend_defaults(&mut m, RClass::Virtual, &pkg("debian"));
        assert_eq!(m["cargoInternalIndex"], true);
        assert_eq!(m["ddebSupported"], false);
        assert_eq!(m["optionalIndexCompressionFormats"], json!([]));
        assert_eq!(m["signedUrlTtl"], 90);
        assert_eq!(m["debianDefaultArchitectures"], "i386,amd64");
        assert!(!m.contains_key(EXTERNAL_REMOTE_FIELD));
        let mut n = Map::new();
        extend_defaults(&mut n, RClass::Virtual, &pkg("npm"));
        assert!(n[EXTERNAL_REMOTE_FIELD].is_null());
        assert!(!n.contains_key("debianDefaultArchitectures"));
    }

    #[test]
    fn debian_virtual_drops_ddeb_and_external_remote_is_trimmed() {
        let mut s = obj(json!({"ddebSupported": true}));
        normalize(&mut s, RClass::Virtual, &pkg("debian")).unwrap();
        assert!(s.is_empty());
        let mut l = obj(json!({"ddebSupported": true}));
        normalize(&mut l, RClass::Local, &pkg("debian")).unwrap();
        assert_eq!(l["ddebSupported"], true);
        assert_eq!(
            external_remote(&obj(json!({EXTERNAL_REMOTE_FIELD: " r "}))),
            Some("r")
        );
        assert_eq!(
            external_remote(&obj(json!({EXTERNAL_REMOTE_FIELD: ""}))),
            None
        );
        assert_eq!(external_remote(&Map::new()), None);
    }

    #[test]
    fn existing_keys_win_and_other_classes_get_nothing() {
        let mut m = obj(json!({"customHttpHeaders": ["kept"]}));
        extend_defaults(&mut m, RClass::Remote, &pkg("generic"));
        assert_eq!(m["customHttpHeaders"], json!(["kept"]));
        let mut l = obj(json!({"cargoInternalIndex": "kept"}));
        extend_defaults(&mut l, RClass::Local, &pkg("generic"));
        assert_eq!(l["cargoInternalIndex"], "kept");
    }

    #[test]
    fn local_and_remote_report_package_keys() {
        let mut l = Map::new();
        extend_defaults(&mut l, RClass::Local, &pkg("debian"));
        assert_eq!(l["debianTrivialLayout"], false);
        assert_eq!(l["optionalIndexCompressionFormats"], json!([]));
        assert_eq!(l["enableComposerV1Indexing"], false);
        assert_eq!(l["cargoInternalIndex"], true);
        assert_eq!(l["forceConanAuthentication"], false);
        assert!(!l.contains_key("yumGroupFileNames"));
        let mut r = Map::new();
        extend_defaults(&mut r, RClass::Remote, &pkg("cargo"));
        assert_eq!(r["cargoAnonymousAccess"], false);
        assert_eq!(r["forceNugetAuthentication"], false);
        assert!(!r.contains_key("debianTrivialLayout"));
        assert!(is_optional("yumGroupFileNames"));
        assert!(is_optional("mismatchingMimeTypesOverrideList"));
        assert!(!is_optional("debianTrivialLayout"));
    }

    #[test]
    fn remote_package_defaults_and_snapshots_never_kept() {
        let mut d = Map::new();
        extend_defaults(&mut d, RClass::Remote, &pkg("docker"));
        assert_eq!(d["maxUniqueTags"], 0);
        assert!(!d.contains_key("terraformRegistryUrl"));
        let mut t = Map::new();
        extend_defaults(&mut t, RClass::Remote, &pkg("terraform"));
        assert_eq!(t["terraformRegistryUrl"], "https://registry.terraform.io");
        assert_eq!(t["terraformProvidersUrl"], "https://releases.hashicorp.com");
        assert!(!t.contains_key("maxUniqueTags"));
        let mut s = obj(json!({"handleSnapshots": true}));
        normalize(&mut s, RClass::Remote, &pkg("maven")).unwrap();
        assert!(!s.contains_key("handleSnapshots"));
        let mut l = obj(json!({"handleSnapshots": false}));
        normalize(&mut l, RClass::Local, &pkg("maven")).unwrap();
        assert_eq!(l["handleSnapshots"], false);
    }

    #[test]
    fn cargo_legacy_git_index_is_refused_on_create_only() {
        let s = obj(json!({"cargoInternalIndex": false}));
        let err = check_create(&s, &pkg("cargo")).unwrap_err();
        assert!(err.contains("legacy Git index"));
        assert!(check_create(&s, &pkg("generic")).is_ok());
        let t = obj(json!({"cargoInternalIndex": true}));
        assert!(check_create(&t, &pkg("cargo")).is_ok());
        // an update may switch the internal index off (LANG-010, LANG-063)
        let mut u = obj(json!({"cargoInternalIndex": false}));
        assert!(normalize(&mut u, RClass::Remote, &pkg("cargo")).is_ok());
        assert!(normalize(&mut u, RClass::Local, &pkg("cargo")).is_ok());
        assert_eq!(u["cargoInternalIndex"], false);
    }
}
