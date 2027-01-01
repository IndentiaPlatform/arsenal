//! Access-token scopes beyond `applied-permissions/{user,admin,groups}`
//! (plan task 4.1, REQ-ACCESS-008, 057). [`crate::compat::access_tokens`]
//! delegates every scope part it does not know to [`parse_extra`] and the
//! ceiling of such a scope to [`ceiling`].
//!
//! - `system:identities:r`: read users and groups. The token's action
//!   ceiling is that one scope and its repository allow-list is empty, so it
//!   carries no repository rights at all; only an instance-wide admin may
//!   mint it (it lets a non-admin read every identity).
//! - `applied-permissions/roles:<project>:<role>[,<role>]`: the subject must
//!   hold every named role in the project (directly or through a group).
//!   The allow-list is the project's repositories whose environments one of
//!   the roles covers, and the action ceiling is the actions those roles hold
//!   on *every* one of them ([`group_ceiling`]): exact or narrower, never
//!   wider, and the native grants still apply inside it.
//!
//! Anything else stays `400 Unsupported scope`.

use std::collections::BTreeSet;

use arsenal_store::StorePool;
use serde_json::Value;
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::compat::access_tokens::group_ceiling;
use crate::compat::error::ArtifactoryError;
use crate::error::AppError;

use super::common::IDENTITIES_READ;
use super::project_repos::environment_names;

const ROLES_PREFIX: &str = "applied-permissions/roles:";

/// The environment a project repository without one belongs to.
const DEFAULT_ENVIRONMENT: &str = "DEV";

/// A scope [`crate::compat::access_tokens::parse_access_scope`] delegates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtraScope {
    /// `system:identities:r`.
    IdentitiesRead,
    /// `applied-permissions/roles:<project>:<role>[,<role>]`.
    ProjectRoles { project: String, roles: Vec<String> },
}

/// Parse one scope part; `None` when it is not one of the extra scopes.
pub fn parse_extra(part: &str) -> Option<Result<ExtraScope, ArtifactoryError>> {
    if part == IDENTITIES_READ {
        return Some(Ok(ExtraScope::IdentitiesRead));
    }
    let rest = part.strip_prefix(ROLES_PREFIX)?;
    Some(parse_roles(rest))
}

fn parse_roles(rest: &str) -> Result<ExtraScope, ArtifactoryError> {
    let bad = || ArtifactoryError::bad_request(format!("Invalid scope: {ROLES_PREFIX}{rest}"));
    let (project, list) = rest.split_once(':').ok_or_else(bad)?;
    let project = project.trim();
    let roles: Vec<String> = list
        .split(',')
        .map(|r| r.trim().trim_matches('"').trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    if project.is_empty() || roles.is_empty() {
        return Err(bad());
    }
    Ok(ExtraScope::ProjectRoles {
        project: project.to_string(),
        roles,
    })
}

/// Whether minting `scope` needs an instance-wide admin.
pub fn needs_admin(scope: &ExtraScope) -> bool {
    matches!(scope, ExtraScope::IdentitiesRead)
}

/// Native repository actions (`read`, `write`, `delete`) of Access role
/// actions; annotate, build and application actions map to nothing.
pub fn native_actions(role_actions: &[String]) -> BTreeSet<String> {
    role_actions
        .iter()
        .filter_map(|a| match a.as_str() {
            "READ_REPOSITORY" => Some("read"),
            "DEPLOY_CACHE_REPOSITORY" => Some("write"),
            "DELETE_OVERWRITE_REPOSITORY" => Some("delete"),
            _ => None,
        })
        .map(str::to_string)
        .collect()
}

/// `(repo, native actions)` rows: for each repository, the actions of the
/// roles whose environments cover one of the repository's environments.
pub fn role_rows(
    repos: &[(Uuid, Vec<String>)],
    roles: &[(Vec<String>, Vec<String>)],
) -> Vec<(Uuid, Vec<String>)> {
    let mut rows = Vec::new();
    for (repo, envs) in repos {
        let envs: Vec<&str> = if envs.is_empty() {
            vec![DEFAULT_ENVIRONMENT]
        } else {
            envs.iter().map(String::as_str).collect()
        };
        let mut actions = BTreeSet::new();
        for (role_envs, role_actions) in roles {
            if role_envs.iter().any(|e| envs.contains(&e.as_str())) {
                actions.extend(native_actions(role_actions));
            }
        }
        if !actions.is_empty() {
            rows.push((*repo, actions.into_iter().collect()));
        }
    }
    rows
}

/// The roles that are not in `held`.
pub fn missing_roles<'a>(wanted: &'a [String], held: &BTreeSet<String>) -> Vec<&'a str> {
    wanted
        .iter()
        .filter(|r| !held.contains(r.as_str()))
        .map(String::as_str)
        .collect()
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    AppError::Database(e.to_string()).into()
}

/// The `(scopes, repository allow-list)` ceiling of `scope` for a token of
/// `subject`, minted by `caller`.
pub async fn ceiling(
    db: &StorePool,
    caller: &AuthExtension,
    subject: Uuid,
    scope: &ExtraScope,
) -> Result<(Vec<String>, Vec<Uuid>), ArtifactoryError> {
    if needs_admin(scope) && !crate::compat::auth::is_unscoped_admin(caller) {
        return Err(ArtifactoryError::forbidden(format!(
            "Only an admin may create a token with scope {IDENTITIES_READ}"
        )));
    }
    match scope {
        ExtraScope::IdentitiesRead => Ok((vec![IDENTITIES_READ.to_string()], Vec::new())),
        ExtraScope::ProjectRoles { project, roles } => {
            project_roles_ceiling(db, subject, project, roles).await
        }
    }
}

async fn project_roles_ceiling(
    db: &StorePool,
    subject: Uuid,
    project: &str,
    roles: &[String],
) -> Result<(Vec<String>, Vec<Uuid>), ArtifactoryError> {
    let project_id: Uuid = arsenal_store::query_scalar("SELECT id FROM projects WHERE key = $1")
        .bind(project)
        .fetch_optional(db)
        .await
        .map_err(db_err)?
        .ok_or_else(|| {
            ArtifactoryError::bad_request(format!("Project {project} does not exist"))
        })?;
    let held: Vec<Vec<String>> = arsenal_store::query_scalar(
        "SELECT m.roles FROM compat_ax_project_members m WHERE m.project_id = $1 \
           AND (m.user_id = $2 OR m.group_id IN \
                (SELECT group_id FROM user_group_members WHERE user_id = $2))",
    )
    .bind(project_id)
    .bind(subject)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let held: BTreeSet<String> = held.into_iter().flatten().collect();
    let missing = missing_roles(roles, &held);
    if !missing.is_empty() {
        return Err(ArtifactoryError::forbidden(format!(
            "User does not hold role(s) {} in project {project}",
            missing.join(", ")
        )));
    }
    // The project's own roles and the global ones (a project role never
    // shares a global role's name). A member role that no longer exists
    // grants nothing.
    let defs: Vec<(Vec<String>, Vec<String>)> = arsenal_store::query_as(
        "SELECT environments, actions FROM compat_ax_roles \
         WHERE name = ANY($2) AND (project_id = $1 OR project_id IS NULL)",
    )
    .bind(project_id)
    .bind(roles)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let repos: Vec<(Uuid, Option<Value>)> = arsenal_store::query_as(
        "SELECT r.id, c.config -> 'environments' FROM repositories r \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.project_id = $1 AND r.key NOT LIKE '~%'",
    )
    .bind(project_id)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let repos: Vec<(Uuid, Vec<String>)> = repos
        .into_iter()
        .map(|(id, envs)| (id, environment_names(envs.as_ref())))
        .collect();
    Ok(group_ceiling(&role_rows(&repos, &defs)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_the_identity_and_project_role_scopes() {
        assert_eq!(
            parse_extra("system:identities:r").unwrap().unwrap(),
            ExtraScope::IdentitiesRead
        );
        assert_eq!(
            parse_extra("applied-permissions/roles:p1:Developer, Viewer")
                .unwrap()
                .unwrap(),
            ExtraScope::ProjectRoles {
                project: "p1".into(),
                roles: s(&["Developer", "Viewer"]),
            }
        );
        for bad in [
            "applied-permissions/roles:p1",
            "applied-permissions/roles::Developer",
            "applied-permissions/roles:p1:",
        ] {
            assert!(parse_extra(bad).unwrap().is_err(), "{bad}");
        }
        for unknown in [
            "system:identities:w",
            "system:*",
            "applied-permissions/rolesx",
        ] {
            assert!(parse_extra(unknown).is_none(), "{unknown}");
        }
    }

    #[test]
    fn only_the_identity_scope_needs_an_admin() {
        assert!(needs_admin(&ExtraScope::IdentitiesRead));
        assert!(!needs_admin(&ExtraScope::ProjectRoles {
            project: "p".into(),
            roles: s(&["Viewer"]),
        }));
    }

    #[test]
    fn role_actions_map_to_repository_actions_only() {
        let all = s(&[
            "READ_REPOSITORY",
            "ANNOTATE_REPOSITORY",
            "DEPLOY_CACHE_REPOSITORY",
            "DELETE_OVERWRITE_REPOSITORY",
            "READ_BUILD",
            "DEPLOY_BUILD",
        ]);
        assert_eq!(
            native_actions(&all).into_iter().collect::<Vec<_>>(),
            ["delete", "read", "write"]
        );
        assert!(native_actions(&s(&["READ_BUILD", "ANNOTATE_REPOSITORY"])).is_empty());
    }

    #[test]
    fn roles_apply_only_to_repositories_in_their_environments() {
        let dev = Uuid::new_v4();
        let prod = Uuid::new_v4();
        let none = Uuid::new_v4();
        let repos = vec![(dev, s(&["DEV"])), (prod, s(&["PROD"])), (none, Vec::new())];
        let developer = (
            s(&["DEV"]),
            s(&["READ_REPOSITORY", "DEPLOY_CACHE_REPOSITORY"]),
        );
        let rows = role_rows(&repos, std::slice::from_ref(&developer));
        assert_eq!(
            rows,
            vec![(dev, s(&["read", "write"])), (none, s(&["read", "write"]))]
        );
        let (scopes, allowed) = group_ceiling(&rows);
        assert!(!allowed.contains(&prod), "a PROD repository stays outside");
        assert!(scopes.contains(&"write:artifacts".to_string()));
        assert!(!scopes.contains(&"delete:artifacts".to_string()));
        // A viewer on both environments reads PROD too, and only reads.
        let viewer = (s(&["DEV", "PROD"]), s(&["READ_REPOSITORY"]));
        let (scopes, allowed) = group_ceiling(&role_rows(&repos, &[viewer]));
        assert_eq!(allowed.len(), 3);
        assert_eq!(scopes, s(&["read:artifacts", "read:repositories"]));
    }

    #[test]
    fn roles_without_repository_actions_grant_nothing() {
        let repos = vec![(Uuid::new_v4(), s(&["DEV"]))];
        let rows = role_rows(&repos, &[(s(&["DEV"]), s(&["READ_BUILD"]))]);
        assert!(rows.is_empty());
        let (scopes, allowed) = group_ceiling(&rows);
        assert!(scopes.is_empty() && allowed.is_empty());
    }

    #[test]
    fn every_requested_role_must_be_held() {
        let held: BTreeSet<String> = s(&["Developer"]).into_iter().collect();
        assert!(missing_roles(&s(&["Developer"]), &held).is_empty());
        assert_eq!(
            missing_roles(&s(&["Developer", "Project Admin"]), &held),
            ["Project Admin"]
        );
    }
}
