//! Virtual and remote-cache repository keys in AQL `repo` criteria (part of
//! hook **H5**, PLAN-rest 4.2).
//!
//! - `"repo":"<virtual>"` resolves to the items of its members
//!   (REQ-AF-SEARCH-017): the `find` criteria are rewritten so the key
//!   becomes the `$or` of the member keys (nested virtuals walked, cycles
//!   cut), a remote member as its cache `<remote>-cache`.
//! - `"repo":"<remote>-cache"` answers the files in the remote's proxy
//!   cache, reported with that key and with their SHA-1/MD5 (computed from
//!   the cached body for the rows the criteria select).
//!
//! The jf CLI resolves a build's dependency checksums with exactly such a
//! query on the resolution (virtual) repository (`jf npm` native, `jf pnpm`,
//! `jf pipenv`: REQ-JF-CLI-LATER-010, 012, 034).
//!
//! - A property search on `@npm.*` also reads the proxy caches of the npm
//!   remotes the caller may read: a cached tarball carries the derived
//!   `npm.name`/`npm.version`, as Artifactory stamps them on cached npm
//!   packages. `jf yarn` (Yarn 2+) resolves dependency checksums that way
//!   (REQ-JF-CLI-LATER-014).
//!
//! The rewrite runs on the query text, before the base parser, so it keeps
//! working once the core wave's own virtual expansion lands: that one then
//! finds no virtual key left.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use futures::StreamExt as _;
use serde_json::{Map, Value};

use super::aql_ext::{chain, repo_criteria};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::aql::eval::{self, split_path, Item};
use crate::compat::aql::parser::{self, Criteria, Op, Subject};
use crate::compat::content::rewrite::cache_base;
use crate::compat::nexus::content::assets::Digests;
use crate::models::repository::RepositoryType;
use crate::services::repository_service::RepositoryService;

/// Cached files one `<remote>-cache` key contributes at most.
const CACHE_ROW_CAP: usize = 5_000;
/// Rows whose SHA-1/MD5 are computed from the cached body per query.
const DIGEST_ROW_CAP: usize = 64;
/// Largest cached body hashed for its SHA-1/MD5.
const DIGEST_MAX_BYTES: i64 = 64 * 1024 * 1024;
/// Repositories listed to find the npm remotes a property search reads.
const NPM_REMOTE_SCAN_CAP: i64 = 1_000;
/// How deep nested virtual repositories are walked.
const MAX_VIRTUAL_DEPTH: usize = 8;

// ------------------------------------------------------------ pure parts ----

/// The key a `repo` criterion compares with `$eq`, as written in JSON: a
/// plain string or `{"$eq": "<key>"}`.
fn eq_key(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => Some(s),
        Value::Object(o) if o.len() == 1 => o.get("$eq").and_then(Value::as_str),
        _ => None,
    }
}

/// `v` with every `"repo": <key>` whose key `members` names replaced by the
/// `$or` of the member keys. An object holding other criteria next to the
/// key becomes `{"$and":[{"$or":[...]},{<the others>}]}`, so no criterion
/// can clash with an existing `$or`/`$and` of the same object.
pub fn rewrite_value(v: Value, members: &BTreeMap<String, Vec<String>>) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.into_iter().map(|v| rewrite_value(v, members)).collect()),
        Value::Object(o) => {
            let target = o
                .get("repo")
                .and_then(eq_key)
                .and_then(|k| members.get(k))
                .filter(|m| !m.is_empty())
                .cloned();
            let mut rest: Map<String, Value> = o
                .into_iter()
                .map(|(k, v)| (k, rewrite_value(v, members)))
                .collect();
            let Some(keys) = target else {
                return Value::Object(rest);
            };
            rest.remove("repo");
            let any: Vec<Value> = keys
                .into_iter()
                .map(|k| serde_json::json!({ "repo": k }))
                .collect();
            let or = serde_json::json!({ "$or": any });
            if rest.is_empty() {
                or
            } else {
                serde_json::json!({ "$and": [or, Value::Object(rest)] })
            }
        }
        other => other,
    }
}

/// `text` with the `find` criteria of an items query rewritten by
/// [`rewrite_value`]; `None` when there is nothing to rewrite or the text is
/// not an items query with JSON criteria.
pub fn rewrite_find(text: &str, members: &BTreeMap<String, Vec<String>>) -> Option<String> {
    if members.is_empty() {
        return None;
    }
    let ch = chain(text)?;
    if ch.domain != "items" {
        return None;
    }
    let find = ch.calls.iter().find(|c| c.name == "find")?;
    let args: Value = serde_json::from_str(find.args.trim()).ok()?;
    let rewritten = rewrite_value(args.clone(), members);
    if rewritten == args {
        return None;
    }
    Some(format!(
        "{}.find({}){}",
        &text[..find.span.0],
        rewritten,
        &text[find.span.1..]
    ))
}

/// The keys the criteria compare `repo` with by `$eq`.
pub fn repo_eq_keys(c: &Criteria) -> BTreeSet<String> {
    let mut all = Vec::new();
    repo_criteria(c, &mut all);
    all.into_iter()
        .filter(|(op, _)| *op == Op::Eq)
        .map(|(_, k)| k)
        .collect()
}

/// Whether any criterion compares an `npm.*` property (`@npm.name`, ...).
pub fn mentions_npm_property(c: &Criteria) -> bool {
    match c {
        Criteria::And(all) | Criteria::Or(all) | Criteria::Msp(all) => {
            all.iter().any(mentions_npm_property)
        }
        Criteria::Cmp(Subject::Property(p), ..) => p.starts_with("npm."),
        Criteria::Cmp(..) => false,
    }
}

/// The `npm.name`/`npm.version` properties derived from an npm tarball
/// path (none for any other path).
pub fn npm_properties(path: &str) -> Vec<(String, String)> {
    crate::compat::npm::tarball_coords(path)
        .map(|(name, version)| {
            vec![
                ("npm.name".to_string(), name),
                ("npm.version".to_string(), version),
            ]
        })
        .unwrap_or_default()
}

/// The AQL row of a cached file of `<remote>-cache` (`key`) at the
/// Artifactory path `path`; checksums other than SHA-256 come later.
pub fn cache_row(
    key: &str,
    path: &str,
    e: &crate::services::proxy_service::CachedArtifactEntry,
) -> Item {
    let (parent, name) = split_path(path);
    Item {
        ext: Default::default(),
        repo: key.to_string(),
        path: parent,
        name,
        folder: false,
        size: e.size_bytes,
        created: e.cached_at,
        modified: e.cached_at,
        md5: None,
        sha1: None,
        sha256: Some(e.checksum_sha256.trim().to_ascii_lowercase()),
        properties: Vec::new(),
    }
}

// ------------------------------------------------------------- I/O parts ----

/// Leaf member keys of the virtual `id` (remote members as `<key>-cache`),
/// in resolution order, without duplicates.
async fn leaves(service: &RepositoryService, id: uuid::Uuid) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::from([id]);
    let mut stack = vec![(id, 0usize)];
    while let Some((vid, depth)) = stack.pop() {
        let members = service.get_virtual_members(vid).await.unwrap_or_default();
        // Pushed in reverse, so the first member is walked first.
        let mut nested = Vec::new();
        for m in members {
            match m.repo_type {
                RepositoryType::Virtual => {
                    if depth < MAX_VIRTUAL_DEPTH && seen.insert(m.id) {
                        nested.push((m.id, depth + 1));
                    }
                }
                RepositoryType::Remote => out.push(format!("{}-cache", m.key)),
                _ => out.push(m.key),
            }
        }
        stack.extend(nested.into_iter().rev());
    }
    let mut unique = HashSet::new();
    out.retain(|k| unique.insert(k.clone()));
    out
}

/// The virtual repositories among `keys`, each with its leaf members.
async fn virtual_members(
    state: &SharedState,
    keys: &BTreeSet<String>,
) -> BTreeMap<String, Vec<String>> {
    let service = RepositoryService::new(state.db.clone());
    let mut out = BTreeMap::new();
    for key in keys {
        if let Ok(repo) = service.get_by_key(key).await {
            if repo.repo_type == RepositoryType::Virtual {
                out.insert(key.clone(), leaves(&service, repo.id).await);
            }
        }
    }
    out
}

/// SHA-1 and MD5 of a remote's cached body, streamed; `None` for a coded or
/// too large body, or one that no longer matches its SHA-256.
async fn body_digests(
    proxy: &crate::services::proxy_service::ProxyService,
    remote: &str,
    cache_path: &str,
    sha256: &str,
) -> Option<(String, String)> {
    let (meta, mut body) = proxy
        .cached_body_stream_ignoring_expiry(remote, cache_path)
        .await
        .ok()??;
    if meta.content_encoding.is_some() || meta.size_bytes > DIGEST_MAX_BYTES {
        return None;
    }
    let mut d = Digests::default();
    let mut sha256_of = <sha2::Sha256 as sha2::Digest>::new();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.ok()?;
        d.update(&chunk);
        sha2::Digest::update(&mut sha256_of, &chunk);
    }
    let (md5, sha1, _) = d.finish();
    let actual = hex::encode(sha2::Digest::finalize(sha256_of));
    actual.eq_ignore_ascii_case(sha256).then_some((sha1, md5))
}

/// The rows of every `<remote>-cache` key among `keys` the caller may read
/// (no repository of that exact key exists). Rows the criteria select get
/// their SHA-1/MD5.
async fn cache_rows(
    state: &SharedState,
    user: &AuthExtension,
    criteria: &Criteria,
    keys: &BTreeSet<String>,
) -> Vec<Item> {
    let Some(proxy) = state.proxy_service.clone() else {
        return Vec::new();
    };
    let service = RepositoryService::new(state.db.clone());
    let criteria = eval::effective(criteria);
    let mut rows = Vec::new();
    let mut hashed = 0usize;
    for key in keys {
        let Some(base) = cache_base(key) else {
            continue;
        };
        if service.get_by_key(key).await.is_ok() {
            continue;
        }
        let Ok(remote) = service.get_by_key(base).await else {
            continue;
        };
        if remote.repo_type != RepositoryType::Remote {
            continue;
        }
        let readable =
            crate::compat::auth::readable_repos_named(state, Some(user), &[base.to_string()])
                .await
                .unwrap_or_default();
        if readable.is_empty() {
            continue;
        }
        let npm = crate::compat::npm::is_npm(remote.format.as_key());
        let mut paths = proxy.list_cached_paths(base).await;
        paths.truncate(CACHE_ROW_CAP);
        for e in proxy.load_cached_entries(base, &paths).await {
            let path = if npm {
                crate::compat::npm::artifactory_path(&e.path)
            } else {
                e.path.clone()
            };
            let mut item = cache_row(key, &path, &e);
            if npm {
                item.properties = npm_properties(&path);
            }
            if hashed < DIGEST_ROW_CAP && eval::matches(&criteria, &item, &[]) {
                hashed += 1;
                if let Some((sha1, md5)) =
                    body_digests(&proxy, base, &e.path, &e.checksum_sha256).await
                {
                    item.sha1 = Some(sha1);
                    item.md5 = Some(md5);
                }
            }
            rows.push(item);
        }
    }
    rows
}

/// `<remote>-cache` of every npm remote the caller may read and the
/// criteria do not exclude by `repo`.
async fn npm_cache_keys(
    state: &SharedState,
    user: &AuthExtension,
    criteria: &Criteria,
) -> BTreeSet<String> {
    let Ok((repos, _)) =
        crate::compat::auth::readable_repos_counted(state, Some(user), NPM_REMOTE_SCAN_CAP).await
    else {
        return BTreeSet::new();
    };
    repos
        .into_iter()
        .filter(|r| {
            r.repo_type == RepositoryType::Remote && crate::compat::npm::is_npm(r.format.as_key())
        })
        .map(|r| format!("{}-cache", r.key))
        .filter(|k| eval::repo_may_match(criteria, k))
        .collect()
}

/// The query text with virtual keys expanded, and the remote-cache rows it
/// can match. Text the base parser refuses is returned unchanged.
pub async fn expand(
    state: &SharedState,
    user: &AuthExtension,
    text: String,
) -> (String, Vec<Item>) {
    let Ok(q) = parser::parse(&text) else {
        return (text, Vec::new());
    };
    let members = virtual_members(state, &repo_eq_keys(&q.criteria)).await;
    let (text, q) = match rewrite_find(&text, &members) {
        Some(t) => match parser::parse(&t) {
            Ok(q2) => (t, q2),
            Err(_) => (text, q),
        },
        None => (text, q),
    };
    let mut keys = repo_eq_keys(&q.criteria);
    if mentions_npm_property(&q.criteria) {
        keys.extend(npm_cache_keys(state, user, &q.criteria).await);
    }
    let rows = cache_rows(state, user, &q.criteria, &keys).await;
    (text, rows)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn members() -> BTreeMap<String, Vec<String>> {
        BTreeMap::from([(
            "v".to_string(),
            vec!["l".to_string(), "r-cache".to_string()],
        )])
    }

    #[test]
    fn a_virtual_key_becomes_the_or_of_its_members() {
        let v = rewrite_value(json!({"repo":"v"}), &members());
        assert_eq!(v, json!({"$or":[{"repo":"l"},{"repo":"r-cache"}]}));
        let v = rewrite_value(json!({"repo":{"$eq":"v"}}), &members());
        assert_eq!(v, json!({"$or":[{"repo":"l"},{"repo":"r-cache"}]}));
    }

    #[test]
    fn other_criteria_of_the_object_are_anded_without_clashing() {
        let v = rewrite_value(
            json!({"repo":"v","$or":[{"$and":[{"path":"a/-"},{"name":"a-1.tgz"}]}]}),
            &members(),
        );
        assert_eq!(
            v,
            json!({"$and":[
                {"$or":[{"repo":"l"},{"repo":"r-cache"}]},
                {"$or":[{"$and":[{"path":"a/-"},{"name":"a-1.tgz"}]}]}
            ]})
        );
    }

    #[test]
    fn unknown_keys_matches_and_empty_virtuals_stay() {
        let m = BTreeMap::from([("e".to_string(), Vec::new())]);
        for q in [
            json!({"repo":"l"}),
            json!({"repo":{"$match":"v*"}}),
            json!({"repo":"e"}),
        ] {
            assert_eq!(rewrite_value(q.clone(), &members()), q.clone());
            assert_eq!(rewrite_value(q.clone(), &m), q);
        }
    }

    #[test]
    fn nested_criteria_are_rewritten() {
        let v = rewrite_value(json!({"$or":[{"repo":"v"},{"repo":"x"}]}), &members());
        assert_eq!(
            v,
            json!({"$or":[{"$or":[{"repo":"l"},{"repo":"r-cache"}]},{"repo":"x"}]})
        );
    }

    #[test]
    fn the_find_call_is_rewritten_and_the_chain_kept() {
        let q = r#"items.find({"repo":"v","$or":[{"$and":[{"path":"is-number/-"},{"name":"is-number-7.0.0.tgz"}]}]}).include("repo","path","name","actual_sha1")"#;
        let t = rewrite_find(q, &members()).unwrap();
        assert!(t.starts_with("items.find({\"$and\":"), "{t}");
        assert!(
            t.ends_with(r#".include("repo","path","name","actual_sha1")"#),
            "{t}"
        );
        let parsed = parser::parse(&t).unwrap();
        assert_eq!(
            repo_eq_keys(&parsed.criteria),
            BTreeSet::from(["l".to_string(), "r-cache".to_string()])
        );
    }

    #[test]
    fn nothing_to_rewrite_is_none() {
        assert!(rewrite_find(r#"items.find({"repo":"l"})"#, &members()).is_none());
        assert!(rewrite_find(r#"items.find({"repo":"v"})"#, &BTreeMap::new()).is_none());
        assert!(rewrite_find(r#"builds.find({"repo":"v"})"#, &members()).is_none());
        assert!(rewrite_find("garbage", &members()).is_none());
    }

    #[test]
    fn repo_eq_keys_skip_other_operators() {
        let q = parser::parse(r#"items.find({"$or":[{"repo":"a"},{"repo":{"$match":"b*"}}]})"#)
            .unwrap();
        assert_eq!(repo_eq_keys(&q.criteria), BTreeSet::from(["a".to_string()]));
    }

    #[test]
    fn npm_property_criteria_are_found_at_any_depth() {
        let q = parser::parse(
            r#"items.find({"@npm.name":"is-number","$or":[{"@npm.version":"7.0.0"}]})"#,
        )
        .unwrap();
        assert!(mentions_npm_property(&q.criteria));
        let q = parser::parse(r#"items.find({"$and":[{"@pypi.name":"x"},{"name":"y"}]})"#).unwrap();
        assert!(!mentions_npm_property(&q.criteria));
    }

    #[test]
    fn npm_tarball_paths_carry_name_and_version() {
        assert_eq!(
            npm_properties("is-number/-/is-number-7.0.0.tgz"),
            vec![
                ("npm.name".to_string(), "is-number".to_string()),
                ("npm.version".to_string(), "7.0.0".to_string()),
            ]
        );
        assert_eq!(
            npm_properties("@s/pathy/-/@s/pathy-1.0.0.tgz")[0].1,
            "@s/pathy".to_string()
        );
        assert!(npm_properties("is-number").is_empty());
    }

    #[test]
    fn a_cache_row_carries_the_cache_key_and_the_entry() {
        let e = crate::services::proxy_service::CachedArtifactEntry {
            path: "is-number/-/is-number-7.0.0.tgz".into(),
            name: "is-number-7.0.0.tgz".into(),
            size_bytes: 3730,
            checksum_sha256: "ABC".into(),
            content_type: "application/octet-stream".into(),
            cached_at: chrono::Utc::now(),
        };
        let r = cache_row("r-cache", &e.path, &e);
        assert_eq!(
            (r.repo.as_str(), r.path.as_str(), r.name.as_str()),
            ("r-cache", "is-number/-", "is-number-7.0.0.tgz")
        );
        assert_eq!((r.size, r.sha256.as_deref()), (3730, Some("abc")));
        assert!(r.sha1.is_none() && !r.folder);
        let q = parser::parse(r#"items.find({"repo":"r-cache","name":"is-number-7.0.0.tgz"})"#)
            .unwrap();
        assert!(eval::matches(&eval::effective(&q.criteria), &r, &[]));
    }
}
