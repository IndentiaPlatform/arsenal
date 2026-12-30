//! Path-scoped permission targets (REQ-SECURITY-028, DEEP-REPO-035..039).
//!
//! A target whose `repo` section narrows the paths (`include-patterns` other
//! than `["**"]`, or any `exclude-patterns`) is not materialised as a native
//! `permissions` row: a native row is repository-wide, so it would grant the
//! excluded paths too. The compat content layer decides such a target per
//! request instead:
//!
//! 1. [`PathGrant::resolve`] computes, for the caller and the request path,
//!    the actions each path-scoped target grants on each repository it
//!    covers (pseudo keys `ANY`/`ANY LOCAL`/`ANY REMOTE` expanded at request
//!    time, so a repository created after the target is covered too);
//! 2. the dispatcher runs the native route inside [`PathGrant::scope`];
//! 3. the native gate (`PermissionService::check_repository_action`) asks
//!    [`allows`] before its own rules, so the grant is additive and applies
//!    only to the request the compat layer evaluated.
//!
//! Outside such a scope [`allows`] is always `false`: a native URL, a
//! background job or a spawned task never sees a path-scoped grant, so the
//! grant fails closed everywhere but the compat content paths. Anonymous
//! callers get nothing from a path-scoped target.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::api::middleware::auth::{AuthExtension, ExtractedToken};
use crate::compat::content::policy::ant_match;

use super::permissions::{expand_repositories, native_action, RepoRef, Section, Target};

tokio::task_local! {
    static PATH_GRANT: PathGrant;
}

/// The native actions a caller holds through path-scoped targets for one
/// request path, per repository.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PathGrant {
    pub user_id: Uuid,
    pub repos: HashMap<Uuid, BTreeSet<&'static str>>,
    /// Keys of the repositories some path-scoped target grants the caller
    /// something on, on any path: the caller knows they exist, so a refusal
    /// there is a `403`, not the existence-hiding `404`.
    pub named: HashSet<String>,
    /// What the grant was resolved from, so it can be re-resolved for
    /// another path of the same request: each file of a folder `DELETE`
    /// (finding 1 of the 2026-11-23 review). `None` grants nothing on any
    /// other path.
    pub source: Option<Arc<PathSource>>,
    /// The principal the compat layer already resolved for this request's
    /// credential, so the native visibility middleware does not verify the
    /// same credential a second time ([`recall`], finding 6 of the
    /// 2026-11-23 review). It grants nothing by itself.
    pub caller: Option<Arc<ResolvedCaller>>,
}

/// A principal resolved from one credential, identified by the credential's
/// fingerprint (SHA-256 of its kind and value; the secret itself is not
/// kept).
#[derive(Clone)]
pub struct ResolvedCaller {
    fingerprint: [u8; 32],
    user: AuthExtension,
}

impl ResolvedCaller {
    /// `user` as resolved from `credential`; `None` when the request
    /// presented no usable credential (nothing to remember).
    pub(crate) fn new(credential: ExtractedToken<'_>, user: AuthExtension) -> Option<Self> {
        Some(ResolvedCaller {
            fingerprint: fingerprint(credential)?,
            user,
        })
    }

    /// The principal resolved from the credential.
    pub(crate) fn principal(&self) -> &AuthExtension {
        &self.user
    }
}

impl PartialEq for ResolvedCaller {
    fn eq(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint && self.user.user_id == other.user.user_id
    }
}

impl std::fmt::Debug for ResolvedCaller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedCaller")
            .field("user_id", &self.user.user_id)
            .finish_non_exhaustive()
    }
}

/// The fingerprint of a presented credential; `None` for no credential or a
/// malformed one (those are always resolved natively).
fn fingerprint(credential: ExtractedToken<'_>) -> Option<[u8; 32]> {
    let (kind, value) = match credential {
        ExtractedToken::Bearer(v) => (b'B', v),
        ExtractedToken::ApiKey(v) => (b'K', v),
        ExtractedToken::Basic(v) => (b'U', v),
        ExtractedToken::None | ExtractedToken::Invalid => return None,
    };
    let mut h = Sha256::new();
    h.update([kind]);
    h.update(value.as_bytes());
    Some(h.finalize().into())
}

/// The hook of the native visibility middleware: the principal the compat
/// request in flight already resolved from exactly this `credential`. Only
/// a successful resolution is remembered, so a missing, invalid, rate
/// limited or LDAP-passthrough credential still takes the native path with
/// its audit rows; a different credential (a forwarded request that
/// rewrote it) never matches. Outside a compat scope (a native URL, a
/// spawned task) it is always `None`.
pub(crate) fn recall(credential: ExtractedToken<'_>) -> Option<AuthExtension> {
    let fp = fingerprint(credential)?;
    PATH_GRANT
        .try_with(|g| {
            g.caller
                .as_ref()
                .filter(|c| c.fingerprint == fp)
                .map(|c| c.user.clone())
        })
        .ok()
        .flatten()
}

/// The caller's path-scoped targets and principals a [`PathGrant`] was
/// resolved from.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PathSource {
    pub targets: Vec<Target>,
    pub repos: Vec<RepoRef>,
    pub users: Vec<String>,
    pub groups: Vec<String>,
}

impl PathGrant {
    /// The grant of `source` to `user_id` on `path`.
    pub fn resolve(user_id: Uuid, source: PathSource, path: &str) -> Self {
        let repos = path_actions(
            &source.targets,
            &source.repos,
            &source.users,
            &source.groups,
            path,
        );
        let named = named_repos(
            &source.targets,
            &source.repos,
            &source.users,
            &source.groups,
        );
        PathGrant {
            user_id,
            repos,
            named,
            source: Some(Arc::new(source)),
            caller: None,
        }
    }

    /// The same caller's grant on another `path`. Without a
    /// [`PathSource`] it grants nothing (fails closed).
    pub fn for_path(&self, path: &str) -> PathGrant {
        let repos = match &self.source {
            Some(s) => path_actions(&s.targets, &s.repos, &s.users, &s.groups, path),
            None => HashMap::new(),
        };
        PathGrant {
            repos,
            ..self.clone()
        }
    }

    /// The first of `paths` on which the path-scoped targets do not give
    /// the caller `action` on `repo_id`, when the grant is path-scoped at
    /// all (`None` for an admin or a caller without such targets: the
    /// native gate decides alone there, and no path grant can widen it).
    pub fn first_ungranted<'a>(
        &self,
        repo_id: Uuid,
        action: &str,
        paths: &'a [String],
    ) -> Option<&'a str> {
        self.source.as_ref()?;
        paths
            .iter()
            .map(String::as_str)
            .find(|p| !self.for_path(p).grants(self.user_id, repo_id, action))
    }

    /// Whether the grant gives `user_id` the native `action` on `repo_id`
    /// (`admin` implies every action, as in the native gate).
    pub fn grants(&self, user_id: Uuid, repo_id: Uuid, action: &str) -> bool {
        self.user_id == user_id
            && self
                .repos
                .get(&repo_id)
                .is_some_and(|a| a.contains(action) || a.contains("admin"))
    }

    /// Run `fut` with this grant visible to the native gate. While it runs
    /// the grant is also listed in [`IN_FLIGHT`], so a hook consulted from a
    /// task that cannot see it is caught ([`orphaned`]).
    pub async fn scope<F: Future>(self, fut: F) -> F::Output {
        let _listed = InFlight::register(&self);
        PATH_GRANT.scope(self, fut).await
    }
}

/// R44 (B4): the actions every in-flight [`PathGrant::scope`] grants, per
/// `(user, repository)`, one entry per scope. Task-locals do not cross
/// `tokio::spawn`, so a grant hook consulted from a spawned task sees no
/// grant and fails closed; this list is how such a call is recognised at
/// run time, which the static scan
/// (`no_native_handler_consults_the_grant_hooks_in_a_spawned_task`) cannot
/// do for a future built elsewhere and spawned later.
static IN_FLIGHT: LazyLock<Mutex<InFlightGrants>> = LazyLock::new(Default::default);
/// Per `(user, repository)`, the action set of each scope granting on it.
type InFlightGrants = HashMap<(Uuid, Uuid), Vec<BTreeSet<&'static str>>>;
/// The number of [`InFlight`] registrations alive, so a native check outside
/// every compat request skips the lock.
static IN_FLIGHT_SCOPES: AtomicUsize = AtomicUsize::new(0);

/// The [`IN_FLIGHT`] entries of one scope, removed when the scope ends or
/// is cancelled.
struct InFlight {
    entries: Vec<((Uuid, Uuid), BTreeSet<&'static str>)>,
}

impl InFlight {
    fn register(grant: &PathGrant) -> Self {
        let entries: Vec<_> = grant
            .repos
            .iter()
            .filter(|(_, actions)| !actions.is_empty())
            .map(|(repo, actions)| ((grant.user_id, *repo), actions.clone()))
            .collect();
        if !entries.is_empty() {
            let mut map = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
            for (key, actions) in &entries {
                map.entry(*key).or_default().push(actions.clone());
            }
            IN_FLIGHT_SCOPES.fetch_add(1, Ordering::SeqCst);
        }
        InFlight { entries }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let mut map = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        for (key, actions) in &self.entries {
            if let Some(list) = map.get_mut(key) {
                if let Some(at) = list.iter().position(|a| a == actions) {
                    list.swap_remove(at);
                }
                if list.is_empty() {
                    map.remove(key);
                }
            }
        }
        IN_FLIGHT_SCOPES.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether a grant hook that found no grant in its task was asked about
/// something an in-flight compat scope grants `user_id` on `repo_id`
/// (`action` `None`: any action): almost always a check moved into a
/// spawned task, which would refuse a granted caller.
fn orphaned(user_id: Uuid, repo_id: Uuid, action: Option<&str>) -> bool {
    if IN_FLIGHT_SCOPES.load(Ordering::SeqCst) == 0 {
        return false;
    }
    let map = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
    map.get(&(user_id, repo_id)).is_some_and(|list| {
        list.iter().any(|a| match action {
            Some(action) => a.contains(action) || a.contains("admin"),
            None => true,
        })
    })
}

/// A grant hook ran with no grant visible: loud when a compat scope holds
/// one for the same check ([`orphaned`]), a `debug_assert!` in debug builds
/// and a warning in release ones. Still `false`: the grant fails closed.
fn outside_any_scope(user_id: Uuid, repo_id: Uuid, action: Option<&str>) -> bool {
    if orphaned(user_id, repo_id, action) {
        tracing::warn!(
            %user_id, %repo_id, ?action,
            "path-scoped grant hook consulted outside its request task (spawned task?); refusing"
        );
        debug_assert!(
            false,
            "path-scoped grant hook for user {user_id} on repository {repo_id} ({action:?}) \
             ran outside the compat request's task: keep grant checks out of spawned tasks"
        );
    }
    false
}

/// The hook of `PermissionService::check_repository_action`: `true` when the
/// compat request in flight holds a path-scoped grant of `action` on
/// `repo_id` for `user_id`.
pub fn allows(user_id: Uuid, repo_id: Uuid, action: &str) -> bool {
    PATH_GRANT
        .try_with(|g| g.grants(user_id, repo_id, action))
        .unwrap_or_else(|_| outside_any_scope(user_id, repo_id, Some(action)))
}

/// The grant of the compat request in flight, if the current task runs
/// inside a [`PathGrant::scope`]: a handler behind the native layer stack
/// (the deploy route) reads it to decide paths other than the request's own
/// (each entry of an `X-Explode-Archive` deploy, finding 2 of the
/// 2026-11-23 review).
pub fn current() -> Option<PathGrant> {
    PATH_GRANT.try_with(Clone::clone).ok()
}

/// Run `fut` with no path-scoped grant visible, shadowing an enclosing
/// [`PathGrant::scope`]: a native check made for another path must not see
/// the grant of the request path.
pub async fn outside<F: Future>(fut: F) -> F::Output {
    PATH_GRANT.scope(PathGrant::default(), fut).await
}

/// The hook of `RepositoryService::user_can_access_repo`: with `Some(action)`
/// as [`allows`]; with `None` (the action-blind tenant gate, which the
/// callers pair with a separate action check) whether the grant holds any
/// action on `repo_id`.
pub fn admits(user_id: Uuid, repo_id: Uuid, action: Option<&str>) -> bool {
    match action {
        Some(a) => allows(user_id, repo_id, a),
        None => PATH_GRANT
            .try_with(|g| {
                g.user_id == user_id && g.repos.get(&repo_id).is_some_and(|a| !a.is_empty())
            })
            .unwrap_or_else(|_| outside_any_scope(user_id, repo_id, None)),
    }
}

/// Whether `section`'s patterns let `path` through. The repository root and
/// folders are not files a pattern selects, so they match nothing here.
pub fn path_matches(section: &Section, path: &str) -> bool {
    let path = path.trim_matches('/');
    if path.is_empty() {
        return false;
    }
    section.include.iter().any(|p| ant_match(p, path))
        && !section.exclude.iter().any(|p| ant_match(p, path))
}

/// Keys of the repositories the path-scoped targets give `users`/`groups`
/// any native action on, whatever the path.
pub fn named_repos(
    targets: &[Target],
    repos: &[RepoRef],
    users: &[String],
    groups: &[String],
) -> HashSet<String> {
    targets
        .iter()
        .filter_map(|t| t.sections.get("repo").filter(|s| !s.whole_repository()))
        .filter(|s| {
            s.actions_of(users, groups)
                .iter()
                .any(|a| native_action(a).is_some())
        })
        .flat_map(|s| expand_repositories(&s.repositories, repos))
        .map(|r| r.key.clone())
        .collect()
}

/// The native actions the path-scoped targets give `users`/`groups` on
/// `path`, per covered repository. Whole-repository targets are skipped:
/// they are native rows already.
pub fn path_actions(
    targets: &[Target],
    repos: &[RepoRef],
    users: &[String],
    groups: &[String],
    path: &str,
) -> HashMap<Uuid, BTreeSet<&'static str>> {
    let mut out: HashMap<Uuid, BTreeSet<&'static str>> = HashMap::new();
    for t in targets {
        let Some(s) = t.sections.get("repo").filter(|s| !s.whole_repository()) else {
            continue;
        };
        if !path_matches(s, path) {
            continue;
        }
        let native: BTreeSet<&'static str> = s
            .actions_of(users, groups)
            .iter()
            .filter_map(|a| native_action(a))
            .collect();
        if native.is_empty() {
            continue;
        }
        for r in expand_repositories(&s.repositories, repos) {
            out.entry(r.id).or_default().extend(&native);
        }
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(name: &str, v: serde_json::Value) -> Target {
        Target::parse(name, v.as_object().unwrap()).unwrap()
    }

    fn repos() -> Vec<RepoRef> {
        [("l", "local"), ("r", "remote"), ("later", "local")]
            .iter()
            .enumerate()
            .map(|(i, (k, t))| RepoRef {
                id: Uuid::from_u128(i as u128 + 1),
                key: k.to_string(),
                repo_type: t.to_string(),
            })
            .collect()
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn include_and_exclude_bound_the_grant() {
        let t = target(
            "p",
            json!({"repo": {"repositories": ["l"], "include-patterns": ["a/**"],
                "exclude-patterns": ["a/secret/**"],
                "actions": {"users": {"u": ["read", "write"]}}}}),
        );
        let repos = repos();
        let u = names(&["u"]);
        let l = repos[0].id;
        let ok = path_actions(std::slice::from_ref(&t), &repos, &u, &[], "a/ok.txt");
        assert_eq!(ok[&l], BTreeSet::from(["read", "write"]));
        for p in ["a/secret/no.txt", "b/no.txt", "", "/"] {
            assert!(
                path_actions(std::slice::from_ref(&t), &repos, &u, &[], p).is_empty(),
                "{p}"
            );
        }
        // Another principal gets nothing.
        assert!(path_actions(
            std::slice::from_ref(&t),
            &repos,
            &names(&["x"]),
            &[],
            "a/ok.txt"
        )
        .is_empty());
        // The caller knows the repository whatever the path.
        assert_eq!(
            named_repos(std::slice::from_ref(&t), &repos, &u, &[]),
            HashSet::from(["l".to_string()])
        );
        assert!(named_repos(&[t], &repos, &names(&["x"]), &[]).is_empty());
    }

    #[test]
    fn whole_repository_targets_are_left_to_native_rows() {
        let t = target(
            "p",
            json!({"repo": {"repositories": ["l"], "actions": {"users": {"u": ["read"]}}}}),
        );
        assert!(path_actions(&[t], &repos(), &names(&["u"]), &[], "a/x").is_empty());
    }

    #[test]
    fn pseudo_keys_and_groups_expand_at_request_time() {
        let t = target(
            "p",
            json!({"repo": {"repositories": ["ANY LOCAL"], "exclude-patterns": ["**/*.key"],
                "actions": {"groups": {"g": ["delete", "manage"]}}}}),
        );
        let repos = repos();
        let got = path_actions(&[t], &repos, &[], &names(&["g"]), "x/y.jar");
        assert_eq!(got.len(), 2);
        assert_eq!(got[&repos[2].id], BTreeSet::from(["delete", "admin"]));
        assert!(!got.contains_key(&repos[1].id));
    }

    fn folder_grant(include: &str, exclude: &str) -> (PathGrant, Uuid) {
        let t = target(
            "p",
            json!({"repo": {"repositories": ["l"], "include-patterns": [include],
                "exclude-patterns": [exclude],
                "actions": {"users": {"u": ["read", "delete"]}}}}),
        );
        let repos = repos();
        let l = repos[0].id;
        let source = PathSource {
            targets: vec![t],
            repos,
            users: names(&["u"]),
            groups: Vec::new(),
        };
        (PathGrant::resolve(Uuid::from_u128(7), source, "a"), l)
    }

    #[test]
    fn a_folder_grant_is_re_resolved_per_file() {
        // include `**`, exclude `**/*.secret`: the folder `a` is granted,
        // its `.secret` file is not.
        let (g, l) = folder_grant("**", "**/*.secret");
        assert!(g.grants(g.user_id, l, "delete"));
        let files = names(&["a/x.txt", "a/b/y.secret", "a/z.txt"]);
        assert_eq!(g.first_ungranted(l, "delete", &files), Some("a/b/y.secret"));
        assert!(!g.for_path("a/b/y.secret").grants(g.user_id, l, "delete"));
        assert!(g.for_path("a/x.txt").grants(g.user_id, l, "delete"));
        let ok = names(&["a/x.txt", "a/z.txt"]);
        assert_eq!(g.first_ungranted(l, "delete", &ok), None);

        // include `a/**`, exclude `a/protected/**`.
        let (g, l) = folder_grant("a/**", "a/protected/**");
        assert!(g.grants(g.user_id, l, "delete"));
        let files = names(&["a/ok.txt", "a/protected/k.txt"]);
        assert_eq!(
            g.first_ungranted(l, "delete", &files),
            Some("a/protected/k.txt")
        );
        // The re-resolved grant keeps the caller and the known repositories.
        let f = g.for_path("a/protected/k.txt");
        assert_eq!((f.user_id, &f.named), (g.user_id, &g.named));
    }

    #[test]
    fn a_grant_without_source_grants_no_other_path() {
        let (user, repo) = (Uuid::from_u128(7), Uuid::from_u128(8));
        let g = PathGrant {
            user_id: user,
            repos: HashMap::from([(repo, BTreeSet::from(["delete"]))]),
            ..PathGrant::default()
        };
        assert!(!g.for_path("a/x").grants(user, repo, "delete"));
        // Not path-scoped: nothing to refuse, the native gate decides.
        assert_eq!(g.first_ungranted(repo, "delete", &names(&["a/x"])), None);
    }

    #[tokio::test]
    async fn current_and_outside_follow_the_scope() {
        let (user, repo) = (Uuid::from_u128(7), Uuid::from_u128(8));
        let grant = PathGrant {
            user_id: user,
            repos: HashMap::from([(repo, BTreeSet::from(["write"]))]),
            ..PathGrant::default()
        };
        assert!(current().is_none());
        let (seen, hidden, shadow) = grant
            .clone()
            .scope(async move {
                let seen = current();
                let hidden = outside(async move { (allows(user, repo, "write"), current()) }).await;
                (seen, hidden, allows(user, repo, "write"))
            })
            .await;
        assert_eq!(seen, Some(grant));
        assert_eq!(hidden, (false, Some(PathGrant::default())));
        assert!(shadow, "the enclosing scope is restored");
    }

    #[tokio::test]
    async fn the_hook_sees_the_grant_only_inside_its_scope() {
        let (user, repo) = (Uuid::from_u128(7), Uuid::from_u128(8));
        let grant = PathGrant {
            user_id: user,
            repos: HashMap::from([(repo, BTreeSet::from(["read"]))]),
            ..PathGrant::default()
        };
        assert!(!allows(user, repo, "read"));
        let inside = grant
            .clone()
            .scope(async move {
                (
                    allows(user, repo, "read"),
                    allows(user, repo, "write"),
                    allows(Uuid::from_u128(9), repo, "read"),
                    allows(user, Uuid::from_u128(9), "read"),
                )
            })
            .await;
        assert_eq!(inside, (true, false, false, false));
        assert!(!allows(user, repo, "read"));
        let tenant = grant
            .scope(async move { (admits(user, repo, None), admits(user, repo, Some("write"))) })
            .await;
        assert_eq!(tenant, (true, false));
        assert!(!admits(user, repo, None));
        let admin = PathGrant {
            user_id: user,
            repos: HashMap::from([(repo, BTreeSet::from(["admin"]))]),
            ..PathGrant::default()
        };
        assert!(admin.grants(user, repo, "delete"));
    }

    /// Finding 14 of the 2026-11-23 review: the grant is task-local, so a
    /// native handler that checks permissions in a spawned task sees no
    /// grant and falls back to the native decision alone (fails closed,
    /// never open). The hook sites (`permission_service`, the visibility
    /// middleware) rely on running in the request's own task.
    #[tokio::test]
    async fn a_spawned_task_does_not_inherit_the_grant() {
        // Ids of its own: the in-flight list is process-wide, so another
        // test's check outside a scope must not meet this test's grant.
        let (user, repo) = (Uuid::from_u128(0xb4_10), Uuid::from_u128(0xb4_11));
        let grant = PathGrant {
            user_id: user,
            repos: HashMap::from([(repo, BTreeSet::from(["write"]))]),
            ..PathGrant::default()
        };
        let (here, spawned) = grant
            .scope(async move {
                let here = allows(user, repo, "write");
                let spawned = tokio::spawn(async move { allows(user, repo, "write") }).await;
                (here, spawned)
            })
            .await;
        assert!(here);
        // R44 (B4): the orphaned check is caught at run time, a panic in
        // debug builds; in release it is refused (fails closed).
        let debug = cfg!(debug_assertions);
        match spawned {
            Ok(granted) => assert!(!debug && !granted, "release refuses, debug asserts"),
            Err(e) => assert!(debug && e.is_panic(), "{e}"),
        }
    }

    /// R44 (B4): only a check an in-flight scope would have granted counts as
    /// orphaned, and only while that scope runs (a cancelled scope too).
    #[tokio::test]
    async fn in_flight_grants_are_listed_only_while_their_scope_runs() {
        let (user, repo) = (Uuid::from_u128(0xb4_01), Uuid::from_u128(0xb4_02));
        let other = Uuid::from_u128(0xb4_03);
        let grant = |actions: &[&'static str]| PathGrant {
            user_id: user,
            repos: HashMap::from([(repo, actions.iter().copied().collect())]),
            ..PathGrant::default()
        };
        assert!(!orphaned(user, repo, Some("write")), "no scope yet");
        let seen = grant(&["write"])
            .scope(async move {
                (
                    orphaned(user, repo, Some("write")),
                    orphaned(user, repo, Some("delete")),
                    orphaned(user, repo, None),
                    orphaned(other, repo, Some("write")),
                    orphaned(user, other, None),
                )
            })
            .await;
        assert_eq!(seen, (true, false, true, false, false));
        assert!(!orphaned(user, repo, None), "removed when the scope ends");
        let admin = grant(&["admin"])
            .scope(async move { orphaned(user, repo, Some("delete")) })
            .await;
        assert!(admin, "admin implies every action");

        // A scope dropped before it completes (a client disconnect) is
        // removed as well.
        let pending = grant(&["write"]).scope(std::future::pending::<()>());
        let cancelled = tokio::time::timeout(std::time::Duration::from_millis(10), pending).await;
        assert!(cancelled.is_err());
        assert!(!orphaned(user, repo, None), "removed on cancel");

        // An empty grant lists nothing, and a check outside every scope
        // stays a silent `false`.
        PathGrant::default()
            .scope(async move { assert!(!orphaned(Uuid::nil(), repo, None)) })
            .await;
        assert!(!allows(user, repo, "write"));
        assert!(!admits(user, repo, None));
    }

    /// Finding 6 of the 2026-11-23 review: the native middleware reuses the
    /// principal the compat layer resolved, but only for the very same
    /// credential and only inside the request's scope.
    #[tokio::test]
    async fn recall_returns_the_caller_only_for_the_same_credential_in_scope() {
        let user = AuthExtension {
            user_id: Uuid::from_u128(7),
            username: "u".into(),
            ..Default::default()
        };
        assert!(ResolvedCaller::new(ExtractedToken::None, user.clone()).is_none());
        assert!(ResolvedCaller::new(ExtractedToken::Invalid, user.clone()).is_none());
        let grant = PathGrant {
            user_id: user.user_id,
            caller: ResolvedCaller::new(ExtractedToken::Basic("dTpw"), user.clone()).map(Arc::new),
            ..PathGrant::default()
        };
        assert!(recall(ExtractedToken::Basic("dTpw")).is_none(), "no scope");
        let seen = grant
            .clone()
            .scope(async {
                (
                    recall(ExtractedToken::Basic("dTpw")).map(|u| u.user_id),
                    recall(ExtractedToken::Basic("dTpX")).is_none(),
                    recall(ExtractedToken::Bearer("dTpw")).is_none(),
                    recall(ExtractedToken::None).is_none(),
                    outside(async { recall(ExtractedToken::Basic("dTpw")) })
                        .await
                        .is_none(),
                    tokio::spawn(async { recall(ExtractedToken::Basic("dTpw")).is_none() })
                        .await
                        .unwrap(),
                )
            })
            .await;
        assert_eq!(seen, (Some(user.user_id), true, true, true, true, true));
        // A per-path re-resolution keeps the caller; the grant itself grants
        // nothing more for it.
        let other = grant.for_path("x");
        assert_eq!(other.caller, grant.caller);
        assert!(other.repos.is_empty());
    }

    /// The body of every spawn call (`tokio::spawn(..)`, `spawn_blocking(..)`,
    /// `JoinSet::spawn(..)`) in `src`, line comments stripped.
    fn spawned_bodies(src: &str) -> Vec<String> {
        let code: String = src
            .lines()
            .map(|l| l.split("//").next().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = Vec::new();
        for call in ["spawn(", "spawn_blocking("] {
            let mut from = 0;
            while let Some(at) = code[from..].find(call) {
                let open = from + at + call.len() - 1;
                let mut depth = 0usize;
                let mut end = code.len();
                for (i, c) in code[open..].char_indices() {
                    match c {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                end = open + i;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                out.push(code[open..end].to_string());
                from = open + 1;
            }
        }
        out
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read source dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn spawned_bodies_are_found_with_their_nested_calls() {
        let src =
            "let x = tokio::spawn(async move { f(check_repository_action(a)) }); // spawn(admits\n\
                   spawn_blocking(move || g());";
        let bodies = spawned_bodies(src);
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        assert!(bodies[0].contains("check_repository_action(a)) }"));
        assert!(!bodies.iter().any(|b| b.contains("admits")));
    }

    /// Review item A6 (R40): path grants still hold for every native
    /// handler, because none consults the grant hooks (`allows` through
    /// `PermissionService::check_repository_action` and the visibility
    /// middleware, `admits` through `RepositoryService::user_can_access_repo`)
    /// from a spawned task, where the task-local grant is invisible
    /// ([`a_spawned_task_does_not_inherit_the_grant`]: such a check would
    /// fail closed, refusing a granted caller). Scans the body of every spawn
    /// call in `src/api` and `src/services`; a spawn of a future built
    /// elsewhere is not followed here, but is caught at run time by the
    /// in-flight list ([`in_flight_grants_are_listed_only_while_their_scope_runs`],
    /// R44), which asserts in debug builds (every DB-backed path-grant test).
    #[test]
    fn no_native_handler_consults_the_grant_hooks_in_a_spawned_task() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        for dir in ["api", "services"] {
            rust_files(&root.join(dir), &mut files);
        }
        assert!(files.len() > 20, "scanned {} files", files.len());
        let hooks = [
            "check_repository_action",
            "user_can_access_repo",
            "path_grants::",
        ];
        let mut offenders = Vec::new();
        for file in &files {
            let src = std::fs::read_to_string(file).expect("read source");
            for body in spawned_bodies(&src) {
                if let Some(hook) = hooks.iter().find(|h| body.contains(*h)) {
                    offenders.push(format!("{}: {hook}", file.display()));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "grant hook in a spawned task: {offenders:?}"
        );
    }
}
