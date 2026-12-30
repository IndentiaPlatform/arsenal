//! Repository-level content rules the fork's native routes do not know:
//! `includesPattern` / `excludesPattern`, `blackedOut` and a virtual's
//! `defaultDeploymentRepo` (REQ-REPOS-035, 037, 038; DEEP-REPO-002/037).
//!
//! They live in `compat_repo_config`. A repository without a compat row has
//! the Artifactory defaults: everything included, nothing excluded, not
//! blacked out, no deployment target.

use std::collections::HashSet;

use arsenal_store::StorePool;
use serde_json::Value;

/// Default `includesPattern` (DEEP-REPO-006).
const INCLUDE_ALL: &str = "**/*";

/// Upper bound on the repositories a virtual walk visits. Resolution always
/// terminates on cycles (visited set); this caps a pathological fan-out.
const MAX_WALK: usize = 256;

/// The content rules of one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoPolicy {
    pub key: String,
    /// `repository_type` as text.
    pub repo_type: String,
    pub blacked_out: bool,
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
    /// A virtual's deployment target (canonical key), if configured.
    pub default_deploy: Option<String>,
    /// A remote's `hardFail`: an unreachable upstream is a server error
    /// rather than a `404` (REQ-PROXY-026).
    pub hard_fail: bool,
    /// `priorityResolution`: consulted first in a virtual (REQ-AF-REPOS-011).
    pub priority: bool,
}

impl RepoPolicy {
    /// A policy from the stored compat config (`None`: no compat row).
    pub fn from_config(key: &str, repo_type: &str, config: Option<&Value>) -> Self {
        let text = |field: &str| {
            config
                .and_then(|c| c.get(field))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let flag = |field: &str| {
            config
                .and_then(|c| c.get(field))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        Self {
            key: key.to_string(),
            repo_type: repo_type.to_string(),
            blacked_out: flag("blackedOut"),
            includes: split_patterns(text("includesPattern").as_deref().unwrap_or(INCLUDE_ALL)),
            excludes: split_patterns(text("excludesPattern").as_deref().unwrap_or("")),
            default_deploy: text("defaultDeploymentRepo").filter(|s| !s.is_empty()),
            hard_fail: flag("hardFail"),
            priority: flag("priorityResolution"),
        }
    }

    pub fn is_virtual(&self) -> bool {
        self.repo_type == "virtual"
    }

    pub fn is_remote(&self) -> bool {
        self.repo_type == "remote"
    }

    /// Whether the patterns let `path` (repository-relative, decoded) through.
    /// The repository root and folder paths (trailing `/`) are always let
    /// through: patterns select files.
    pub fn allows(&self, path: &str) -> bool {
        let path = path.trim_start_matches('/');
        if path.is_empty() || path.ends_with('/') {
            return true;
        }
        let included = self.includes.is_empty() || self.includes.iter().any(|p| ant_match(p, path));
        included && !self.excludes.iter().any(|p| ant_match(p, path))
    }

    /// Whether a request for `path` may be served from (or deployed to) this
    /// repository at all.
    pub fn serves(&self, path: &str) -> bool {
        !self.blacked_out && self.allows(path)
    }
}

/// Comma-separated Ant patterns, trimmed, blanks dropped.
pub fn split_patterns(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

/// Ant-style path matching: `**` spans any number of segments (zero
/// included), `*` any run of characters inside a segment, `?` one character.
/// A pattern ending in `/` is shorthand for `<pattern>**`.
pub fn ant_match(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim_start_matches('/');
    let owned;
    let pattern = if pattern.ends_with('/') {
        owned = format!("{pattern}**");
        owned.as_str()
    } else {
        pattern
    };
    let pat: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match_segments(&pat, &segs)
}

fn match_segments(pat: &[&str], segs: &[&str]) -> bool {
    match pat.split_first() {
        None => segs.is_empty(),
        Some((&"**", rest)) => (0..=segs.len()).any(|skip| match_segments(rest, &segs[skip..])),
        Some((p, rest)) => match segs.split_first() {
            Some((s, srest)) => glob_segment(p, s) && match_segments(rest, srest),
            None => false,
        },
    }
}

fn glob_segment(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // Iterative wildcard match with backtracking on the last `*`.
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// The policy of the repository `key` names (`None`: no such repository).
pub async fn load(db: &StorePool, key: &str) -> Option<RepoPolicy> {
    let row: Option<(String, Option<Value>)> = arsenal_store::query_as(
        "SELECT r.repo_type::text, c.config FROM repositories r \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = $1 AND r.key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    row.map(|(repo_type, config)| RepoPolicy::from_config(key, &repo_type, config.as_ref()))
}

/// The direct members of a virtual, in resolution order (`priorityResolution`
/// members first); the flag is set when that differs from the stored order.
async fn members(db: &StorePool, key: &str) -> (Vec<RepoPolicy>, bool) {
    let rows: Vec<(String, String, Option<Value>)> = arsenal_store::query_as(
        "SELECT m.key, m.repo_type::text, c.config \
         FROM repositories v \
         JOIN virtual_repo_members vrm ON vrm.virtual_repo_id = v.id \
         JOIN repositories m ON m.id = vrm.member_repo_id \
         LEFT JOIN compat_repo_config c ON c.repository_id = m.id \
         WHERE v.key = $1 AND m.key NOT LIKE '~%' \
         ORDER BY vrm.priority, m.key",
    )
    .bind(key)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let listed = rows
        .into_iter()
        .map(|(k, t, c)| RepoPolicy::from_config(&k, &t, c.as_ref()))
        .collect();
    crate::compat::repos::priority::effective_order(listed, |m| m.priority)
}

/// One non-virtual repository a virtual read can reach, in member order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaf {
    pub key: String,
    /// A remote: its upstream is only consulted after every local member and
    /// every remote cache (DEEP-FMT-060).
    pub remote: bool,
}

/// The reachable leaves of a virtual for one path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VirtualWalk {
    /// Leaves that serve the path, depth-first in member order.
    pub leaves: Vec<Leaf>,
    /// Some reachable repository is blacked out or excludes the path.
    pub restricted: bool,
    /// The nested virtuals the walk went through, in walk order: their
    /// virtual-level gates (curation) apply to the read as well (R22).
    pub virtuals: Vec<String>,
    /// `priorityResolution` reordered some virtual's members, so the native
    /// walk (plain member order) would answer differently.
    pub reordered: bool,
}

/// How a virtual answers a read of `path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VirtualRead {
    /// The native virtual resolution already answers as Artifactory would.
    Native,
    /// Try these non-virtual repositories in order; the first hit wins.
    Members(Vec<String>),
}

/// Walk a virtual depth-first in member order (nested virtuals expand in
/// place, each repository is visited once, so a cycle terminates).
pub async fn virtual_walk(db: &StorePool, root: &RepoPolicy, path: &str) -> VirtualWalk {
    let mut visited: HashSet<String> = HashSet::from([root.key.clone()]);
    let (direct, reordered) = members(db, &root.key).await;
    let mut stack: Vec<RepoPolicy> = direct.into_iter().rev().collect();
    let mut walk = VirtualWalk {
        reordered,
        ..VirtualWalk::default()
    };
    while let Some(repo) = stack.pop() {
        if visited.len() >= MAX_WALK || !visited.insert(repo.key.clone()) {
            continue;
        }
        if !repo.serves(path) {
            walk.restricted = true;
            continue;
        }
        if repo.is_virtual() {
            walk.virtuals.push(repo.key.clone());
            let (nested, reordered) = members(db, &repo.key).await;
            walk.reordered |= reordered;
            stack.extend(nested.into_iter().rev());
        } else {
            walk.leaves.push(Leaf {
                remote: repo.repo_type == "remote",
                key: repo.key,
            });
        }
    }
    walk
}

/// Remotes whose cache state decides the order: those listed before some
/// local member. A remote after the last local is tried last either way.
pub fn remotes_to_probe(leaves: &[Leaf]) -> Vec<&str> {
    let last_local = leaves.iter().rposition(|l| !l.remote);
    leaves
        .iter()
        .enumerate()
        .filter(|(i, l)| l.remote && last_local.is_some_and(|last| *i < last))
        .map(|(_, l)| l.key.as_str())
        .collect()
}

/// DEEP-FMT-060 / REQ-REPOS-033: locals and remotes whose cache holds the
/// path come first, then the remaining remotes (their upstreams), each group
/// in member order. The fork's native walk is plain member order (a remote
/// listed first goes upstream before a later local), so the compat layer
/// takes over the walk when the two orders differ or a rule restricts it.
pub fn plan_read(walk: VirtualWalk, cached: &HashSet<String>) -> VirtualRead {
    let first = |l: &Leaf| !l.remote || cached.contains(&l.key);
    let natural: Vec<String> = walk.leaves.iter().map(|l| l.key.clone()).collect();
    let (front, back): (Vec<Leaf>, Vec<Leaf>) = walk.leaves.into_iter().partition(first);
    let ordered: Vec<String> = front.into_iter().chain(back).map(|l| l.key).collect();
    if walk.restricted || walk.reordered || ordered != natural {
        VirtualRead::Members(ordered)
    } else {
        VirtualRead::Native
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn remote_flags_come_from_the_compat_config() {
        let p = RepoPolicy::from_config("r", "remote", Some(&json!({"hardFail": true})));
        assert!(p.is_remote() && p.hard_fail);
        let p = RepoPolicy::from_config("r", "remote", None);
        assert!(p.is_remote() && !p.hard_fail);
    }

    #[test]
    fn ant_patterns_match_like_artifactory() {
        assert!(ant_match("**/*", "a.txt"));
        assert!(ant_match("**/*", "a/b/c.txt"));
        assert!(ant_match("x/**", "x/a.txt"));
        assert!(ant_match("x/**", "x/a/b.txt"));
        assert!(!ant_match("x/**", "y/a.txt"));
        assert!(ant_match("x/hidden.txt", "x/hidden.txt"));
        assert!(!ant_match("x/hidden.txt", "x/shown.txt"));
        assert!(ant_match("**/*.jar", "g/a/1/a-1.jar"));
        assert!(!ant_match("**/*.jar", "g/a/1/a-1.pom"));
        assert!(ant_match("a?c/*", "abc/d"));
        assert!(!ant_match("a?c/*", "abbc/d"));
        assert!(ant_match("org/", "org/x/y"));
        assert!(ant_match("/x/*.txt", "x/a.txt"));
        assert!(ant_match("*a*b*", "xaxxbx"));
        assert!(!ant_match("*a*b", "xaxxbx"));
    }

    #[test]
    fn defaults_let_everything_through() {
        let p = RepoPolicy::from_config("r", "local", None);
        assert!(p.serves("any/path.txt"));
        assert_eq!(p.includes, vec!["**/*"]);
        assert!(p.excludes.is_empty());
        assert_eq!(p.default_deploy, None);
    }

    #[test]
    fn includes_and_excludes_combine() {
        let cfg = json!({"includesPattern": "x/**", "excludesPattern": "x/hidden.txt, y/**"});
        let p = RepoPolicy::from_config("r", "local", Some(&cfg));
        assert!(p.allows("x/shown.txt"));
        assert!(!p.allows("x/hidden.txt"));
        assert!(!p.allows("y/out.txt"));
        assert!(!p.allows("z/new.txt"));
        // folders and the root are never filtered
        assert!(p.allows(""));
        assert!(p.allows("z/"));
    }

    #[test]
    fn blackout_and_deployment_target_are_read() {
        let cfg = json!({"blackedOut": true, "defaultDeploymentRepo": "libs"});
        let p = RepoPolicy::from_config("v", "virtual", Some(&cfg));
        assert!(p.blacked_out);
        assert!(!p.serves("a"));
        assert!(p.is_virtual());
        assert_eq!(p.default_deploy.as_deref(), Some("libs"));
        let blank = json!({"defaultDeploymentRepo": ""});
        assert_eq!(
            RepoPolicy::from_config("v", "virtual", Some(&blank)).default_deploy,
            None
        );
    }

    #[test]
    fn split_patterns_drops_blanks() {
        assert_eq!(split_patterns(" a/** , ,b "), vec!["a/**", "b"]);
        assert!(split_patterns("").is_empty());
    }

    fn leaf(key: &str, remote: bool) -> Leaf {
        Leaf {
            key: key.to_string(),
            remote,
        }
    }

    fn walk(leaves: &[(&str, bool)], restricted: bool) -> VirtualWalk {
        VirtualWalk {
            virtuals: Vec::new(),
            leaves: leaves.iter().map(|(k, r)| leaf(k, *r)).collect(),
            restricted,
            reordered: false,
        }
    }

    fn keys(list: &[&str]) -> VirtualRead {
        VirtualRead::Members(list.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn locals_before_remote_upstreams() {
        let none = HashSet::new();
        // Locals first already: the native walk answers the same.
        assert_eq!(
            plan_read(
                walk(&[("l1", false), ("l2", false), ("r", true)], false),
                &none
            ),
            VirtualRead::Native
        );
        // A remote listed first goes after the locals.
        assert_eq!(
            plan_read(
                walk(
                    &[("r1", true), ("l1", false), ("r2", true), ("l2", false)],
                    false
                ),
                &none
            ),
            keys(&["l1", "l2", "r1", "r2"])
        );
        // A remote whose cache holds the path keeps its place.
        let cached = HashSet::from(["r1".to_string()]);
        assert_eq!(
            plan_read(walk(&[("r1", true), ("l1", false)], false), &cached),
            VirtualRead::Native
        );
        assert_eq!(
            plan_read(
                walk(&[("r2", true), ("r1", true), ("l1", false)], false),
                &cached
            ),
            keys(&["r1", "l1", "r2"])
        );
    }

    #[test]
    fn priority_reordered_walk_takes_over() {
        let mut w = walk(&[("b", false), ("a", false)], false);
        w.reordered = true;
        assert_eq!(plan_read(w, &HashSet::new()), keys(&["b", "a"]));
        let p = RepoPolicy::from_config("b", "local", Some(&json!({"priorityResolution": true})));
        assert!(p.priority);
        assert!(!RepoPolicy::from_config("a", "local", None).priority);
    }

    #[test]
    fn restricted_walk_always_takes_over() {
        assert_eq!(
            plan_read(walk(&[("l1", false)], true), &HashSet::new()),
            keys(&["l1"])
        );
        assert_eq!(plan_read(walk(&[], true), &HashSet::new()), keys(&[]));
        assert_eq!(
            plan_read(walk(&[], false), &HashSet::new()),
            VirtualRead::Native
        );
    }

    #[test]
    fn only_remotes_before_a_local_are_probed() {
        let w = walk(
            &[
                ("r1", true),
                ("l1", false),
                ("r2", true),
                ("l2", false),
                ("r3", true),
            ],
            false,
        );
        assert_eq!(remotes_to_probe(&w.leaves), vec!["r1", "r2"]);
        assert!(remotes_to_probe(&walk(&[("r1", true), ("r2", true)], false).leaves).is_empty());
        assert!(remotes_to_probe(&[]).is_empty());
    }
}
