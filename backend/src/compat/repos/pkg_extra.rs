//! Package types beyond the MVP table (REQ-AF-REPOS-032, REQ-AF-STORAGE-034,
//! PLAN-core 2.2.1).
//!
//! [`rows`] is chained onto `model::package_types()`. Each row names the
//! fork format that stores it; where the fork has no such format the
//! repository is a native generic one and only the compat row says the type.
//! [`check_create`] holds the per-type class rules a create must pass:
//!
//! - `frogml`, `agentpackages`, `agentplugins`, `bazelmodules` (and the
//!   existing `helmoci`): every class;
//! - `bower`: every class (the fork's bower format);
//! - `nimmodel`, `vcs`: remote only; `terraformbackend`, `support`: local only;
//! - `buildinfo`: local only, the key must end in `-build-info`;
//! - `pipeinfo`: never (`403`).
//!
//! The fork refuses virtual `agentplugins` repositories (no merge rule yet),
//! so a virtual of that type is a native generic virtual ([`native_format`]).

use axum::http::StatusCode;
use serde_json::{Map, Value};

use crate::compat::error::ArtifactoryError;
use crate::models::repository::RepositoryFormat;

use super::model::PackageType;
use crate::compat::federation::members as federated;

/// Wire names of the repository classes, as sent in `rclass`.
const LOCAL: &str = "local";
const REMOTE: &str = "remote";
const VIRTUAL: &str = "virtual";
const ALL: &[&str] = &[LOCAL, REMOTE, VIRTUAL, federated::RCLASS];

/// Key suffix a `buildinfo` repository must carry.
pub const BUILDINFO_SUFFIX: &str = "-build-info";

/// The extra rows: wire name, display name, fork format.
pub fn rows() -> impl Iterator<Item = (&'static str, &'static str, RepositoryFormat)> {
    use RepositoryFormat as F;
    [
        ("frogml", "FrogML", F::Mlmodel),
        ("agentpackages", "AgentPackages", F::Generic),
        ("agentplugins", "AgentPlugins", F::AgentPlugins),
        ("bazelmodules", "BazelModules", F::Bazel),
        // Plan 12.4 (access): NIM model stores are model repositories.
        ("nimmodel", "NimModel", F::Huggingface),
        // Plan 12.6 (access): Terraform state backends store state files.
        ("terraformbackend", "TerraformBackend", F::Terraform),
        ("support", "Support", F::Generic),
        ("buildinfo", "BuildInfo", F::Generic),
        ("pipeinfo", "PipeInfo", F::Generic),
        ("bower", "Bower", F::Bower),
        ("vcs", "VCS", F::Generic),
    ]
    .into_iter()
}

/// The classes a package type may be created in (`None`: no restriction).
fn allowed_classes(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "nimmodel" | "vcs" => Some(&[REMOTE]),
        "terraformbackend" | "support" | "buildinfo" => Some(&[LOCAL]),
        "pipeinfo" => Some(&[]),
        _ => None,
    }
}

/// Whether a create of `pkg` as `rclass` (wire name) with `key` is allowed.
pub fn check_create(key: &str, rclass: &str, pkg: &PackageType) -> Result<(), ArtifactoryError> {
    if pkg.name == "pipeinfo" {
        return Err(ArtifactoryError::new(
            StatusCode::FORBIDDEN,
            "Repo type PipeInfo can't be created manually.",
        ));
    }
    let rclass = rclass.to_ascii_lowercase();
    let allowed = allowed_classes(pkg.name).unwrap_or(ALL);
    if !allowed.contains(&rclass.as_str()) {
        return Err(ArtifactoryError::bad_request(format!(
            "Package type {} is unsupported as {rclass} repository",
            pkg.name
        )));
    }
    if pkg.name == "buildinfo" && !key.ends_with(BUILDINFO_SUFFIX) {
        return Err(ArtifactoryError::bad_request(format!(
            "Cannot create a BuildInfo repository with the key: {key}"
        )));
    }
    Ok(())
}

/// Key prefixes reserved for system repositories (REQ-AF-STORAGE-022).
pub const RESERVED_PREFIXES: &[&str] = &["jfrog-system-reserved", "jfrog-artifactory-system"];

/// Key rules beyond the syntax check of `model::validate_key`
/// (REQ-AF-REPOS-009, REQ-AF-STORAGE-022): a reserved system prefix is
/// refused with a message naming it, and a Docker-family key may not hold
/// `_` (the generic types keep accepting it).
pub fn key_rule(key: &str, pkg: &PackageType) -> Result<(), String> {
    let lower = key.to_ascii_lowercase();
    if let Some(prefix) = RESERVED_PREFIXES.iter().find(|p| lower.starts_with(*p)) {
        return Err(format!(
            "Repository key '{key}' starts with the reserved prefix '{prefix}'"
        ));
    }
    if pkg.is_docker_family() && key.contains('_') {
        return Err(format!(
            "Repository key '{key}' contains the illegal character '_' for a Docker repository"
        ));
    }
    Ok(())
}

/// The fork format a repository of `pkg` is created with: its own format,
/// except where the fork refuses the class for it (virtual `agentplugins`).
pub fn native_format(pkg: &PackageType, rclass: &str) -> RepositoryFormat {
    let supported = crate::formats::supported_repo_types(pkg.format.handler_key());
    if supported.contains(&rclass.to_ascii_lowercase().as_str()) || federated::is_rclass(rclass) {
        pkg.format.clone()
    } else {
        RepositoryFormat::Generic
    }
}

/// Smart remotes (REQ-AF-REPOS-033): a remote without upstream credentials
/// cannot synchronise content, so a sent `contentSynchronisation` block is
/// stored with `enabled` = `false`; the sub-flags are kept as sent.
pub fn gate_content_sync(
    config: &mut Map<String, Value>,
    body: &Map<String, Value>,
    has_credentials: bool,
) {
    if has_credentials || !body.contains_key(CONTENT_SYNC_FIELD) {
        return;
    }
    if let Some(Value::Object(cs)) = config.get_mut(CONTENT_SYNC_FIELD) {
        cs.insert("enabled".into(), Value::Bool(false));
    }
}

const CONTENT_SYNC_FIELD: &str = "contentSynchronisation";

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str) -> PackageType {
        PackageType::parse(name).unwrap()
    }

    fn status(r: Result<(), ArtifactoryError>) -> Option<StatusCode> {
        r.err().map(|e| e.status)
    }

    #[test]
    fn key_rule_reserved_prefix_and_docker_underscore() {
        let g = pkg("generic");
        for k in ["jfrog-system-reserved-x", "JFrog-Artifactory-System-y"] {
            let err = key_rule(k, &g).unwrap_err();
            assert!(err.contains("prefix"), "{err}");
        }
        assert!(key_rule("a_b", &g).is_ok());
        for t in ["docker", "oci"] {
            let err = key_rule("a_b", &pkg(t)).unwrap_err();
            assert!(err.contains("illegal character '_'"), "{err}");
            assert!(key_rule("a-b", &pkg(t)).is_ok());
        }
    }

    #[test]
    fn extra_types_parse_and_keep_their_names() {
        for (name, display, format) in rows() {
            let p = pkg(name);
            assert_eq!((p.display, p.format), (display, format));
        }
        assert_eq!(pkg("FrogML").name, "frogml");
        assert_eq!(pkg("helmoci").format, RepositoryFormat::HelmOci);
    }

    #[test]
    fn open_types_take_every_class() {
        for name in [
            "frogml",
            "agentpackages",
            "agentplugins",
            "bazelmodules",
            "helmoci",
        ] {
            for c in ["local", "remote", "virtual", "federated", "Local"] {
                assert!(check_create("k", c, &pkg(name)).is_ok(), "{name} {c}");
            }
        }
    }

    #[test]
    fn restricted_types_refuse_other_classes_as_unsupported() {
        for name in ["nimmodel", "vcs"] {
            assert!(check_create("k", "remote", &pkg(name)).is_ok());
            for c in ["local", "virtual", "federated"] {
                let e = check_create("k", c, &pkg(name)).unwrap_err();
                assert_eq!(e.status, StatusCode::BAD_REQUEST);
                assert!(e.messages[0].contains("unsupported"), "{:?}", e.messages);
            }
        }
        for c in ALL {
            assert!(check_create("k", c, &pkg("bower")).is_ok());
        }
        assert_eq!(pkg("bower").format, RepositoryFormat::Bower);
        for name in ["terraformbackend", "support"] {
            assert!(check_create("k", "local", &pkg(name)).is_ok());
            for c in ["remote", "virtual", "federated"] {
                assert_eq!(
                    status(check_create("k", c, &pkg(name))),
                    Some(StatusCode::BAD_REQUEST)
                );
            }
        }
    }

    #[test]
    fn buildinfo_keys_end_in_build_info() {
        assert!(check_create("x-build-info", "local", &pkg("buildinfo")).is_ok());
        let e = check_create("x-buildinfo", "local", &pkg("buildinfo")).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            e.messages[0],
            "Cannot create a BuildInfo repository with the key: x-buildinfo"
        );
        assert_eq!(
            status(check_create("x-build-info", "remote", &pkg("buildinfo"))),
            Some(StatusCode::BAD_REQUEST)
        );
    }

    #[test]
    fn pipeinfo_is_never_created() {
        for c in ["local", "remote"] {
            let e = check_create("k", c, &pkg("pipeinfo")).unwrap_err();
            assert_eq!(e.status, StatusCode::FORBIDDEN);
            assert_eq!(
                e.messages[0],
                "Repo type PipeInfo can't be created manually."
            );
        }
    }

    #[test]
    fn virtual_agentplugins_is_a_generic_virtual() {
        let ap = pkg("agentplugins");
        assert_eq!(native_format(&ap, "virtual"), RepositoryFormat::Generic);
        for c in ["local", "remote", "federated"] {
            assert_eq!(native_format(&ap, c), RepositoryFormat::AgentPlugins);
        }
        assert_eq!(native_format(&pkg("npm"), "virtual"), RepositoryFormat::Npm);
    }

    #[test]
    fn content_sync_needs_credentials() {
        use serde_json::json;
        let sent = json!({"contentSynchronisation": {
            "enabled": true, "statistics": {"enabled": true}}});
        let body = sent.as_object().unwrap().clone();
        let mut with = body.clone();
        gate_content_sync(&mut with, &body, true);
        assert_eq!(with, body);
        let mut without = body.clone();
        gate_content_sync(&mut without, &body, false);
        assert_eq!(without["contentSynchronisation"]["enabled"], false);
        assert_eq!(
            without["contentSynchronisation"]["statistics"]["enabled"],
            true
        );
        let mut untouched = body.clone();
        gate_content_sync(&mut untouched, &Map::new(), false);
        assert_eq!(untouched, body);
    }
}
