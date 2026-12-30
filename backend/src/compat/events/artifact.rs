//! Artifact-domain events raised by the content handlers
//! (REQ-INTEGRATIONS-006, 007, 008): one call per seam into [`super::emit`].
//!
//! - `deployed` after a successful deploy ([`deployed`]);
//! - `copied` / `moved` per item of a copy or move ([`transferred`]),
//!   matched on the source repository;
//! - `deleted` after a successful delete of a file ([`Watch`]);
//! - `cached` once a remote read has filled the remote's cache ([`Watch`]).
//!
//! A copy or move runs its reads, writes and deletes as internal requests
//! through the content handler; those carry [`Quiet`] so they raise neither
//! `deployed` nor `deleted` (a copy emits only `copied`, a move only
//! `moved`).

use std::time::Duration;

use axum::http::Method;
use serde_json::{json, Value};

use super::{emit, CompatEvent, UserContext};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::content::deploy::{find_item, Item};
use crate::compat::content::rewrite::RepoKind;

/// Request extension of the internal requests a copy or move sends through
/// the content handler: they raise no artifact events of their own.
#[derive(Debug, Clone, Copy)]
pub struct Quiet;

/// How long a remote read is watched for its cache entry to appear (a
/// streamed body is committed to the cache once the client has read it).
const CACHE_WAIT: Duration = Duration::from_secs(30);
const CACHE_POLL: Duration = Duration::from_millis(250);

/// `data.user_context` of an event caused by `caller` (`created_by` names
/// the user when the request carried no resolved principal).
pub fn user_context(
    caller: Option<&AuthExtension>,
    created_by: Option<&str>,
) -> Option<UserContext> {
    let id = created_by
        .map(str::to_string)
        .or_else(|| caller.map(|c| c.username.clone()))?;
    Some(UserContext {
        id,
        is_token: caller.is_some_and(|c| c.is_api_token),
        realm: "internal".into(),
    })
}

/// `data` of an artifact event about `item` of repository `repo`.
pub fn item_data(repo: &str, item: &Item) -> Value {
    let path = item.path.trim_start_matches('/');
    let name = path.rsplit('/').next().unwrap_or(path);
    json!({
        "repo_key": repo,
        "path": path,
        "name": name,
        "sha256": item.sha256.trim(),
        "size": item.size,
    })
}

/// `artifact.deployed` after a successful deploy of `item` into `repo`.
/// `base` is the request's `<origin>/artifactory`.
pub async fn deployed(
    state: &SharedState,
    caller: Option<&AuthExtension>,
    base: &str,
    repo: &str,
    item: &Item,
) {
    let origin = base.strip_suffix("/artifactory").unwrap_or(base);
    let mut ev = CompatEvent::new("artifact", "deployed", item_data(repo, item))
        .repo(repo)
        .origin(origin);
    if let Some(actor) = user_context(caller, item.created_by.as_deref()) {
        ev = ev.actor(actor);
    }
    emit(state, ev).await;
}

/// `artifact.copied` / `artifact.moved` (`event_type`) of the source item
/// `item` of `src_repo`, written to `dst_repo`/`dst_path`.
#[allow(clippy::too_many_arguments)]
pub async fn transferred(
    state: &SharedState,
    caller: Option<&AuthExtension>,
    base: &str,
    event_type: &str,
    src_repo: &str,
    item: &Item,
    dst_repo: &str,
    dst_path: &str,
) {
    let data = transfer_data(src_repo, item, dst_repo, dst_path);
    raise(state, caller, None, base, event_type, src_repo, data).await;
}

/// `data` of a copy or move: the source item plus `source_repo_path` and
/// `target_repo_path` as `<repo>/<path>`.
pub fn transfer_data(src_repo: &str, item: &Item, dst_repo: &str, dst_path: &str) -> Value {
    let mut data = item_data(src_repo, item);
    let src_path = item.path.trim_start_matches('/');
    data["source_repo_path"] = json!(format!("{src_repo}/{src_path}"));
    data["target_repo_path"] = json!(format!("{dst_repo}/{}", dst_path.trim_start_matches('/')));
    data
}

async fn raise(
    state: &SharedState,
    caller: Option<&AuthExtension>,
    created_by: Option<&str>,
    base: &str,
    event_type: &str,
    repo: &str,
    data: Value,
) {
    let origin = base.strip_suffix("/artifactory").unwrap_or(base);
    let mut ev = CompatEvent::new("artifact", event_type, data)
        .repo(repo)
        .origin(origin);
    if let Some(actor) = user_context(caller, created_by) {
        ev = ev.actor(actor);
    }
    emit(state, ev).await;
}

/// What a content request may raise once it has been answered, prepared
/// before it is forwarded (a deleted item has to be read while it exists).
#[derive(Debug, Default)]
pub struct Watch {
    /// The request is an internal step of a copy or move.
    pub quiet: bool,
    kind: Option<Pending>,
}

#[derive(Debug)]
enum Pending {
    /// A file delete: the item as it was.
    Delete { repo: String, item: Item },
    /// A remote read of a path the remote had not cached yet.
    Cache { remote: String, path: String },
}

/// The remote whose cache a read of `target` fills: the remote itself, or
/// the remote behind a `<remote>-cache` key.
pub fn cache_remote<'a>(
    target: &'a str,
    repo: Option<&RepoKind>,
    cache_of: Option<&RepoKind>,
) -> Option<&'a str> {
    match (repo, cache_of) {
        (Some(r), _) if r.repo_type == "remote" => Some(target),
        (None, Some(r)) if r.repo_type == "remote" => target.strip_suffix("-cache"),
        _ => None,
    }
}

impl Watch {
    /// Prepare the events of `method` on `target`/`path`. Costs nothing
    /// beyond one indexed query unless an enabled subscription wants them.
    pub async fn prepare(
        state: &SharedState,
        quiet: bool,
        method: &Method,
        target: &str,
        path: &str,
        repo: Option<&RepoKind>,
        cache_of: Option<&RepoKind>,
    ) -> Self {
        let mut watch = Watch { quiet, kind: None };
        if quiet {
            return watch;
        }
        if *method == Method::DELETE && repo.is_some() {
            if super::emit::wanted(&state.db, "artifact", "deleted").await {
                watch.kind = find_item(state, target, path)
                    .await
                    .map(|item| Pending::Delete {
                        repo: target.to_string(),
                        item,
                    });
            }
        } else if *method == Method::GET {
            let Some(remote) = cache_remote(target, repo, cache_of) else {
                return watch;
            };
            let Some(proxy) = state.proxy_service.as_deref() else {
                return watch;
            };
            if super::emit::wanted(&state.db, "artifact", "cached").await
                && proxy.fresh_cache_validator(remote, path).await.is_none()
            {
                watch.kind = Some(Pending::Cache {
                    remote: remote.to_string(),
                    path: path.trim_start_matches('/').to_string(),
                });
            }
        }
        watch
    }

    /// `artifact.deployed` of a successful deploy, unless the deploy is an
    /// internal step of a copy or move.
    pub async fn deployed(
        &self,
        state: &SharedState,
        caller: Option<&AuthExtension>,
        base: &str,
        repo: &str,
        item: &Item,
    ) {
        if !self.quiet {
            deployed(state, caller, base, repo, item).await;
        }
    }

    /// Raise what the answered request caused (`status` the native answer).
    pub async fn finish(
        &mut self,
        state: &SharedState,
        caller: Option<&AuthExtension>,
        base: &str,
        status: axum::http::StatusCode,
    ) {
        if !status.is_success() {
            return;
        }
        match self.kind.take() {
            Some(Pending::Delete { repo, item }) => {
                let data = item_data(&repo, &item);
                raise(state, caller, None, base, "deleted", &repo, data).await;
            }
            Some(Pending::Cache { remote, path }) => {
                let state = state.clone();
                let caller = caller.cloned();
                let base = base.to_string();
                tokio::spawn(async move {
                    cached(&state, caller.as_ref(), &base, &remote, &path).await;
                });
            }
            None => {}
        }
    }
}

/// `artifact.cached` once the remote's cache holds `path` (polled: a
/// streamed read commits the entry after the body has been sent).
async fn cached(
    state: &SharedState,
    caller: Option<&AuthExtension>,
    base: &str,
    remote: &str,
    path: &str,
) {
    let Some(proxy) = state.proxy_service.as_deref() else {
        return;
    };
    let deadline = tokio::time::Instant::now() + CACHE_WAIT;
    let sha256 = loop {
        if let Some(sha) = proxy.fresh_cache_validator(remote, path).await {
            break sha;
        }
        if tokio::time::Instant::now() >= deadline {
            return;
        }
        tokio::time::sleep(CACHE_POLL).await;
    };
    let size = proxy.fresh_cached_size(remote, path).await.unwrap_or(0);
    let data = cached_data(remote, path, &sha256, size);
    raise(state, caller, None, base, "cached", remote, data).await;
}

/// `data` of `artifact.cached`.
pub fn cached_data(remote: &str, path: &str, sha256: &str, size: u64) -> Value {
    let path = path.trim_start_matches('/');
    let name = path.rsplit('/').next().unwrap_or(path);
    json!({
        "repo_key": remote,
        "path": path,
        "name": name,
        "sha256": sha256.trim(),
        "size": size,
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str) -> Item {
        Item {
            path: path.into(),
            size: 22,
            sha1: None,
            md5: None,
            sha256: "ab ".into(),
            mime_type: "text/plain".into(),
            created: chrono::Utc::now(),
            created_by: Some("admin".into()),
        }
    }

    fn kind(t: &str) -> RepoKind {
        RepoKind {
            format: "generic".into(),
            repo_type: t.into(),
        }
    }

    #[test]
    fn transfer_data_names_source_and_target() {
        let d = transfer_data("src", &item("/d1/b.txt"), "dst", "/d3/c.txt");
        assert_eq!(d["repo_key"], "src");
        assert_eq!(d["path"], "d1/b.txt");
        assert_eq!(d["name"], "b.txt");
        assert_eq!(d["source_repo_path"], "src/d1/b.txt");
        assert_eq!(d["target_repo_path"], "dst/d3/c.txt");
    }

    #[test]
    fn cache_remote_is_the_remote_or_the_remote_behind_its_cache() {
        let remote = kind("remote");
        let local = kind("local");
        assert_eq!(cache_remote("r", Some(&remote), None), Some("r"));
        assert_eq!(cache_remote("r-cache", None, Some(&remote)), Some("r"));
        assert_eq!(cache_remote("l", Some(&local), None), None);
        assert_eq!(cache_remote("l-cache", None, Some(&local)), None);
        assert_eq!(cache_remote("x", None, None), None);
    }

    #[test]
    fn cached_data_has_the_item_keys() {
        assert_eq!(
            cached_data("rem", "/x/up.txt", "ab ", 16),
            json!({"repo_key": "rem", "path": "x/up.txt", "name": "up.txt", "sha256": "ab", "size": 16})
        );
    }

    #[test]
    fn item_data_has_the_delivered_keys() {
        let d = item_data("src", &item("/dir/a.txt"));
        assert_eq!(
            d,
            json!({"repo_key": "src", "path": "dir/a.txt", "name": "a.txt", "sha256": "ab", "size": 22})
        );
        assert_eq!(item_data("src", &item("top.txt"))["name"], "top.txt");
    }

    #[test]
    fn user_context_prefers_the_uploader_and_flags_tokens() {
        let token = AuthExtension {
            username: "bot".into(),
            is_api_token: true,
            ..Default::default()
        };
        let u = user_context(Some(&token), Some("admin")).unwrap();
        assert_eq!(
            (u.id.as_str(), u.is_token, u.realm.as_str()),
            ("admin", true, "internal")
        );
        assert_eq!(user_context(Some(&token), None).unwrap().id, "bot");
        assert!(!user_context(None, Some("admin")).unwrap().is_token);
        assert!(user_context(None, None).is_none());
    }
}
