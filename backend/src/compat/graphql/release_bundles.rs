//! OneModel `releaseBundleVersion` namespace (REQ-INTEGRATIONS-032).
//!
//! On the original OneModel resolves `getVersion` by calling the lifecycle
//! service's `GET /lifecycle/api/v2/release_bundle/records/<name>/<version>`
//! and relays a failure as a field error. The compat layer has no lifecycle
//! store yet (PLAN-tools 3.12), so every bundle is unknown and `getVersion`
//! answers `null` with the relayed `404`. The schema models what
//! `jf evd get --release-bundle` selects, so that query validates.

use serde_json::{Map, Value};

use super::evidence::CONNECTION_ARGS;
use super::exec::{a, arg_str, f, ArgDef, FieldError, Schema};

/// Repository of the release bundles of the default project.
pub const DEFAULT_REPOSITORY: &str = "release-bundles-v2";

const GET_VERSION_ARGS: [ArgDef; 4] = [
    a("name", "String!"),
    a("version", "String!"),
    a("repositoryKey", "String"),
    a("projectKey", "String"),
];
const ARTIFACTS_ARGS: [ArgDef; 3] = [
    a("first", "Int"),
    a("after", "String"),
    a("where", "ReleaseBundleVersionArtifactWhereInput"),
];

/// Add the release bundle types to `s` (the `releaseBundleVersion` root
/// field is added by the caller; needs the evidence types).
pub fn add_types(s: &mut Schema) {
    s.add(
        "ReleaseBundleVersionQueries",
        &[f("getVersion", "ReleaseBundleVersion", &GET_VERSION_ARGS)],
    );
    s.add(
        "ReleaseBundleVersion",
        &[
            f("name", "String!", &[]),
            f("version", "String!", &[]),
            f("repositoryKey", "String", &[]),
            f("projectKey", "String", &[]),
            f("status", "String", &[]),
            f("createdBy", "String", &[]),
            f("createdAt", "Date", &[]),
            f(
                "artifactsConnection",
                "ReleaseBundleVersionArtifactConnection!",
                &ARTIFACTS_ARGS,
            ),
            f(
                "evidenceConnection",
                "EvidenceConnection!",
                &CONNECTION_ARGS,
            ),
            f("fromBuilds", "[ReleaseBundleVersionBuild!]", &[]),
        ],
    );
    s.add(
        "ReleaseBundleVersionArtifact",
        &[
            f("name", "String", &[]),
            f("path", "String", &[]),
            f("sourceRepositoryPath", "String", &[]),
            f("packageType", "String", &[]),
            f("packageName", "String", &[]),
            f("packageVersion", "String", &[]),
            f("sha256", "String", &[]),
            f("size", "Int", &[]),
            f(
                "evidenceConnection",
                "EvidenceConnection!",
                &CONNECTION_ARGS,
            ),
        ],
    );
    s.add(
        "ReleaseBundleVersionBuild",
        &[
            f("name", "String", &[]),
            f("number", "String", &[]),
            f("startedAt", "Date", &[]),
            f("repositoryKey", "String", &[]),
            f(
                "evidenceConnection",
                "EvidenceConnection!",
                &CONNECTION_ARGS,
            ),
        ],
    );
    s.add_connection(
        "ReleaseBundleVersionArtifactConnection",
        "[ReleaseBundleVersionArtifactEdge!]!",
        "ReleaseBundleVersionArtifact!",
    );
}

/// The release bundle repository of a `getVersion` call: the explicit
/// `repositoryKey`, else the project's (`<project>-release-bundles-v2`),
/// else the default one.
pub fn repository_of(args: &Map<String, Value>) -> String {
    let nonempty = |k| arg_str(args, k).filter(|s| !s.is_empty());
    match (nonempty("repositoryKey"), nonempty("projectKey")) {
        (Some(r), _) => r.to_string(),
        (None, Some(p)) => format!("{p}-{DEFAULT_REPOSITORY}"),
        (None, None) => DEFAULT_REPOSITORY.to_string(),
    }
}

/// The lifecycle records call OneModel relays for `getVersion`.
pub fn records_path(args: &Map<String, Value>) -> String {
    let name = arg_str(args, "name").unwrap_or_default();
    let version = arg_str(args, "version").unwrap_or_default();
    let mut q = format!("repository_key={}", enc(&repository_of(args)));
    if let Some(p) = arg_str(args, "projectKey").filter(|s| !s.is_empty()) {
        q.push_str(&format!("&project={}", enc(p)));
    }
    format!(
        "/lifecycle/api/v2/release_bundle/records/{}/{}?{q}",
        enc(name),
        enc(version)
    )
}

fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

/// The error of `getVersion` for a bundle version the lifecycle service does
/// not know: the relayed `404` of its records call.
pub fn missing_version(args: &Map<String, Value>) -> FieldError {
    FieldError::new(format!(
        "failed to get release bundle version: GET {} returned an unexpected status code: 404",
        records_path(args)
    ))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn repository_defaults() {
        assert_eq!(repository_of(&args(json!({}))), "release-bundles-v2");
        assert_eq!(
            repository_of(&args(json!({"projectKey": "p1"}))),
            "p1-release-bundles-v2"
        );
        assert_eq!(
            repository_of(&args(json!({"projectKey": "p1", "repositoryKey": "rb"}))),
            "rb"
        );
        assert_eq!(
            repository_of(&args(json!({"repositoryKey": ""}))),
            "release-bundles-v2"
        );
    }

    #[test]
    fn missing_version_relays_the_lifecycle_404() {
        let e = missing_version(&args(json!({"name": "b 1", "version": "1"})));
        assert!(!e.fatal);
        assert!(e.message.contains("status code: 404"));
        assert!(e.message.contains(
            "/lifecycle/api/v2/release_bundle/records/b%201/1?repository_key=release-bundles-v2"
        ));
        let e = missing_version(&args(
            json!({"name": "b", "version": "2", "projectKey": "p"}),
        ));
        assert!(e
            .message
            .contains("records/b/2?repository_key=p-release-bundles-v2&project=p"));
    }

    #[test]
    fn get_version_declares_the_observed_arguments() {
        let mut s = Schema::new("Query");
        super::super::evidence::add_types(&mut s);
        add_types(&mut s);
        let q = &s.types["ReleaseBundleVersionQueries"];
        let mut names: Vec<_> = q.fields[0].args.iter().map(|a| a.name).collect();
        names.sort();
        assert_eq!(names, ["name", "projectKey", "repositoryKey", "version"]);
        for t in [
            "ReleaseBundleVersion",
            "ReleaseBundleVersionBuild",
            "ReleaseBundleVersionArtifactEdge",
        ] {
            assert!(s.types.contains_key(t), "{t}");
        }
    }
}
