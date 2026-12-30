//! Access project members as native grants (plan task 4.1, REQ-ACCESS-057).
//!
//! An Access member (`compat_ax_project_members`) becomes native
//! `permissions` rows derived from the repository actions of its roles:
//!
//! | role action | native action |
//! |---|---|
//! | `READ_REPOSITORY` | `read` |
//! | `ANNOTATE_REPOSITORY` | `annotate` |
//! | `DEPLOY_CACHE_REPOSITORY` | `write` |
//! | `DELETE_OVERWRITE_REPOSITORY` | `delete` |
//!
//! Build, release-bundle and application actions have no native repository
//! action and map to nothing; `admin` is never derived (project
//! administration stays with the native grant API).
//!
//! **Environments.** A role whose environments cover every environment the
//! project can hold (the global ones and the project's own) is granted on the
//! project (`target_type = 'project'`, inherited by every repository, also
//! future ones). Any other role is granted only on the project repositories
//! that sit in one of its environments (`target_type = 'repository'`), so a
//! `DEV` role never reaches a `PROD` repository. Moving a repository into or
//! out of the project, or changing its environments, re-syncs the project
//! ([`resync_repository`]).
//!
//! **Ownership.** The compat layer shares the native rows with the native
//! grant API, so `compat_ax_member_grants` records, per native row, the
//! actions the compat layer *added* (those the row did not already hold).
//! A sync only ever adds or removes those: a native grant keeps its own
//! actions (a native project admin keeps `admin`), and revoking an Access
//! member never deletes what a native admin granted. When a native row the
//! compat layer contributed to is gone (a native admin removed the member),
//! the Access member is removed too instead of being granted again. Every
//! sync runs in one transaction.

use std::collections::{BTreeMap, BTreeSet};

use arsenal_store::{StoreConnection, StorePool};
use serde_json::Value;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::error::AccessError;
use crate::error::AppError;

use super::project_repos::environment_names;

type AccessResult<T> = Result<T, AccessError>;

/// A native grant target: `("project" | "repository", id)`.
pub type Target = (&'static str, Uuid);

/// The environment a project repository without one belongs to.
const DEFAULT_ENVIRONMENT: &str = "DEV";

fn db_err(e: arsenal_store::Error) -> AccessError {
    tracing::error!(error = %e, "access member grants: database error");
    AppError::Database("database error while updating project member grants".into()).into()
}

/// The native repository actions of a set of Access role actions.
pub fn native_member_actions<'a>(
    role_actions: impl IntoIterator<Item = &'a String>,
) -> Vec<String> {
    let set: BTreeSet<&str> = role_actions
        .into_iter()
        .filter_map(|a| match a.as_str() {
            "READ_REPOSITORY" => Some("read"),
            "ANNOTATE_REPOSITORY" => Some("annotate"),
            "DEPLOY_CACHE_REPOSITORY" => Some("write"),
            "DELETE_OVERWRITE_REPOSITORY" => Some("delete"),
            _ => None,
        })
        .collect();
    set.into_iter().map(str::to_string).collect()
}

/// `(principal_type, principal_id)` of a member row.
fn principal(user_id: Option<Uuid>, group_id: Option<Uuid>) -> Option<(&'static str, Uuid)> {
    match (user_id, group_id) {
        (Some(u), None) => Some(("user", u)),
        (None, Some(g)) => Some(("group", g)),
        _ => None,
    }
}

/// The native grants one member should hold.
///
/// `project_envs`: every environment the project can hold; `repos`: the
/// project's repositories with their environments; `roles`: the member's
/// roles as `(environments, actions)`. A role covering all of
/// `project_envs` is granted on the project; any other only on the
/// repositories in one of its environments (a repository without an
/// environment is in `DEV`). Repository rows never repeat an action the
/// project row already grants.
pub fn desired_grants(
    project_id: Uuid,
    project_envs: &BTreeSet<String>,
    repos: &[(Uuid, Vec<String>)],
    roles: &[(Vec<String>, Vec<String>)],
) -> BTreeMap<Target, BTreeSet<String>> {
    let mut project: BTreeSet<String> = BTreeSet::new();
    let mut per_repo: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
    for (role_envs, role_actions) in roles {
        let actions = native_member_actions(role_actions);
        if actions.is_empty() {
            continue;
        }
        let covers_all = project_envs.iter().all(|e| role_envs.contains(e));
        if covers_all {
            project.extend(actions);
            continue;
        }
        for (repo, envs) in repos {
            let in_role_env = if envs.is_empty() {
                role_envs.iter().any(|e| e == DEFAULT_ENVIRONMENT)
            } else {
                envs.iter().any(|e| role_envs.contains(e))
            };
            if in_role_env {
                per_repo
                    .entry(*repo)
                    .or_default()
                    .extend(actions.iter().cloned());
            }
        }
    }
    let mut out = BTreeMap::new();
    for (repo, actions) in per_repo {
        let rest: BTreeSet<String> = actions.difference(&project).cloned().collect();
        if !rest.is_empty() {
            out.insert(("repository", repo), rest);
        }
    }
    if !project.is_empty() {
        out.insert(("project", project_id), project);
    }
    out
}

/// Merge one native row: `native` is what the row holds now (empty when it
/// does not exist), `added` what the compat layer added earlier, `desired`
/// what the compat layer wants now. Returns `(row actions, compat-added
/// actions)`: the native-owned part is kept as it is.
pub fn merge_row(
    native: &BTreeSet<String>,
    added: &BTreeSet<String>,
    desired: &BTreeSet<String>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let own: BTreeSet<String> = native.difference(added).cloned().collect();
    let row: BTreeSet<String> = own.union(desired).cloned().collect();
    let new_added: BTreeSet<String> = desired.difference(&own).cloned().collect();
    (row, new_added)
}

/// Whether a native admin removed a grant the compat layer contributed to
/// and still wants: the member was removed natively.
pub fn removed_natively(
    previous: &BTreeMap<Target, BTreeSet<String>>,
    present: &BTreeSet<Target>,
    desired: &BTreeMap<Target, BTreeSet<String>>,
) -> bool {
    previous
        .iter()
        .any(|(t, added)| !added.is_empty() && desired.contains_key(t) && !present.contains(t))
}

/// The compat-added actions of one principal in one project.
async fn previous_grants(
    tx: &mut StoreConnection,
    project_id: Uuid,
    (ptype, pid): (&'static str, Uuid),
) -> AccessResult<BTreeMap<Target, BTreeSet<String>>> {
    let rows: Vec<(String, Uuid, Vec<String>)> = arsenal_store::query_as(
        "SELECT target_type, target_id, added FROM compat_ax_member_grants \
         WHERE project_id = $1 AND principal_type = $2 AND principal_id = $3 FOR UPDATE",
    )
    .bind(project_id)
    .bind(ptype)
    .bind(pid)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    Ok(rows
        .into_iter()
        .filter_map(|(tt, tid, added)| {
            let tt: &'static str = match tt.as_str() {
                "project" => "project",
                "repository" => "repository",
                _ => return None,
            };
            Some(((tt, tid), added.into_iter().collect()))
        })
        .collect())
}

/// The native row's actions, `None` when it does not exist.
async fn native_row(
    tx: &mut StoreConnection,
    (ptype, pid): (&'static str, Uuid),
    (tt, tid): Target,
) -> AccessResult<Option<BTreeSet<String>>> {
    let row: Option<Vec<String>> = arsenal_store::query_scalar(
        "SELECT actions FROM permissions WHERE principal_type = $1 AND principal_id = $2 \
           AND target_type = $3 AND target_id = $4 FOR UPDATE",
    )
    .bind(ptype)
    .bind(pid)
    .bind(tt)
    .bind(tid)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    Ok(row.map(|a| a.into_iter().collect()))
}

/// Write one native row and its ownership record.
async fn write_row(
    tx: &mut StoreConnection,
    project_id: Uuid,
    who: (&'static str, Uuid),
    target: Target,
    native: Option<&BTreeSet<String>>,
    row: &BTreeSet<String>,
    added: &BTreeSet<String>,
) -> AccessResult<()> {
    let (ptype, pid) = who;
    let (tt, tid) = target;
    let row_v: Vec<String> = row.iter().cloned().collect();
    if row.is_empty() {
        if native.is_some() {
            arsenal_store::query(
                "DELETE FROM permissions WHERE principal_type = $1 AND principal_id = $2 \
                   AND target_type = $3 AND target_id = $4",
            )
            .bind(ptype)
            .bind(pid)
            .bind(tt)
            .bind(tid)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
    } else if native != Some(row) {
        arsenal_store::query(
            "INSERT INTO permissions (principal_type, principal_id, target_type, target_id, actions) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (principal_type, principal_id, target_type, target_id) \
             DO UPDATE SET actions = EXCLUDED.actions, updated_at = now()",
        )
        .bind(ptype)
        .bind(pid)
        .bind(tt)
        .bind(tid)
        .bind(&row_v)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    }
    if added.is_empty() {
        arsenal_store::query(
            "DELETE FROM compat_ax_member_grants WHERE project_id = $1 AND principal_type = $2 \
               AND principal_id = $3 AND target_type = $4 AND target_id = $5",
        )
        .bind(project_id)
        .bind(ptype)
        .bind(pid)
        .bind(tt)
        .bind(tid)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    } else {
        let added_v: Vec<String> = added.iter().cloned().collect();
        arsenal_store::query(
            "INSERT INTO compat_ax_member_grants \
               (project_id, principal_type, principal_id, target_type, target_id, added) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             ON CONFLICT (project_id, principal_type, principal_id, target_type, target_id) \
             DO UPDATE SET added = EXCLUDED.added, updated_at = now()",
        )
        .bind(project_id)
        .bind(ptype)
        .bind(pid)
        .bind(tt)
        .bind(tid)
        .bind(&added_v)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    }
    Ok(())
}

/// Bring one principal's compat-added grants in `project_id` to `desired`.
/// Returns `false` (and writes nothing) when a native admin removed the
/// member: see [`removed_natively`].
async fn apply(
    tx: &mut StoreConnection,
    project_id: Uuid,
    who: (&'static str, Uuid),
    desired: &BTreeMap<Target, BTreeSet<String>>,
) -> AccessResult<bool> {
    let previous = previous_grants(tx, project_id, who).await?;
    let targets: BTreeSet<Target> = previous.keys().chain(desired.keys()).copied().collect();
    let mut natives = BTreeMap::new();
    for t in &targets {
        if let Some(n) = native_row(tx, who, *t).await? {
            natives.insert(*t, n);
        }
    }
    let present: BTreeSet<Target> = natives.keys().copied().collect();
    if removed_natively(&previous, &present, desired) {
        return Ok(false);
    }
    let empty = BTreeSet::new();
    for t in targets {
        let native = natives.get(&t);
        let (row, added) = merge_row(
            native.unwrap_or(&empty),
            previous.get(&t).unwrap_or(&empty),
            desired.get(&t).unwrap_or(&empty),
        );
        write_row(tx, project_id, who, t, native, &row, &added).await?;
    }
    Ok(true)
}

/// Remove every compat-added grant of one principal in `project_id`.
async fn revoke_in(
    tx: &mut StoreConnection,
    project_id: Uuid,
    who: (&'static str, Uuid),
) -> AccessResult<()> {
    // With nothing desired, `apply` never reports a native removal.
    apply(tx, project_id, who, &BTreeMap::new())
        .await
        .map(|_| ())
}

/// Drop the compat-added native grants of one principal (the native grant
/// API's own actions stay).
pub async fn revoke(
    db: &StorePool,
    project_id: Uuid,
    user_id: Option<Uuid>,
    group_id: Option<Uuid>,
) -> AccessResult<()> {
    let Some(who) = principal(user_id, group_id) else {
        return Ok(());
    };
    let mut tx = db.begin().await.map_err(db_err)?;
    revoke_in(&mut tx, project_id, who).await?;
    tx.commit().await.map_err(db_err)
}

/// Every environment `project_id` can hold.
async fn project_environments(
    tx: &mut StoreConnection,
    project_id: Uuid,
) -> AccessResult<BTreeSet<String>> {
    let envs: Vec<String> = arsenal_store::query_scalar(
        "SELECT name FROM compat_ax_environments WHERE project_id IS NULL OR project_id = $1",
    )
    .bind(project_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    Ok(envs.into_iter().collect())
}

/// The project's repositories with their environments.
async fn project_repositories(
    tx: &mut StoreConnection,
    project_id: Uuid,
) -> AccessResult<Vec<(Uuid, Vec<String>)>> {
    let repos: Vec<(Uuid, Option<Value>)> = arsenal_store::query_as(
        "SELECT r.id, c.config -> 'environments' FROM repositories r \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.project_id = $1 AND r.key NOT LIKE '~%'",
    )
    .bind(project_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    Ok(repos
        .into_iter()
        .map(|(id, envs)| (id, environment_names(envs.as_ref())))
        .collect())
}

/// Rewrite the native grants of every Access member of `project_id`, and
/// drop the compat-added grants of principals that are no longer members.
async fn sync_project_in(tx: &mut StoreConnection, project_id: Uuid) -> AccessResult<()> {
    type MemberRow = (Uuid, Option<Uuid>, Option<Uuid>, Vec<String>);
    let members: Vec<MemberRow> = arsenal_store::query_as(
        "SELECT id, user_id, group_id, roles FROM compat_ax_project_members \
         WHERE project_id = $1 FOR UPDATE",
    )
    .bind(project_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    let envs = project_environments(tx, project_id).await?;
    let repos = project_repositories(tx, project_id).await?;
    let mut seen: BTreeSet<(&'static str, Uuid)> = BTreeSet::new();
    for (member_id, user_id, group_id, roles) in members {
        let Some(who) = principal(user_id, group_id) else {
            continue;
        };
        seen.insert(who);
        let defs: Vec<(Vec<String>, Vec<String>)> = arsenal_store::query_as(
            "SELECT environments, actions FROM compat_ax_roles \
             WHERE name = ANY($2) AND (project_id = $1 OR project_id IS NULL)",
        )
        .bind(project_id)
        .bind(&roles)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_err)?;
        let desired = desired_grants(project_id, &envs, &repos, &defs);
        if !apply(tx, project_id, who, &desired).await? {
            // A native admin removed the member: so does Access.
            arsenal_store::query("DELETE FROM compat_ax_project_members WHERE id = $1")
                .bind(member_id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            revoke_in(tx, project_id, who).await?;
        }
    }
    let stale: Vec<(String, Uuid)> = arsenal_store::query_as(
        "SELECT DISTINCT principal_type, principal_id FROM compat_ax_member_grants \
         WHERE project_id = $1",
    )
    .bind(project_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    for (ptype, pid) in stale {
        let ptype: &'static str = match ptype.as_str() {
            "user" => "user",
            "group" => "group",
            _ => continue,
        };
        if !seen.contains(&(ptype, pid)) {
            revoke_in(tx, project_id, (ptype, pid)).await?;
        }
    }
    Ok(())
}

/// Rewrite the native grants of every Access member of `project_id`, in one
/// transaction.
pub async fn sync_project(db: &StorePool, project_id: Uuid) -> AccessResult<()> {
    let mut tx = db.begin().await.map_err(db_err)?;
    sync_project_in(&mut tx, project_id).await?;
    tx.commit().await.map_err(db_err)
}

/// Rewrite the native grants of every project that has Access members (a
/// global role changed), in one transaction.
pub async fn sync_all(db: &StorePool) -> AccessResult<()> {
    let mut tx = db.begin().await.map_err(db_err)?;
    let projects: Vec<Uuid> = arsenal_store::query_scalar(
        "SELECT project_id FROM compat_ax_project_members \
         UNION SELECT project_id FROM compat_ax_member_grants",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    for project_id in projects {
        sync_project_in(&mut tx, project_id).await?;
    }
    tx.commit().await.map_err(db_err)
}

/// A repository moved between projects or changed environments: re-sync
/// every project it was or is in, and drop the permission cache.
pub async fn resync_repository(
    state: &SharedState,
    projects: impl IntoIterator<Item = Option<Uuid>>,
) -> AccessResult<()> {
    let projects: BTreeSet<Uuid> = projects.into_iter().flatten().collect();
    if projects.is_empty() {
        return Ok(());
    }
    let mut tx = state.db.begin().await.map_err(db_err)?;
    for p in projects {
        sync_project_in(&mut tx, p).await?;
    }
    tx.commit().await.map_err(db_err)?;
    invalidate(state);
    Ok(())
}

/// Drop the permission cache after the native grants changed.
pub fn invalidate(state: &SharedState) {
    state.permission_service.invalidate_cache();
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn role_actions_map_to_native_repository_actions() {
        let developer = s(&[
            "READ_REPOSITORY",
            "ANNOTATE_REPOSITORY",
            "DEPLOY_CACHE_REPOSITORY",
            "DELETE_OVERWRITE_REPOSITORY",
            "READ_BUILD",
            "DEPLOY_BUILD",
            "READ_APPLICATION",
        ]);
        assert_eq!(
            native_member_actions(&developer),
            ["annotate", "delete", "read", "write"]
        );
        // Union over roles, no duplicates; build-only roles give nothing.
        let two = [
            s(&["READ_REPOSITORY"]),
            s(&["READ_REPOSITORY", "READ_BUILD"]),
        ];
        assert_eq!(native_member_actions(two.iter().flatten()), ["read"]);
        assert!(native_member_actions(&s(&["READ_BUILD", "DISTRIBUTE_DESTINATION"])).is_empty());
    }

    #[test]
    fn admin_is_never_derived() {
        let all: Vec<String> = crate::compat::access::roles::ROLE_ACTIONS
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert!(!native_member_actions(&all).contains(&"admin".to_string()));
    }

    fn set(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn a_role_covering_every_environment_is_granted_on_the_project() {
        let (p, r1, r2) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let envs = set(&["DEV", "PROD"]);
        let repos = vec![(r1, s(&["DEV"])), (r2, s(&["PROD"]))];
        let roles = vec![(s(&["DEV", "PROD"]), s(&["READ_REPOSITORY"]))];
        let got = desired_grants(p, &envs, &repos, &roles);
        assert_eq!(got.len(), 1);
        assert_eq!(got[&("project", p)], set(&["read"]));
    }

    #[test]
    fn a_dev_role_never_reaches_a_prod_repository() {
        let (p, dev, prod, none) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let envs = set(&["DEV", "PROD"]);
        let repos = vec![(dev, s(&["DEV"])), (prod, s(&["PROD"])), (none, vec![])];
        let roles = vec![
            (
                s(&["DEV"]),
                s(&["DEPLOY_CACHE_REPOSITORY", "DELETE_OVERWRITE_REPOSITORY"]),
            ),
            (s(&["DEV", "PROD"]), s(&["READ_REPOSITORY"])),
        ];
        let got = desired_grants(p, &envs, &repos, &roles);
        assert_eq!(got[&("project", p)], set(&["read"]));
        assert_eq!(got[&("repository", dev)], set(&["delete", "write"]));
        // A repository without an environment is in DEV.
        assert_eq!(got[&("repository", none)], set(&["delete", "write"]));
        assert!(!got.contains_key(&("repository", prod)));
        // A custom global environment makes DEV+PROD no longer "everything".
        let more = set(&["DEV", "PROD", "QA"]);
        let got = desired_grants(p, &more, &repos, &roles);
        assert!(!got.contains_key(&("project", p)));
        assert_eq!(got[&("repository", prod)], set(&["read"]));
        assert_eq!(got[&("repository", dev)], set(&["delete", "read", "write"]));
    }

    #[test]
    fn merging_keeps_the_native_grant() {
        // A native project admin gets an Access role: admin stays.
        let native = set(&["admin", "delete", "read", "write"]);
        let (row, added) = merge_row(&native, &set(&[]), &set(&["read"]));
        assert_eq!(row, native);
        assert!(added.is_empty(), "read was already native");
        // Revoking the Access role leaves the native grant untouched.
        let (row, added) = merge_row(&row, &added, &set(&[]));
        assert_eq!(row, native);
        assert!(added.is_empty());
        // Compat adds write to a native read grant, then takes only it back.
        let (row, added) = merge_row(&set(&["read"]), &set(&[]), &set(&["read", "write"]));
        assert_eq!(
            (row.clone(), added.clone()),
            (set(&["read", "write"]), set(&["write"]))
        );
        let (row, added) = merge_row(&row, &added, &set(&[]));
        assert_eq!((row, added), (set(&["read"]), set(&[])));
        // A compat-only row disappears on revoke.
        let (row, _) = merge_row(&set(&["read"]), &set(&["read"]), &set(&[]));
        assert!(row.is_empty());
    }

    #[test]
    fn a_natively_removed_grant_is_detected() {
        let p = Uuid::new_v4();
        let t: Target = ("project", p);
        let prev = BTreeMap::from([(t, set(&["read"]))]);
        let want = BTreeMap::from([(t, set(&["read"]))]);
        assert!(removed_natively(&prev, &BTreeSet::new(), &want));
        assert!(!removed_natively(&prev, &BTreeSet::from([t]), &want));
        // Not wanted any more: nothing to detect.
        assert!(!removed_natively(&prev, &BTreeSet::new(), &BTreeMap::new()));
        // Compat never added anything there: the row is native's business.
        let prev = BTreeMap::from([(t, set(&[]))]);
        assert!(!removed_natively(&prev, &BTreeSet::new(), &want));
    }

    /// Review M3: a native project admin who also gets an Access role keeps
    /// `admin`; removing the Access member leaves the native grant; a member
    /// a native admin removed is not granted again.
    #[tokio::test]
    async fn sync_never_overwrites_or_resurrects_native_grants() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let tag = Uuid::new_v4().simple().to_string();
        let project: Uuid = arsenal_store::query_scalar(
            "INSERT INTO projects (key, name, quota_bytes) VALUES ($1, $1, NULL) RETURNING id",
        )
        .bind(format!("mg{}", &tag[..10]))
        .fetch_one(&db)
        .await
        .unwrap();
        let mut users = Vec::new();
        for n in ["a", "b"] {
            let u: Uuid = arsenal_store::query_scalar(
                "INSERT INTO users (username, email) VALUES ($1, $1 || '@x.test') RETURNING id",
            )
            .bind(format!("mg-{n}-{tag}"))
            .fetch_one(&db)
            .await
            .unwrap();
            users.push(u);
        }
        let (admin, dev) = (users[0], users[1]);
        arsenal_store::query(
            "INSERT INTO permissions (principal_type, principal_id, target_type, target_id, actions)              VALUES ('user', $1, 'project', $2, ARRAY['admin','read','write','delete'])",
        )
        .bind(admin)
        .bind(project)
        .execute(&db)
        .await
        .unwrap();
        for u in [admin, dev] {
            arsenal_store::query(
                "INSERT INTO compat_ax_project_members (project_id, user_id, roles)                  VALUES ($1, $2, ARRAY['Viewer'])",
            )
            .bind(project)
            .bind(u)
            .execute(&db)
            .await
            .unwrap();
        }
        let actions = |u: Uuid| {
            let db = db.clone();
            async move {
                let a: Option<Vec<String>> = arsenal_store::query_scalar(
                    "SELECT actions FROM permissions WHERE principal_type = 'user'                        AND principal_id = $1 AND target_type = 'project' AND target_id = $2",
                )
                .bind(u)
                .bind(project)
                .fetch_optional(&db)
                .await
                .unwrap();
                a.map(|v| v.into_iter().collect::<BTreeSet<String>>())
            }
        };
        sync_project(&db, project).await.unwrap();
        assert_eq!(
            actions(admin).await,
            Some(set(&["admin", "delete", "read", "write"]))
        );
        assert_eq!(actions(dev).await, Some(set(&["read"])));

        // Removing the admin's Access membership keeps the native grant.
        arsenal_store::query(
            "DELETE FROM compat_ax_project_members WHERE project_id = $1 AND user_id = $2",
        )
        .bind(project)
        .bind(admin)
        .execute(&db)
        .await
        .unwrap();
        revoke(&db, project, Some(admin), None).await.unwrap();
        assert_eq!(
            actions(admin).await,
            Some(set(&["admin", "delete", "read", "write"]))
        );

        // A native admin removes the dev's grant: the next sync (any global
        // role edit) drops the Access member instead of re-granting.
        arsenal_store::query(
            "DELETE FROM permissions WHERE principal_type = 'user' AND principal_id = $1                AND target_type = 'project' AND target_id = $2",
        )
        .bind(dev)
        .bind(project)
        .execute(&db)
        .await
        .unwrap();
        sync_project(&db, project).await.unwrap();
        assert_eq!(actions(dev).await, None);
        let left: i64 = arsenal_store::query_scalar(
            "SELECT count(*) FROM compat_ax_project_members WHERE project_id = $1",
        )
        .bind(project)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(left, 0);

        arsenal_store::query("DELETE FROM projects WHERE id = $1")
            .bind(project)
            .execute(&db)
            .await
            .unwrap();
        for u in users {
            arsenal_store::query("DELETE FROM permissions WHERE principal_id = $1")
                .bind(u)
                .execute(&db)
                .await
                .unwrap();
            arsenal_store::query("DELETE FROM users WHERE id = $1")
                .bind(u)
                .execute(&db)
                .await
                .unwrap();
        }
    }

    #[test]
    fn a_member_is_exactly_one_principal() {
        let id = Uuid::new_v4();
        assert_eq!(principal(Some(id), None), Some(("user", id)));
        assert_eq!(principal(None, Some(id)), Some(("group", id)));
        assert_eq!(principal(None, None), None);
        assert_eq!(principal(Some(id), Some(id)), None);
    }
}
