//! Deploy/read hooks called from the content layer (H10, H11, H13, H14,
//! H16): format refusals, path rewrites and index scheduling (plan F0.4).
//!
//! Every hook resolves the repository's Artifactory package type (the compat
//! row's `package_type`, else the fork format) and dispatches to that
//! format's [`FormatHooks`]. A package type with no hooks registered in
//! [`hooks_for`] is a no-op, so the MVP formats pay one cached lookup and
//! nothing else.
//!
//! Copy and move (H12) need no hook of their own: they write and delete
//! through the same content dispatcher.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::http::Method;
use axum::response::{IntoResponse, Response};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;

use super::index::{props, queue};

/// A repository as the format hooks see it.
#[derive(Debug, Clone, PartialEq)]
pub struct FmtRepo {
    pub id: Uuid,
    pub key: String,
    /// The Artifactory class (`local`, `remote`, `virtual`, `federated`).
    pub rclass: String,
    /// The Artifactory package type (`debian`, `helm`, `luarocks`, ...).
    pub package_type: String,
    /// The compat configuration (`{}` for a natively created repository).
    pub config: serde_json::Value,
}

/// A deploy as [`FormatHooks::before_deploy`] sees it.
pub struct Deploy<'a> {
    pub repo: &'a FmtRepo,
    /// Repository-relative, decoded, no leading slash. A hook may rewrite it
    /// (maven snapshot naming); the deploy then stores the rewritten path.
    pub path: &'a mut String,
    /// The matrix parameters of the deploy.
    pub props: &'a Properties,
}

/// What one package type adds to the content layer. Every method defaults to
/// "nothing to do".
#[async_trait]
pub trait FormatHooks: Send + Sync {
    /// Refuse a deploy (`Some`) or let it through, possibly rewriting the
    /// path.
    async fn before_deploy(&self, _state: &SharedState, _deploy: Deploy<'_>) -> Option<Response> {
        None
    }

    /// Refuse a deploy once its content is stored (checks that need the
    /// bytes, such as the helm enforce-layout flags). A refusal must leave
    /// nothing stored at `path`; it is answered instead of the `201`.
    async fn refuse_stored(
        &self,
        _state: &SharedState,
        _repo: &FmtRepo,
        _path: &str,
    ) -> Option<Response> {
        None
    }

    /// Bookkeeping after a successful deploy of `path`, awaited before the
    /// deploy answers (client checksums, ...). `declared` are the checksum
    /// headers the client sent.
    async fn after_deploy(
        &self,
        _state: &SharedState,
        _repo: &FmtRepo,
        _path: &str,
        _declared: &Declared,
    ) {
    }

    /// Bookkeeping after a successful delete of a file or folder, awaited
    /// before the delete answers.
    async fn after_delete(&self, _state: &SharedState, _repo: &FmtRepo, _path: &str) {}

    /// The index scope a stored or deleted path dirties (`""` = the whole
    /// repository), or `None` when the path feeds no index.
    fn index_scope(&self, _path: &str) -> Option<String> {
        None
    }

    /// The scopes an explicit reindex call marks dirty (`subpath` = a helm
    /// partial reindex). Defaults to the whole repository.
    fn reindex_scopes(&self, _subpath: Option<&str>) -> Vec<String> {
        vec![String::new()]
    }

    /// Recalculate the index of one scope (runs in the index queue).
    async fn build_index(
        &self,
        _state: &SharedState,
        _repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Answer a read before the native route sees it (checksum policy,
    /// folder listing, merged virtual indexes, ...).
    async fn before_read(
        &self,
        _state: &SharedState,
        _repo: &FmtRepo,
        _method: &Method,
        _path: &str,
    ) -> Option<Response> {
        None
    }

    /// Adjust the response to a read.
    async fn after_read(
        &self,
        _state: &SharedState,
        _repo: &FmtRepo,
        _path: &str,
        response: Response,
    ) -> Response {
        response
    }
}

/// The hooks of a package type. Area modules register theirs here, one arm
/// per package type.
pub fn hooks_for(package_type: &str) -> Option<&'static dyn FormatHooks> {
    if super::jvm::is_maven_family(package_type) {
        return Some(&super::jvm::MavenHooks);
    }
    match package_type {
        "p2" => Some(&super::jvm::p2::P2Hooks),
        "cargo" => Some(&super::lang::cargo::CargoHooks),
        "nuget" => Some(&super::lang::nuget::NugetHooks),
        "gems" => Some(&super::lang::gems::GemsHooks),
        "composer" => Some(&super::lang::composer::ComposerHooks),
        "pub" => Some(&super::lang::r#pub::PubHooks),
        "hex" => Some(&super::lang::hex::HexHooks),
        "swift" => Some(&super::lang::swift::SwiftHooks),
        "cocoapods" => Some(&super::lang::pods::PodsHooks),
        "cran" => Some(&super::lang::cran::CranHooks),
        "luarocks" => Some(&super::lang::luarocks::LuarocksHooks),
        "bazelmodules" => Some(&super::lang::bazel::BazelHooks),
        "debian" => Some(&super::os::debian::DebianHooks),
        "rpm" => Some(&super::os::rpm::RpmHooks),
        "alpine" => Some(&super::os::alpine::AlpineHooks),
        "opkg" => Some(&super::os::opkg::OpkgHooks),
        "conda" => Some(&super::os::conda::CondaHooks),
        "nix" => Some(&super::os::nix::NixHooks),
        "helm" => Some(&super::cloud::helm::HelmHooks),
        "ansible" => Some(&super::cloud::ansible::AnsibleHooks),
        "chef" => Some(&super::cloud::chef::ChefHooks),
        "bower" => Some(&super::cloud::bower::BowerHooks),
        "puppet" => Some(&super::cloud::puppet::PuppetHooks),
        "terraform" => Some(&super::cloud::terraform::TerraformHooks),
        "skills" => Some(&super::cloud::skills::SkillsHooks),
        "agentplugins" => Some(&super::cloud::agentplugins::AgentPluginsHooks),
        "agentpackages" => Some(&super::cloud::agentpackages::AgentPackagesHooks),
        _ => None,
    }
}

// ------------------------------------------------------------ repo lookup ----

/// How long a resolved package type is trusted. Short: a configuration
/// change must reach the read decisions quickly.
const REPO_TTL: Duration = Duration::from_secs(5);

type RepoCache = RwLock<HashMap<String, (Option<FmtRepo>, Instant)>>;

fn cache() -> &'static RepoCache {
    static CACHE: OnceLock<RepoCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Bumped by every [`invalidate`]: a lookup that started before an
/// invalidation must not write its (possibly stale) answer back after it.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Forget a cached repository (after an update or delete).
pub async fn invalidate(key: &str) {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    cache().write().await.remove(key);
}

/// Whether a lookup's answer may be cached: only a found repository (a
/// missing one may be created a moment later, and a cached miss would hide
/// it from every hook for [`REPO_TTL`]), and only when no invalidation ran
/// while the lookup was in flight.
fn cacheable(found: bool, generation_before: u64, generation_now: u64) -> bool {
    found && generation_before == generation_now
}

/// The repository `key` names, with its Artifactory class and package type.
pub async fn repo(state: &SharedState, key: &str) -> Option<FmtRepo> {
    if let Some((hit, at)) = cache().read().await.get(key) {
        if at.elapsed() < REPO_TTL {
            return hit.clone();
        }
    }
    let generation = GENERATION.load(Ordering::SeqCst);
    type Row = (
        Uuid,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<serde_json::Value>,
    );
    let row: Option<Row> = match arsenal_store::query_as(
        "SELECT r.id, r.key, r.repo_type::text, c.rclass, \
                COALESCE(c.package_type, r.format::text), c.config \
         FROM repositories r LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.key = $1 AND r.key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    {
        Ok(row) => row,
        Err(e) => {
            tracing::warn!(error = %e, key, "Format hooks could not resolve the repository");
            return None;
        }
    };
    let found = row.map(|(id, key, repo_type, rclass, pkg, config)| FmtRepo {
        id,
        key,
        rclass: rclass.unwrap_or(repo_type),
        package_type: pkg.unwrap_or_default().to_ascii_lowercase(),
        config: config.unwrap_or_else(|| serde_json::json!({})),
    });
    let mut cache = cache().write().await;
    if cacheable(
        found.is_some(),
        generation,
        GENERATION.load(Ordering::SeqCst),
    ) {
        cache.insert(key.to_string(), (found.clone(), Instant::now()));
    } else {
        cache.remove(key);
    }
    found
}

async fn resolve(state: &SharedState, key: &str) -> Option<(FmtRepo, &'static dyn FormatHooks)> {
    let repo = repo(state, key).await?;
    let hooks = hooks_for(&repo.package_type)?;
    Some((repo, hooks))
}

// ------------------------------------------------------------------ hooks ----

/// H10: before a content deploy into `key` (the resolved target, never a
/// virtual). `path` is decoded; a hook may rewrite it.
pub async fn before_deploy(
    state: &SharedState,
    key: &str,
    path: &mut String,
    props: &Properties,
) -> Option<Response> {
    let (repo, hooks) = resolve(state, key).await?;
    let requested = path.clone();
    let answer = hooks
        .before_deploy(
            state,
            Deploy {
                repo: &repo,
                path,
                props,
            },
        )
        .await;
    if answer.is_none() && !same_folder(&requested, path) {
        // A rewrite renames the file; it never moves it to another folder,
        // where the caller's path-scoped permissions may differ.
        tracing::warn!(key, from = %requested, to = %path, "format hook moved a deploy");
        return Some(
            ArtifactoryError::bad_request(format!("Invalid deploy path '{requested}'"))
                .into_response(),
        );
    }
    answer
}

/// Whether `a` and `b` name files of the same folder.
pub fn same_folder(a: &str, b: &str) -> bool {
    let folder = |p: &str| {
        p.trim_matches('/')
            .rsplit_once('/')
            .map(|(f, _)| f.to_string())
            .unwrap_or_default()
    };
    folder(a) == folder(b)
}

/// The still-encoded deploy path after [`before_deploy`]: unchanged when
/// the hook kept the path, else `path` re-encoded segment by segment.
pub fn reencode(clean: &str, path: &str) -> String {
    let unchanged = urlencoding::decode(clean).is_ok_and(|d| d == path);
    if unchanged {
        return clean.to_string();
    }
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// After a successful deploy that is not a client's (seeded files):
/// schedules the index of the scope the path dirties; returns at once.
pub fn after_deploy(state: &SharedState, key: &str, path: &str) {
    schedule(state, key, path);
}

/// H11/H12: after a successful client deploy. A format may still refuse
/// the stored content (`Some`: answered instead of the `201`); otherwise
/// runs the format's deploy bookkeeping, then schedules indexing like
/// [`after_deploy`].
pub async fn deployed(
    state: &SharedState,
    key: &str,
    path: &str,
    declared: &Declared,
) -> Option<Response> {
    if let Some((repo, hooks)) = resolve(state, key).await {
        if let Some(refusal) = hooks.refuse_stored(state, &repo, path).await {
            return Some(refusal);
        }
        hooks.after_deploy(state, &repo, path, declared).await;
    }
    schedule(state, key, path);
    None
}

/// H16: after a successful content delete (file or folder).
pub async fn after_delete(state: &SharedState, key: &str, path: &str) {
    if let Some((repo, hooks)) = resolve(state, key).await {
        hooks.after_delete(state, &repo, path).await;
    }
    schedule(state, key, path);
}

fn schedule(state: &SharedState, key: &str, path: &str) {
    let (state, key, path) = (state.clone(), key.to_string(), path.to_string());
    tokio::spawn(async move {
        let Some((repo, hooks)) = resolve(&state, &key).await else {
            return;
        };
        let Some(scope) = hooks.index_scope(&path) else {
            return;
        };
        // An index file the indexer wrote never re-triggers indexing.
        if props::is_generated(&state, repo.id, &path).await {
            return;
        }
        queue::enqueue(&state, repo.id, &scope).await;
    });
}

/// H13: before a content read (`GET`/`HEAD`) of `key`.
pub async fn before_read(
    state: &SharedState,
    key: &str,
    method: &Method,
    path: &str,
) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let (repo, hooks) = resolve(state, key).await?;
    hooks.before_read(state, &repo, method, path).await
}

/// H14: after a content read of `key`.
pub async fn after_read(
    state: &SharedState,
    key: &str,
    path: &str,
    response: Response,
) -> Response {
    match resolve(state, key).await {
        Some((repo, hooks)) => hooks.after_read(state, &repo, path, response).await,
        None => response,
    }
}

/// Rebuild one scope of a repository: the index queue's worker body.
pub(crate) async fn build(state: &SharedState, repo_id: Uuid, scope: &str) -> Result<(), String> {
    let key: Option<String> =
        arsenal_store::query_scalar("SELECT key FROM repositories WHERE id = $1")
            .bind(repo_id)
            .fetch_optional(&state.db)
            .await
            .map_err(|e| e.to_string())?;
    let Some(key) = key else {
        return Ok(()); // the repository is gone
    };
    match resolve(state, &key).await {
        Some((repo, hooks)) => hooks.build_index(state, &repo, scope).await,
        None => Ok(()),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_found_repository_from_an_uninterrupted_lookup_is_cached() {
        assert!(cacheable(true, 3, 3));
        assert!(!cacheable(false, 3, 3), "a miss is never cached");
        assert!(
            !cacheable(true, 3, 4),
            "an invalidation ran during the lookup"
        );
    }

    #[test]
    fn a_rewrite_stays_in_its_folder() {
        assert!(same_folder(
            "g/a/1-SNAPSHOT/a-1-SNAPSHOT.jar",
            "/g/a/1-SNAPSHOT/a-1-20260101.000000-1.jar"
        ));
        assert!(same_folder("a.txt", "b.txt"));
        assert!(!same_folder("g/a/1/a.jar", "secret/a.jar"));
        assert!(!same_folder("a.txt", "x/a.txt"));
    }

    #[test]
    fn hooks_are_registered_per_package_type() {
        for pkg in [
            "maven", "gradle", "ivy", "sbt", "p2", "cargo", "cran", "debian",
        ] {
            assert!(hooks_for(pkg).is_some(), "{pkg}");
        }
        for pkg in ["npm", "pypi", "docker", "generic", ""] {
            assert!(hooks_for(pkg).is_none(), "{pkg}");
        }
    }

    struct Fake;

    #[async_trait]
    impl FormatHooks for Fake {
        fn index_scope(&self, path: &str) -> Option<String> {
            path.strip_suffix(".deb").map(|_| String::new())
        }
    }

    fn fake_repo() -> FmtRepo {
        FmtRepo {
            id: Uuid::nil(),
            key: "r".into(),
            rclass: "local".into(),
            package_type: "fake".into(),
            config: serde_json::json!({}),
        }
    }

    #[tokio::test]
    async fn default_hooks_change_nothing() {
        let state = crate::compat::tests::test_state();
        let repo = fake_repo();
        let mut path = "a/b.deb".to_string();
        let props: Properties = vec![("k".into(), vec!["v".into()])];
        let deploy = Deploy {
            repo: &repo,
            path: &mut path,
            props: &props,
        };
        assert!(Fake.before_deploy(&state, deploy).await.is_none());
        assert_eq!(path, "a/b.deb");
        assert!(Fake
            .before_read(&state, &repo, &Method::GET, "x")
            .await
            .is_none());
        let resp = axum::response::IntoResponse::into_response(axum::http::StatusCode::IM_A_TEAPOT);
        let resp = Fake.after_read(&state, &repo, "x", resp).await;
        assert_eq!(resp.status(), axum::http::StatusCode::IM_A_TEAPOT);
        assert_eq!(Fake.build_index(&state, &repo, "").await, Ok(()));
        assert_eq!(Fake.index_scope("a/b.deb"), Some(String::new()));
        assert_eq!(Fake.index_scope("a/b.txt"), None);
        Fake.after_deploy(&state, &repo, "a/b.deb", &Declared::default())
            .await;
        assert!(Fake.refuse_stored(&state, &repo, "a/b.deb").await.is_none());
        Fake.after_delete(&state, &repo, "a/b.deb").await;
    }

    #[test]
    fn a_kept_path_keeps_its_encoding() {
        assert_eq!(reencode("a/b%20c.deb", "a/b c.deb"), "a/b%20c.deb");
        assert_eq!(reencode("a/b+c", "a/b+c"), "a/b+c");
        assert_eq!(
            reencode(
                "g/a/1.0-SNAPSHOT/a-1.0-SNAPSHOT.jar",
                "g/a/1.0-SNAPSHOT/a 1.jar"
            ),
            "g/a/1.0-SNAPSHOT/a%201.jar"
        );
    }

    #[tokio::test]
    async fn non_read_methods_skip_the_read_hook() {
        let state = crate::compat::tests::test_state();
        assert!(before_read(&state, "any", &Method::PUT, "p")
            .await
            .is_none());
        assert!(before_read(&state, "any", &Method::DELETE, "p")
            .await
            .is_none());
    }

    #[tokio::test]
    async fn cache_invalidation_forgets_a_key() {
        cache()
            .write()
            .await
            .insert("cached-key".into(), (Some(fake_repo()), Instant::now()));
        let state = crate::compat::tests::test_state();
        assert_eq!(repo(&state, "cached-key").await, Some(fake_repo()));
        invalidate("cached-key").await;
        assert!(!cache().read().await.contains_key("cached-key"));
    }
}
