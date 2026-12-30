//! Maven deploy rules of an Artifactory local repository (PLAN 2.1):
//!
//! - `handleReleases` / `handleSnapshots`: a deploy of the kind the
//!   repository does not handle is refused with `409` and nothing is stored
//!   (REQ-MAVEN-014/015);
//! - `suppressPomConsistencyChecks: false`: a `.pom` whose `groupId`,
//!   `artifactId` or `version` disagrees with its path is refused with `409`
//!   (REQ-MAVEN-016/017);
//! - overwrite: a release redeploy by a caller allowed to delete the stored
//!   file replaces it (REQ-MAVEN-008). The compat access check
//!   (`content::access`) decides that and marks the request with
//!   [`Overwrite`]; the native Maven upload then treats the coordinate as
//!   republishable.
//!
//! The rules come from `compat_repo_config`. A repository without a compat
//! row keeps the fork's native behaviour (no rule applies).
//!
//! It also serves `POST /artifactory/api/maven/calculateMetadata/<repo>/<path>`
//! (REQ-MAVEN-023/024): the stored `maven-metadata.xml` documents of every
//! artifact under the path are dropped, together with the generation caches,
//! so the next GET regenerates them from the live artifact rows (the native
//! regeneration path of a version delete). A missing path answers `404`
//! naming `<repo>/<path>`. The caller needs what a deploy to the repository
//! needs: the `write:artifacts` token scope and the `write` action (R14).

use std::collections::BTreeSet;

use arsenal_store::StorePool;
use axum::{
    extract::{OriginalUri, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Router,
};
use serde_json::Value;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::formats::maven::{MavenHandler, PomProject};
use crate::models::repository::{RepositoryFormat, RepositoryType};

use super::auth::CompatUser;
use super::error::ArtifactoryError;
use super::storage::{parse_query, split_target};

const CALC_PREFIX: &str = "/artifactory/api/maven/calculateMetadata/";

/// Request marker: the compat layer allowed this Maven deploy to overwrite
/// the stored file. Only ever inserted server-side, after the delete check.
#[derive(Debug, Clone, Copy)]
pub struct Overwrite;

/// The largest POM the consistency check buffers. A larger `.pom` is not a
/// POM a build produces; it is refused while the check is on.
pub const POM_CHECK_CAP: usize = 4 * 1024 * 1024;

/// The Maven deploy rules of one repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeployRules {
    pub handle_releases: bool,
    pub handle_snapshots: bool,
    pub pom_checks: bool,
}

impl DeployRules {
    /// The rules of a stored compat config (Artifactory defaults for absent
    /// fields).
    pub fn from_config(config: &Value) -> Self {
        let flag = |name: &str, default: bool| {
            config.get(name).and_then(Value::as_bool).unwrap_or(default)
        };
        Self {
            handle_releases: flag("handleReleases", true),
            handle_snapshots: flag("handleSnapshots", true),
            pom_checks: !flag("suppressPomConsistencyChecks", false),
        }
    }

    /// The refusal of a deploy to `path` by the release/snapshot handling,
    /// if any. Repository metadata (`maven-metadata.xml*`) and paths outside
    /// a version folder are neither kind and always pass.
    pub fn kind_refusal(&self, key: &str, path: &str) -> Option<String> {
        let handled = match deploy_kind(path)? {
            Kind::Snapshot => self.handle_snapshots,
            Kind::Release => self.handle_releases,
        };
        (!handled).then(|| {
            format!(
                "The repository '{key}' rejected the resolution of an artifact '{key}:{}' due to \
                 conflict in the snapshot release handling policy.",
                path.trim_start_matches('/')
            )
        })
    }

    /// Whether a deploy to `path` needs the POM consistency check.
    pub fn checks_pom(&self, path: &str) -> bool {
        self.pom_checks && MavenHandler::is_pom(path)
    }
}

/// The status every Maven deploy-rule refusal answers.
pub const REFUSAL_STATUS: StatusCode = StatusCode::CONFLICT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Release,
    Snapshot,
}

/// The kind of a GAV file deploy (`None`: metadata or not under a version).
fn deploy_kind(path: &str) -> Option<Kind> {
    let segs: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let leaf = *segs.last()?;
    if segs.len() < 4 || leaf.starts_with("maven-metadata.xml") {
        return None;
    }
    let version = segs[segs.len() - 2];
    Some(if version.ends_with("-SNAPSHOT") {
        Kind::Snapshot
    } else {
        Kind::Release
    })
}

/// The deploy rules of the repository `key` names (`None`: no compat row,
/// or not a Maven repository).
pub async fn load_rules(db: &StorePool, key: &str) -> Option<DeployRules> {
    let config: Option<Value> = arsenal_store::query_scalar(
        "SELECT c.config FROM repositories r \
         JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = $1 AND r.format::text IN ('maven', 'gradle')",
    )
    .bind(key)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    config.as_ref().map(DeployRules::from_config)
}

/// The POM consistency refusal of `pom` deployed at `path`, if any. The
/// effective `groupId` / `version` fall back to the `<parent>`'s; a value
/// still holding a `${...}` expression is not compared.
pub fn pom_refusal(path: &str, pom: &[u8]) -> Option<String> {
    let path = path.trim_start_matches('/');
    let coords = MavenHandler::parse_coordinates(path).ok()?;
    let project: PomProject = match MavenHandler::parse_pom(pom) {
        Ok(p) => p,
        Err(e) => return Some(format!("Failed to read POM for '{path}': {e}.")),
    };
    let parent = project.parent.as_ref();
    let group = project
        .group_id
        .clone()
        .or_else(|| parent.and_then(|p| p.group_id.clone()));
    let version = project
        .version
        .clone()
        .or_else(|| parent.and_then(|p| p.version.clone()));
    let checks = [
        ("groupId", group, coords.group_id),
        (
            "artifactId",
            project.artifact_id.clone(),
            coords.artifact_id,
        ),
        ("version", version, coords.version),
    ];
    for (field, declared, expected) in checks {
        let declared = declared.map(|d| d.trim().to_string()).unwrap_or_default();
        if declared.contains("${") {
            continue;
        }
        if declared != expected {
            return Some(format!(
                "The target deployment path '{path}' does not match the POM's expected path \
                 prefix: {field} '{declared}' differs from '{expected}'. Please verify your POM \
                 content for correctness and make sure the source path is a valid Maven \
                 repository root path."
            ));
        }
    }
    None
}

// ------------------------------------------------- calculateMetadata ----

/// The Maven REST routes, mounted by [`super::router`] behind the compat auth.
pub fn routes() -> Router<SharedState> {
    Router::new().route(
        "/artifactory/api/maven/calculateMetadata/{*rest}",
        post(calculate_metadata),
    )
}

/// What a recalculation touches: the `(groupId, artifactId)` pairs whose
/// artifact-level metadata is regenerated, and the stored artifact paths of
/// `-SNAPSHOT` files (their version-level metadata is regenerated too).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MetadataTargets {
    pub artifacts: BTreeSet<(String, String)>,
    pub snapshot_files: Vec<String>,
}

/// The metadata targets of the live `paths` under `folder`. With
/// `non_recursive` only artifacts whose artifact folder (`g/a`) or version
/// folder (`g/a/v`) is `folder` itself count.
pub fn metadata_targets<'a, I>(folder: &str, paths: I, non_recursive: bool) -> MetadataTargets
where
    I: IntoIterator<Item = &'a str>,
{
    let mut out = MetadataTargets::default();
    for path in paths {
        if path
            .rsplit('/')
            .next()
            .unwrap_or("")
            .starts_with("maven-metadata.xml")
        {
            continue;
        }
        let Ok(c) = MavenHandler::parse_coordinates(path) else {
            continue;
        };
        if non_recursive && !folder.is_empty() {
            let ga = format!("{}/{}", c.group_id.replace('.', "/"), c.artifact_id);
            let gav = format!("{ga}/{}", c.version);
            if folder != ga && folder != gav {
                continue;
            }
        }
        if c.version.ends_with("-SNAPSHOT") {
            out.snapshot_files.push(path.to_string());
        }
        out.artifacts.insert((c.group_id, c.artifact_id));
    }
    out
}

/// `nonRecursive` is off unless `true`/`1`.
fn non_recursive(query: Option<&str>) -> bool {
    parse_query(query).iter().any(|(k, v)| {
        k == "nonRecursive" && matches!(v.as_deref().map(str::trim), Some("true") | Some("1"))
    })
}

/// The token scope a recalculation needs: a deploy's (R14).
const CALC_SCOPE: &str = "write:artifacts";

/// The repository action a recalculation needs: a deploy's (R14).
const CALC_ACTION: &str = "write";

fn calc_refusal(key: &str) -> String {
    format!("You do not have permission to calculate metadata of repository '{key}'")
}

/// The refusal of a recalculation by a credential whose token scope does not
/// allow a deploy (R14). Token scope binds ahead of admin and of any
/// permission target, as on the deploy path; a password/session login
/// (`scopes = None`) and a `*`/`admin` token pass.
pub fn calc_scope_refusal(user: &AuthExtension, key: &str) -> Option<String> {
    (!super::auth::token_allows(user, CALC_SCOPE, None)).then(|| calc_refusal(key))
}

async fn calculate_metadata(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    OriginalUri(uri): OriginalUri,
) -> Response {
    match recalculate(&state, &user, &uri).await {
        Ok(()) => StatusCode::OK.into_response(),
        Err(e) => e.into_response(),
    }
}

async fn recalculate(
    state: &SharedState,
    user: &AuthExtension,
    uri: &axum::http::Uri,
) -> Result<(), ArtifactoryError> {
    let rest = uri.path().strip_prefix(CALC_PREFIX).unwrap_or_default();
    let (key, path) =
        split_target(rest).ok_or_else(|| ArtifactoryError::bad_request("Invalid path"))?;
    let missing = || ArtifactoryError::not_found(format!("Unable to find item: {key}/{path}"));
    let repo = match state.create_repository_service().get_by_key(&key).await {
        Ok(repo) if !repo.key.starts_with("~deleting~") => repo,
        _ => return Err(missing()),
    };
    if !super::auth::may_access_repo(state, user, repo.id, "read").await? {
        return Err(missing());
    }
    if !matches!(
        repo.format,
        RepositoryFormat::Maven | RepositoryFormat::Gradle
    ) || repo.repo_type != RepositoryType::Local
    {
        return Err(ArtifactoryError::bad_request(format!(
            "Repository '{key}' is not a local Maven repository"
        )));
    }
    if let Some(message) = calc_scope_refusal(user, &key) {
        return Err(ArtifactoryError::forbidden(message));
    }
    if !super::auth::may_access_repo(state, user, repo.id, CALC_ACTION).await? {
        return Err(ArtifactoryError::forbidden(calc_refusal(&key)));
    }
    let prefix = if path.is_empty() {
        String::new()
    } else {
        format!("{path}/")
    };
    let paths: Vec<String> = arsenal_store::query_scalar(
        "SELECT path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
         AND (path = $2 OR starts_with(path, $3))",
    )
    .bind(repo.id)
    .bind(&path)
    .bind(&prefix)
    .fetch_all(&state.db)
    .await
    .map_err(|e| crate::error::AppError::Database(e.to_string()))?;
    if paths.is_empty() && !path.is_empty() {
        return Err(missing());
    }
    let targets = metadata_targets(
        &path,
        paths.iter().map(String::as_str),
        non_recursive(uri.query()),
    );
    let location = repo.storage_location();
    for (group, artifact) in &targets.artifacts {
        crate::api::handlers::maven::clear_stored_maven_metadata(
            state,
            repo.id,
            &repo.storage_backend,
            &location,
            group,
            artifact,
        )
        .await;
    }
    for file in &targets.snapshot_files {
        crate::api::handlers::maven::clear_stored_snapshot_version_metadata(
            state,
            repo.id,
            &repo.storage_backend,
            &location,
            file,
        )
        .await;
    }
    Ok(())
}

/// `DELETE` of a verbatim-stored `maven-metadata.xml` in a local Maven
/// repository: the native delete knows only artifact rows and answers 404,
/// so the stored document is removed here (`204`). `None` when `path` is no
/// stored metadata document of a local Maven repository `key`, or the
/// caller may not delete it.
pub(crate) async fn delete_stored_metadata(
    state: &SharedState,
    user: Option<&AuthExtension>,
    grant: &super::security::path_grants::PathGrant,
    key: &str,
    path: &str,
) -> Option<axum::response::Response> {
    use axum::response::IntoResponse;
    let path = path.trim_matches('/');
    if !MavenHandler::is_metadata(path) || path.split('/').any(|s| s == ".." || s.is_empty()) {
        return None;
    }
    let repo = state
        .create_repository_service()
        .get_by_key(key)
        .await
        .ok()?;
    if !matches!(
        repo.format,
        RepositoryFormat::Maven | RepositoryFormat::Gradle
    ) || repo.repo_type != RepositoryType::Local
    {
        return None;
    }
    let paths = [path.to_string()];
    if !super::content::access::may_on_every(
        state,
        user,
        grant,
        repo.id,
        repo.visibility,
        "delete",
        &paths,
    )
    .await
    {
        return None;
    }
    let deleted = crate::api::handlers::maven::delete_stored_metadata_at(
        state,
        repo.id,
        &repo.storage_backend,
        &repo.storage_location(),
        path,
    )
    .await;
    deleted.then(|| axum::http::StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pom(g: &str, a: &str, v: &str) -> Vec<u8> {
        format!(
            "<project><modelVersion>4.0.0</modelVersion><groupId>{g}</groupId>\
             <artifactId>{a}</artifactId><version>{v}</version></project>"
        )
        .into_bytes()
    }

    #[test]
    fn rules_default_to_artifactory_defaults() {
        let r = DeployRules::from_config(&json!({}));
        assert_eq!(
            r,
            DeployRules {
                handle_releases: true,
                handle_snapshots: true,
                pom_checks: true
            }
        );
        let r = DeployRules::from_config(&json!({
            "handleReleases": false, "handleSnapshots": false,
            "suppressPomConsistencyChecks": true
        }));
        assert!(!r.handle_releases && !r.handle_snapshots && !r.pom_checks);
    }

    #[test]
    fn deploy_kind_follows_the_version_folder() {
        assert_eq!(deploy_kind("io/x/a/1.0/a-1.0.jar"), Some(Kind::Release));
        assert_eq!(
            deploy_kind("/io/x/a/1.0-SNAPSHOT/a-1.0-20261120.101010-1.jar"),
            Some(Kind::Snapshot)
        );
        assert_eq!(deploy_kind("io/x/a/maven-metadata.xml"), None);
        assert_eq!(
            deploy_kind("io/x/a/1.0-SNAPSHOT/maven-metadata.xml.sha1"),
            None
        );
        assert_eq!(deploy_kind("a/1.0/a.jar"), None);
        assert_eq!(deploy_kind(""), None);
    }

    #[test]
    fn kind_refusals_honour_the_handling_flags() {
        let snap = "io/x/a/1.0-SNAPSHOT/a-1.0-SNAPSHOT.jar";
        let rel = "io/x/a/1.0/a-1.0.jar";
        let releases_only = DeployRules::from_config(&json!({"handleSnapshots": false}));
        assert!(releases_only.kind_refusal("r", snap).is_some());
        assert!(releases_only.kind_refusal("r", rel).is_none());
        let snapshots_only = DeployRules::from_config(&json!({"handleReleases": false}));
        assert!(snapshots_only
            .kind_refusal("r", rel)
            .unwrap()
            .contains("r:io/x/a"));
        assert!(snapshots_only.kind_refusal("r", snap).is_none());
        assert!(snapshots_only
            .kind_refusal("r", "io/x/a/maven-metadata.xml")
            .is_none());
    }

    #[test]
    fn pom_check_applies_to_poms_only_while_on() {
        let on = DeployRules::from_config(&json!({}));
        let off = DeployRules::from_config(&json!({"suppressPomConsistencyChecks": true}));
        assert!(on.checks_pom("io/x/a/1.0/a-1.0.pom"));
        assert!(!on.checks_pom("io/x/a/1.0/a-1.0.jar"));
        assert!(!off.checks_pom("io/x/a/1.0/a-1.0.pom"));
    }

    #[test]
    fn consistent_poms_pass_and_mismatches_name_the_field() {
        let path = "io/x/a/1.0/a-1.0.pom";
        assert_eq!(pom_refusal(path, &pom("io.x", "a", "1.0")), None);
        let m = pom_refusal(path, &pom("io.x", "other", "1.0")).unwrap();
        assert!(m.contains("artifactId 'other'"), "{m}");
        assert!(pom_refusal(path, &pom("io.y", "a", "1.0"))
            .unwrap()
            .contains("groupId"));
        assert!(pom_refusal(path, &pom("io.x", "a", "2.0"))
            .unwrap()
            .contains("version"));
    }

    #[test]
    fn parent_values_and_expressions_are_honoured() {
        let path = "io/x/a/1.0/a-1.0.pom";
        let inherited = b"<project><parent><groupId>io.x</groupId><artifactId>p</artifactId>\
            <version>1.0</version></parent><artifactId>a</artifactId></project>";
        assert_eq!(pom_refusal(path, inherited), None);
        assert_eq!(pom_refusal(path, &pom("io.x", "a", "${revision}")), None);
        let snap = "io/x/a/1.0-SNAPSHOT/a-1.0-20261120.101010-1.pom";
        assert_eq!(pom_refusal(snap, &pom("io.x", "a", "1.0-SNAPSHOT")), None);
    }

    #[test]
    fn unreadable_poms_are_refused() {
        let m = pom_refusal("io/x/a/1.0/a-1.0.pom", b"not xml <").unwrap();
        assert!(m.starts_with("Failed to read POM"), "{m}");
    }

    #[test]
    fn metadata_targets_collect_artifacts_and_snapshot_files() {
        let paths = [
            "io/x/a/1.0/a-1.0.jar",
            "io/x/a/1.0/a-1.0.pom",
            "io/x/a/maven-metadata.xml",
            "io/x/a/2.0-SNAPSHOT/a-2.0-20261120.101010-1.jar",
            "io/x/b/1.0/b-1.0.jar",
            "not-maven",
        ];
        let t = metadata_targets("io/x", paths, false);
        let ga: Vec<_> = t
            .artifacts
            .iter()
            .map(|(g, a)| format!("{g}:{a}"))
            .collect();
        assert_eq!(ga, ["io.x:a", "io.x:b"]);
        assert_eq!(
            t.snapshot_files,
            ["io/x/a/2.0-SNAPSHOT/a-2.0-20261120.101010-1.jar"]
        );
    }

    #[test]
    fn non_recursive_keeps_only_the_named_artifact_or_version_folder() {
        let paths = ["io/x/a/1.0/a-1.0.jar", "io/x/a/b/1.0/b-1.0.jar"];
        let t = metadata_targets("io/x/a", paths, true);
        assert_eq!(
            t.artifacts.into_iter().collect::<Vec<_>>(),
            [("io.x".to_string(), "a".to_string())]
        );
        let t = metadata_targets("io/x/a/1.0", paths, true);
        assert_eq!(t.artifacts.len(), 1);
        assert!(metadata_targets("io", paths, true).artifacts.is_empty());
        assert_eq!(metadata_targets("io", paths, false).artifacts.len(), 2);
    }

    fn principal(is_admin: bool, scopes: Option<Vec<&str>>) -> AuthExtension {
        let mut p = crate::api::handlers::test_db_helpers::make_auth(uuid::Uuid::new_v4(), "u");
        p.is_admin = is_admin;
        p.scopes = scopes.map(|s| s.into_iter().map(String::from).collect());
        p
    }

    #[test]
    fn calculate_metadata_needs_a_deploy_scope_even_for_admin() {
        for is_admin in [true, false] {
            for narrow in [vec!["read:artifacts"], vec!["delete:artifacts"], vec![]] {
                let m = calc_scope_refusal(&principal(is_admin, Some(narrow.clone())), "r")
                    .unwrap_or_else(|| panic!("{narrow:?} must be refused"));
                assert!(m.contains("'r'"), "{m}");
            }
            for wide in [
                None,
                Some(vec!["write:artifacts"]),
                Some(vec!["read:artifacts", "write:artifacts"]),
                Some(vec!["*"]),
            ] {
                assert_eq!(
                    calc_scope_refusal(&principal(is_admin, wide.clone()), "r"),
                    None,
                    "{wide:?}"
                );
            }
        }
        assert_eq!(CALC_ACTION, "write", "the deploy's repository action");
    }

    #[test]
    fn non_recursive_flag_parses_true_and_one_only() {
        assert!(non_recursive(Some("nonRecursive=true")));
        assert!(non_recursive(Some("x=1&nonRecursive=1")));
        assert!(!non_recursive(Some("nonRecursive=false")));
        assert!(!non_recursive(Some("nonRecursive")));
        assert!(!non_recursive(None));
    }
}
