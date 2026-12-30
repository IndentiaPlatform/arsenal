//! Projection of Nexus repository-view privileges onto the fork's native
//! permission rows (N0.3).
//!
//! The Nexus layer decides `/repository/...` and `/service/rest/...` access
//! with its own privilege engine ([`super::authz`]). The same principals are
//! also served by the native API, the Artifactory layer and `/v2`, which
//! consult the fork's `permissions` table. [`sync`] recomputes, from every
//! principal's effective Nexus permissions, the `permissions` rows the Nexus
//! layer owns (listed in `nexus_permission_grants`) and flushes the native
//! permission cache, so a role change applies everywhere on the next request.
//!
//! The native model is coarser than Nexus's, so the projection only grants
//! what Nexus grants as a whole:
//!
//! | native  | Nexus permission(s) required                         |
//! |---------|------------------------------------------------------|
//! | `read`  | `repository-view:<fmt>:<repo>:read`                  |
//! | `write` | `...:add` **and** `...:edit` (create and overwrite); |
//! |         | raw: `...:edit` alone (raw uploads need only edit)   |
//! | `delete`| `...:delete`                                         |
//!
//! `browse` alone grants nothing natively (Nexus does not let it download).
//! The Nexus content dispatcher still checks the Nexus privilege first.
//!
//! Native administrators are skipped (the native gates admit them anyway);
//! the anonymous user's grants become `principal_type = 'anonymous'` rows,
//! written only while Nexus anonymous access is enabled. A row the native
//! API or the Artifactory layer already owns for the same principal and
//! repository is left alone and not claimed.

use std::collections::BTreeMap;

use arsenal_store::StorePool;
use uuid::Uuid;

use crate::models::repository::RepositoryFormat;
use crate::services::permission_service::{PermissionService, ANONYMOUS_PRINCIPAL_TYPE};

use super::authz::{effective_permissions, PermissionSet, SecurityCatalog, Subject};

/// A native principal a projected row names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Principal {
    User(Uuid),
    Anonymous,
}

impl Principal {
    /// `(principal_type, principal_id)` of the native `permissions` row.
    pub fn columns(self) -> (&'static str, Uuid) {
        match self {
            Self::User(id) => ("user", id),
            Self::Anonymous => (ANONYMOUS_PRINCIPAL_TYPE, Uuid::nil()),
        }
    }
}

/// A repository as the projection sees it.
#[derive(Debug, Clone)]
pub struct RepoRef {
    pub id: Uuid,
    pub key: String,
    /// The Nexus format name ([`super::format`]).
    pub format: String,
}

/// The native actions `perms` grants on one repository, in native order.
pub fn native_actions(perms: &PermissionSet, format: &str, repo: &str) -> Vec<&'static str> {
    // A key that is not a single permission token cannot be named by a
    // repository-view privilege; refuse it rather than mis-parse it.
    if repo.is_empty() || format.is_empty() || [repo, format].iter().any(|s| s.contains([':', ',']))
    {
        return Vec::new();
    }
    let has = |action: &str| {
        perms.permits_str(&format!("nexus:repository-view:{format}:{repo}:{action}"))
    };
    let mut out = Vec::new();
    if has("read") {
        out.push("read");
    }
    // raw stores only through `edit` (the dispatcher's write action for raw,
    // `content::dispatch::view_action`; REQ-NEXUS-SECURITY-023), so `edit`
    // alone is a full write there; elsewhere a write needs both.
    let writes = if format == "raw" {
        has("edit")
    } else {
        has("add") && has("edit")
    };
    if writes {
        out.push("write");
    }
    if has("delete") {
        out.push("delete");
    }
    out
}

/// The rows the Nexus layer should own: every subject's grants on every
/// repository, empty grants omitted.
pub async fn desired_grants(
    catalog: &dyn SecurityCatalog,
    subjects: &[(Principal, Subject)],
    repos: &[RepoRef],
) -> BTreeMap<(Principal, Uuid), Vec<&'static str>> {
    let ambiguous = case_colliding(repos);
    let mut desired = BTreeMap::new();
    for (principal, subject) in subjects {
        let perms = effective_permissions(catalog, subject).await;
        if perms.is_empty() {
            continue;
        }
        for repo in repos {
            // Shiro matches the repository segment case-insensitively, but
            // native keys are case-sensitive: a grant naming `MyRepo` must
            // not also land on a natively created `myrepo`. For keys that
            // collide only a grant covering every repository of the format
            // (a wildcard segment, `*` here) projects.
            let key = if ambiguous.contains(&repo.id) {
                "*"
            } else {
                repo.key.as_str()
            };
            let actions = native_actions(&perms, &repo.format, key);
            if !actions.is_empty() {
                desired.insert((*principal, repo.id), actions);
            }
        }
    }
    desired
}

/// The repositories whose key equals another repository's key of the same
/// format up to ASCII case.
fn case_colliding(repos: &[RepoRef]) -> std::collections::HashSet<Uuid> {
    let mut by_key: std::collections::HashMap<(String, String), Vec<Uuid>> =
        std::collections::HashMap::new();
    for r in repos {
        by_key
            .entry((r.format.to_ascii_lowercase(), r.key.to_ascii_lowercase()))
            .or_default()
            .push(r.id);
    }
    by_key
        .into_values()
        .filter(|ids| ids.len() > 1)
        .flatten()
        .collect()
}

/// Every repository with its Nexus format.
async fn repo_refs(db: &StorePool) -> arsenal_store::Result<Vec<RepoRef>> {
    let rows: Vec<(Uuid, String, RepositoryFormat)> =
        arsenal_store::query_as("SELECT id, key, format FROM repositories ORDER BY key")
            .fetch_all(db)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, key, format)| RepoRef {
            id,
            key,
            format: super::format::of(&format).to_string(),
        })
        .collect())
}

/// The subjects whose grants are projected: every active, non-admin user
/// holding at least one native role, plus the anonymous user (by its Nexus
/// user id) while anonymous access is enabled.
async fn subjects(
    db: &StorePool,
    anonymous_user: Option<&str>,
) -> arsenal_store::Result<Vec<(Principal, Subject)>> {
    let users: Vec<Uuid> = arsenal_store::query_scalar(
        "SELECT DISTINCT u.id FROM users u JOIN user_roles ur ON ur.user_id = u.id \
         WHERE u.is_active AND NOT u.is_admin ORDER BY u.id",
    )
    .fetch_all(db)
    .await?;
    let mut out: Vec<(Principal, Subject)> = users
        .into_iter()
        .map(|user_id| {
            (
                Principal::User(user_id),
                Subject::Native {
                    user_id,
                    is_admin: false,
                },
            )
        })
        .collect();
    if let Some(name) = anonymous_user {
        out.push((Principal::Anonymous, Subject::UserId(name.to_string())));
    }
    Ok(out)
}

/// Recompute the native rows the Nexus layer owns and flush the native
/// permission cache. `anonymous_user` is the Nexus anonymous user id while
/// anonymous access is enabled, `None` otherwise.
pub async fn sync(
    db: &StorePool,
    permissions: &PermissionService,
    catalog: &dyn SecurityCatalog,
    anonymous_user: Option<&str>,
) -> arsenal_store::Result<()> {
    let subjects = subjects(db, anonymous_user).await?;
    let repos = repo_refs(db).await?;
    let desired = desired_grants(catalog, &subjects, &repos).await;

    let mut tx = db.begin().await?;
    arsenal_store::query("SELECT registry_tx_lease(hashtext('nexus_permission_grants'))")
        .execute(&mut *tx)
        .await?;
    arsenal_store::query(
        "DELETE FROM permissions WHERE id IN (SELECT permission_id FROM nexus_permission_grants)",
    )
    .execute(&mut *tx)
    .await?;
    for ((principal, repo_id), actions) in &desired {
        let (ptype, pid) = principal.columns();
        let id: Option<Uuid> = arsenal_store::query_scalar(
            "INSERT INTO permissions (principal_type, principal_id, target_type, target_id, actions) \
             VALUES ($1, $2, 'repository', $3, $4) \
             ON CONFLICT (principal_type, principal_id, target_type, target_id) DO NOTHING \
             RETURNING id",
        )
        .bind(ptype)
        .bind(pid)
        .bind(repo_id)
        .bind(actions)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = id {
            arsenal_store::query("INSERT INTO nexus_permission_grants (permission_id) VALUES ($1)")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    permissions.invalidate_cache();
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use async_trait::async_trait;

    use super::super::authz::{builtin_privilege, builtin_role, Permission, Privilege, RoleDef};
    use super::*;

    fn perms(list: &[&str]) -> PermissionSet {
        let mut set = PermissionSet::default();
        for p in list {
            set.push(Permission::parse(p).unwrap());
        }
        set
    }

    #[test]
    fn read_needs_the_read_action() {
        let p = perms(&["nexus:repository-view:raw:r:read"]);
        assert_eq!(native_actions(&p, "raw", "r"), vec!["read"]);
        assert!(native_actions(&p, "raw", "other").is_empty());
        assert!(native_actions(&p, "npm", "r").is_empty());
    }

    #[test]
    fn browse_alone_grants_nothing() {
        let p = perms(&["nexus:repository-view:raw:r:browse"]);
        assert!(native_actions(&p, "raw", "r").is_empty());
    }

    #[test]
    fn write_needs_add_and_edit() {
        let one = |a: &str| perms(&[&format!("nexus:repository-view:maven2:r:{a}")]);
        assert!(native_actions(&one("add"), "maven2", "r").is_empty());
        assert!(native_actions(&one("edit"), "maven2", "r").is_empty());
        assert_eq!(
            native_actions(&one("add,edit"), "maven2", "r"),
            vec!["write"]
        );
    }

    #[test]
    fn raw_writes_with_edit_alone() {
        let one = |a: &str| perms(&[&format!("nexus:repository-view:raw:r:{a}")]);
        assert!(native_actions(&one("add"), "raw", "r").is_empty());
        assert_eq!(native_actions(&one("edit"), "raw", "r"), vec!["write"]);
        assert_eq!(native_actions(&one("add,edit"), "raw", "r"), vec!["write"]);
    }

    #[test]
    fn wildcards_grant_everything_they_cover() {
        let all = perms(&["nexus:repository-view:*:*:*"]);
        assert_eq!(
            native_actions(&all, "maven2", "releases"),
            vec!["read", "write", "delete"]
        );
        assert_eq!(
            native_actions(&perms(&["nexus:*"]), "raw", "x"),
            vec!["read", "write", "delete"]
        );
        let fmt = perms(&["nexus:repository-view:npm:*:read,delete"]);
        assert_eq!(native_actions(&fmt, "npm", "a"), vec!["read", "delete"]);
        assert!(native_actions(&fmt, "raw", "a").is_empty());
    }

    #[test]
    fn admin_and_selector_permissions_do_not_project() {
        let p = perms(&[
            "nexus:repository-admin:raw:r:*",
            "nexus:repository-content-selector:s:raw:r:read",
        ]);
        assert!(native_actions(&p, "raw", "r").is_empty());
    }

    #[test]
    fn keys_that_are_not_one_token_are_refused() {
        let p = perms(&["nexus:*"]);
        assert!(native_actions(&p, "raw", "a,b").is_empty());
        assert!(native_actions(&p, "raw", "a:b").is_empty());
        assert!(native_actions(&p, "raw", "").is_empty());
    }

    #[test]
    fn repository_matching_is_case_insensitive_like_shiro() {
        let p = perms(&["nexus:repository-view:raw:MyRepo:read"]);
        assert_eq!(native_actions(&p, "raw", "myrepo"), vec!["read"]);
    }

    #[test]
    fn case_colliding_keys_project_only_wildcard_grants() {
        let repo = |key: &str| RepoRef {
            id: Uuid::new_v4(),
            key: key.into(),
            format: "raw".into(),
        };
        let repos = vec![repo("MyRepo"), repo("myrepo"), repo("other")];
        let amb = case_colliding(&repos);
        assert!(amb.contains(&repos[0].id) && amb.contains(&repos[1].id));
        assert!(!amb.contains(&repos[2].id));
        // A literal grant cannot tell the two apart; a wildcard can.
        let literal = perms(&["nexus:repository-view:raw:MyRepo:read"]);
        assert!(native_actions(&literal, "raw", "*").is_empty());
        let wild = perms(&["nexus:repository-view:raw:*:read"]);
        assert_eq!(native_actions(&wild, "raw", "*"), vec!["read"]);
    }

    #[test]
    fn principal_columns() {
        let id = Uuid::new_v4();
        assert_eq!(Principal::User(id).columns(), ("user", id));
        assert_eq!(
            Principal::Anonymous.columns(),
            (ANONYMOUS_PRINCIPAL_TYPE, Uuid::nil())
        );
    }

    struct Mem {
        users: HashMap<String, Vec<String>>,
        roles: HashMap<String, RoleDef>,
        privileges: HashMap<String, Privilege>,
    }

    #[async_trait]
    impl SecurityCatalog for Mem {
        async fn subject_roles(&self, s: &Subject) -> Vec<String> {
            match s {
                Subject::UserId(u) => self.users.get(u).cloned().unwrap_or_default(),
                Subject::Native { user_id, .. } => self
                    .users
                    .get(&user_id.to_string())
                    .cloned()
                    .unwrap_or_default(),
            }
        }
        async fn role(&self, id: &str) -> Option<RoleDef> {
            self.roles.get(id).cloned().or_else(|| builtin_role(id))
        }
        async fn privilege(&self, name: &str) -> Option<Privilege> {
            self.privileges
                .get(name)
                .cloned()
                .or_else(|| builtin_privilege(name))
        }
    }

    #[tokio::test]
    async fn desired_grants_follow_nested_roles_and_skip_empty_subjects() {
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let catalog = Mem {
            users: HashMap::from([
                (alice.to_string(), vec!["deployer".to_string()]),
                ("anonymous".to_string(), vec!["nx-anonymous".to_string()]),
            ]),
            roles: HashMap::from([
                (
                    "deployer".to_string(),
                    RoleDef {
                        privileges: vec!["nx-repository-view-raw-r1-add".into()],
                        roles: vec!["reader".into()],
                    },
                ),
                (
                    "reader".to_string(),
                    RoleDef {
                        privileges: vec![
                            "nx-repository-view-raw-r1-read".into(),
                            "nx-repository-view-raw-r1-edit".into(),
                        ],
                        roles: vec![],
                    },
                ),
            ]),
            privileges: HashMap::new(),
        };
        let r1 = RepoRef {
            id: Uuid::new_v4(),
            key: "r1".into(),
            format: "raw".into(),
        };
        let r2 = RepoRef {
            id: Uuid::new_v4(),
            key: "r2".into(),
            format: "npm".into(),
        };
        let subjects = vec![
            (
                Principal::User(alice),
                Subject::Native {
                    user_id: alice,
                    is_admin: false,
                },
            ),
            (
                Principal::User(bob),
                Subject::Native {
                    user_id: bob,
                    is_admin: false,
                },
            ),
            (Principal::Anonymous, Subject::UserId("anonymous".into())),
        ];
        let desired = desired_grants(&catalog, &subjects, &[r1.clone(), r2.clone()]).await;
        let expected: BTreeMap<(Principal, Uuid), Vec<&str>> = BTreeMap::from([
            ((Principal::User(alice), r1.id), vec!["read", "write"]),
            ((Principal::Anonymous, r1.id), vec!["read"]),
            ((Principal::Anonymous, r2.id), vec!["read"]),
        ]);
        assert_eq!(desired, expected);
    }

    #[tokio::test]
    async fn sync_writes_claims_and_replaces_its_own_rows() {
        let Some(iso) = crate::testing::try_isolated_pool().await else {
            return;
        };
        let db = iso.pool.clone();
        let user: Uuid = arsenal_store::query_scalar(
            "INSERT INTO users (username, email, auth_provider) \
             VALUES ('nx-proj', 'nx-proj@example.test', 'local') RETURNING id",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        let role: Uuid = arsenal_store::query_scalar(
            "INSERT INTO roles (name, description, permissions) \
             VALUES ('nx-proj-role', '', '{}') RETURNING id",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        arsenal_store::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
            .bind(user)
            .bind(role)
            .execute(&db)
            .await
            .unwrap();
        let repo: Uuid = arsenal_store::query_scalar(
            "INSERT INTO repositories (key, name, format, repo_type, storage_path) \
             VALUES ('nx-proj-raw', 'nx-proj-raw', 'generic', 'local', '/tmp/nx-proj-raw') \
             RETURNING id",
        )
        .fetch_one(&db)
        .await
        .unwrap();

        let catalog = |privs: Vec<String>| Mem {
            users: HashMap::from([(user.to_string(), vec!["nx-proj-role".to_string()])]),
            roles: HashMap::from([(
                "nx-proj-role".to_string(),
                RoleDef {
                    privileges: privs,
                    roles: vec![],
                },
            )]),
            privileges: HashMap::new(),
        };
        let svc = PermissionService::new(db.clone());
        let actions = || async {
            arsenal_store::query_scalar::<_, Vec<String>>(
                "SELECT p.actions FROM permissions p \
                 JOIN nexus_permission_grants g ON g.permission_id = p.id \
                 WHERE p.principal_type = 'user' AND p.principal_id = $1 AND p.target_id = $2",
            )
            .bind(user)
            .bind(repo)
            .fetch_optional(&db)
            .await
            .unwrap()
        };

        sync(
            &db,
            &svc,
            &catalog(vec!["nx-repository-view-raw-nx-proj-raw-*".into()]),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            actions().await,
            Some(vec!["read".into(), "write".into(), "delete".into()])
        );

        sync(
            &db,
            &svc,
            &catalog(vec!["nx-repository-view-raw-nx-proj-raw-read".into()]),
            None,
        )
        .await
        .unwrap();
        assert_eq!(actions().await, Some(vec!["read".into()]));

        sync(&db, &svc, &catalog(vec![]), None).await.unwrap();
        assert_eq!(actions().await, None);
        let left: i64 = arsenal_store::query_scalar("SELECT count(*) FROM nexus_permission_grants")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }
}
