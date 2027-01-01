//! AQL extensions the base evaluator does not know (hook **H5** in
//! `compat/aql/mod.rs`, PLAN-rest 3.16):
//!
//! - `.transitive()` (REQ-LATER-MISC-003): validated the way the original
//!   does (items domain only, a single `repo` `$eq`, no `.sort`, no
//!   `.offset`) and stripped, so the base query answers. For a virtual (or a
//!   remote) repository the exact paths the query names are also resolved
//!   through its remote members: a hit is fetched with the native remote
//!   (which caches it) and answered as a row of the queried repository, so
//!   `jf rt dl` with `JFROG_CLI_TRANSITIVE_DOWNLOAD=true` finds a file that
//!   is not cached yet (REQ-JF-CLI-LATER-005).
//! - `stat.*` in `.include(...)` (REQ-LATER-MISC-004): the known statistics
//!   (smart-remote ones included) are accepted, an unknown one is `400`.
//!
//! A pure text pre-pass: whatever it does not recognise falls through to the
//! base parser unchanged, so it survives the core wave's AQL rewrite.

use std::collections::BTreeSet;

use chrono::Utc;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::aql::eval::{split_path, Item};
use crate::compat::aql::parser::{self, Criteria, Field, Op, Subject};
use crate::compat::error::ArtifactoryError;
use crate::models::repository::{Repository, RepositoryType};
use crate::services::repository_service::RepositoryService;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

pub const SORT_REFUSED: &str = "Sorting is not supported by AQL in transitive queries";
pub const OFFSET_REFUSED: &str =
    "When including the transitive property, offset is not supported by AQL";
pub const REPO_EQ_REQUIRED: &str = "When including the transitive property, the query must be \
     limited to a single repo, specified with the $eq operator";
pub const SINGLE_REPO: &str =
    "When including the transitive property, only a single repo can be specified";
pub const ITEMS_ONLY: &str = "Only the items domain can be used with the transitive property";

/// The `stat.*` fields an items query may include.
const STAT_FIELDS: [&str; 8] = [
    "downloads",
    "downloaded",
    "downloaded_by",
    "remote_downloads",
    "remote_downloaded",
    "remote_downloaded_by",
    "remote_origin",
    "remote_path",
];

/// Exact paths resolved upstream per transitive query, and the largest body
/// fetched for one (R26).
const MAX_TRANSITIVE_PATHS: usize = 32;
const MAX_TRANSITIVE_BYTES: usize = 64 * 1024 * 1024;

/// One `.name(args)` call of the method chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub name: String,
    pub args: String,
    /// Byte range of the whole `.name(args)` in the query text.
    pub span: (usize, usize),
}

/// The query's domain (`items`, `builds`, ...) and its method chain
/// (`find` first). `None` when the text is not a `domain.method(...)` chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    pub domain: String,
    pub calls: Vec<Call>,
}

/// Index just past the `)` closing the call whose arguments start at
/// `start` (right after `(`); parentheses inside JSON strings are skipped.
fn close_paren(text: &str, start: usize) -> Option<usize> {
    let (mut in_str, mut escaped, mut depth) = (false, false, 0usize);
    for (i, c) in text[start..].char_indices() {
        if in_str {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' => depth += 1,
            ')' if depth == 0 => return Some(start + i + 1),
            ')' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn skip_ws(text: &str, at: usize) -> usize {
    at + (text[at..].len() - text[at..].trim_start().len())
}

fn ident_end(text: &str, at: usize) -> usize {
    at + text[at..]
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(text.len() - at)
}

/// The method chain of `text`.
pub fn chain(text: &str) -> Option<Chain> {
    let mut at = skip_ws(text, 0);
    let end = ident_end(text, at);
    if end == at {
        return None;
    }
    let domain = text[at..end].to_string();
    at = end;
    let mut calls = Vec::new();
    loop {
        at = skip_ws(text, at);
        if at >= text.len() {
            break;
        }
        let start = at;
        if !text[at..].starts_with('.') {
            return None;
        }
        at = skip_ws(text, at + 1);
        let end = ident_end(text, at);
        if end == at {
            return None;
        }
        let name = text[at..end].to_string();
        at = skip_ws(text, end);
        if !text[at..].starts_with('(') {
            return None;
        }
        let close = close_paren(text, at + 1)?;
        calls.push(Call {
            name,
            args: text[at + 1..close - 1].to_string(),
            span: (start, close),
        });
        at = close;
    }
    (!calls.is_empty()).then_some(Chain { domain, calls })
}

/// The include list's `stat.*` fields that the original does not know.
pub fn unknown_stats(args: &str) -> Vec<String> {
    let Ok(list) = serde_json::from_str::<Vec<String>>(&format!("[{args}]")) else {
        return Vec::new();
    };
    list.into_iter()
        .filter(|f| {
            let f = f.strip_prefix("item.").unwrap_or(f);
            f.strip_prefix("stat.")
                .is_some_and(|s| s != "*" && !STAT_FIELDS.contains(&s))
        })
        .collect()
}

/// Every `repo` criterion: its operator and value.
pub(super) fn repo_criteria(c: &Criteria, out: &mut Vec<(Op, String)>) {
    match c {
        Criteria::And(all) | Criteria::Or(all) | Criteria::Msp(all) => {
            all.iter().for_each(|c| repo_criteria(c, out))
        }
        Criteria::Cmp(Subject::Field(Field::Repo), op, v) => out.push((*op, v.clone())),
        Criteria::Cmp(..) => {}
    }
}

/// The single repository a transitive query is limited to, or the
/// original's refusal.
pub fn transitive_repo(criteria: &Criteria) -> Result<String, &'static str> {
    let mut repos = Vec::new();
    repo_criteria(criteria, &mut repos);
    if repos.is_empty() || repos.iter().any(|(op, _)| *op != Op::Eq) {
        return Err(REPO_EQ_REQUIRED);
    }
    let keys: BTreeSet<String> = repos.into_iter().map(|(_, v)| v).collect();
    match keys.len() {
        1 => Ok(keys.into_iter().next().expect("one")),
        _ => Err(SINGLE_REPO),
    }
}

fn exact(c: &Criteria, field: Field) -> Option<&str> {
    match c {
        Criteria::Cmp(Subject::Field(f), Op::Eq | Op::Match, v)
            if *f == field && !v.contains(['*', '?']) =>
        {
            Some(v)
        }
        _ => None,
    }
}

fn walk(c: &Criteria, path: Option<&str>, name: Option<&str>, out: &mut Vec<String>) {
    match c {
        Criteria::Or(all) => all.iter().for_each(|c| walk(c, path, name, out)),
        Criteria::Cmp(..) => walk(&Criteria::And(vec![c.clone()]), path, name, out),
        Criteria::And(all) | Criteria::Msp(all) => {
            let path = all.iter().find_map(|c| exact(c, Field::Path)).or(path);
            let name = all.iter().find_map(|c| exact(c, Field::Name)).or(name);
            let nested: Vec<&Criteria> = all
                .iter()
                .filter(|c| !matches!(c, Criteria::Cmp(..)))
                .collect();
            if nested.is_empty() {
                if let (Some(p), Some(n)) = (path, name) {
                    let p = p.trim_matches('/');
                    let full = if p.is_empty() || p == "." {
                        n.to_string()
                    } else {
                        format!("{p}/{n}")
                    };
                    if !out.contains(&full) {
                        out.push(full);
                    }
                }
            } else {
                nested.into_iter().for_each(|c| walk(c, path, name, out));
            }
        }
    }
}

/// The exact repository-relative file paths the criteria name (a `path` and
/// a `name` without wildcards in the same `$and` branch).
pub fn exact_paths(criteria: &Criteria) -> Vec<String> {
    let mut out = Vec::new();
    walk(criteria, None, None, &mut out);
    out.truncate(MAX_TRANSITIVE_PATHS);
    out
}

/// What the pre-pass found: the text the base parser should see and, for a
/// transitive query, the repository it is limited to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub text: String,
    pub transitive_repo: Option<String>,
}

/// The pure part of [`intercept`].
pub fn prepare(text: &str) -> Result<Prepared, String> {
    let Some(ch) = chain(text) else {
        return Ok(Prepared {
            text: text.to_string(),
            transitive_repo: None,
        });
    };
    for c in ch.calls.iter().filter(|c| c.name == "include") {
        if let Some(bad) = unknown_stats(&c.args).into_iter().next() {
            return Err(format!("Failed to parse query: unknown field '{bad}'"));
        }
    }
    let Some(t) = ch.calls.iter().find(|c| c.name == "transitive") else {
        return Ok(Prepared {
            text: text.to_string(),
            transitive_repo: None,
        });
    };
    if ch.domain != "items" {
        return Err(ITEMS_ONLY.to_string());
    }
    if ch.calls.iter().any(|c| c.name == "sort") {
        return Err(SORT_REFUSED.to_string());
    }
    if ch.calls.iter().any(|c| c.name == "offset") {
        return Err(OFFSET_REFUSED.to_string());
    }
    let stripped = format!("{}{}", &text[..t.span.0], &text[t.span.1..]);
    // Anything the base parser refuses is its own error to give.
    let Ok(q) = parser::parse(&stripped) else {
        return Ok(Prepared {
            text: stripped,
            transitive_repo: None,
        });
    };
    let repo = transitive_repo(&q.criteria)?;
    Ok(Prepared {
        text: stripped,
        transitive_repo: Some(repo),
    })
}

/// Hook H5: the query text the base AQL handler evaluates, plus the rows a
/// transitive query resolved through remote members. A query that is not
/// transitive gets its virtual and `<remote>-cache` keys resolved
/// ([`super::aql_repos`]).
pub async fn intercept(
    state: &SharedState,
    user: &AuthExtension,
    text: String,
) -> ApiResult<(String, Vec<Item>)> {
    let prepared = prepare(&text).map_err(ArtifactoryError::bad_request)?;
    let Some(key) = prepared.transitive_repo else {
        let text = super::aql_conan::rewrite(state, prepared.text).await;
        return Ok(super::aql_repos::expand(state, user, text).await);
    };
    let rows = match parser::parse(&prepared.text) {
        Ok(q) => resolve_upstream(state, user, &key, &exact_paths(&q.criteria)).await,
        Err(_) => Vec::new(),
    };
    Ok((prepared.text, rows))
}

/// The remote repositories a transitive lookup of `repo` goes through.
async fn remotes_of(service: &RepositoryService, repo: Repository) -> Vec<Repository> {
    match repo.repo_type {
        RepositoryType::Remote => vec![repo],
        RepositoryType::Virtual => service
            .get_virtual_members(repo.id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.repo_type == RepositoryType::Remote)
            .collect(),
        _ => Vec::new(),
    }
}

/// Each path fetched through the first remote member that has it, as a row
/// of `key`. Nothing for a repository the caller may not read.
async fn resolve_upstream(
    state: &SharedState,
    user: &AuthExtension,
    key: &str,
    paths: &[String],
) -> Vec<Item> {
    let Some(proxy) = state.proxy_service.clone() else {
        return Vec::new();
    };
    if paths.is_empty() {
        return Vec::new();
    }
    let readable = crate::compat::auth::readable_repos_named(state, Some(user), &[key.to_string()])
        .await
        .unwrap_or_default();
    if readable.is_empty() {
        return Vec::new();
    }
    let service = RepositoryService::new(state.db.clone());
    let Ok(repo) = service.get_by_key(key).await else {
        return Vec::new();
    };
    let through_virtual = repo.repo_type == RepositoryType::Virtual;
    let remotes = remotes_of(&service, repo).await;
    let mut rows = Vec::new();
    for path in paths {
        for remote in &remotes {
            // A remote whose upstream is this server (core's `self_upstream`)
            // has a never-contacted placeholder URL: fill its cache from the
            // source first, as its GET/HEAD hook does; nothing there → next.
            if crate::compat::self_upstream::prepare(state, &remote.key, path).await
                == crate::compat::self_upstream::Prepared::Missing
            {
                continue;
            }
            if let Ok((body, _)) = proxy
                .fetch_artifact_capped(remote, path, MAX_TRANSITIVE_BYTES)
                .await
            {
                rows.push(row(
                    row_repo(key, &remote.key, through_virtual),
                    path,
                    &body,
                ));
                break;
            }
        }
    }
    rows
}

/// The `repo` of a transitive row. The base handler rewrites a virtual
/// `repo` criterion into its member keys (REQ-AF-SEARCH-017) before it
/// evaluates the rows, so a row resolved through a virtual names the remote
/// member that served it; a direct remote query keeps its own key.
pub fn row_repo<'a>(queried: &'a str, remote: &'a str, through_virtual: bool) -> &'a str {
    if through_virtual {
        remote
    } else {
        queried
    }
}

/// The AQL row of a file fetched for `key` at `path`.
pub fn row(key: &str, path: &str, body: &[u8]) -> Item {
    use md5::Digest as _;
    let (parent, name) = split_path(path);
    let now = Utc::now();
    Item {
        ext: Default::default(),
        repo: key.to_string(),
        path: parent,
        name,
        folder: false,
        size: body.len() as i64,
        created: now,
        modified: now,
        md5: Some(hex::encode(md5::Md5::digest(body))),
        sha1: Some(hex::encode(sha1::Sha1::digest(body))),
        sha256: Some(hex::encode(sha2::Sha256::digest(body))),
        properties: Vec::new(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn err(text: &str) -> String {
        prepare(text).unwrap_err()
    }

    #[test]
    fn plain_queries_pass_through_unchanged() {
        let q = r#"items.find({"repo":"r"}).include("name")"#;
        assert_eq!(
            prepare(q).unwrap(),
            Prepared {
                text: q.to_string(),
                transitive_repo: None
            }
        );
        assert_eq!(prepare("garbage").unwrap().text, "garbage");
    }

    #[test]
    fn transitive_is_stripped_and_names_its_repo() {
        let p = prepare(r#"items.find({"repo":"r"}) .transitive() .include("name")"#).unwrap();
        assert_eq!(p.text, r#"items.find({"repo":"r"})  .include("name")"#);
        assert_eq!(p.transitive_repo.as_deref(), Some("r"));
        assert!(parser::parse(&p.text).is_ok());
    }

    #[test]
    fn transitive_refusals_carry_the_original_texts() {
        assert_eq!(
            err(r#"items.find({"repo":"r"}).transitive().sort({"$asc":["name"]})"#),
            SORT_REFUSED
        );
        assert_eq!(
            err(r#"items.find({"repo":"r"}).transitive().offset(1)"#),
            OFFSET_REFUSED
        );
        assert_eq!(
            err(r#"items.find({"name":"t.txt"}).transitive()"#),
            REPO_EQ_REQUIRED
        );
        assert_eq!(
            err(r#"items.find({"repo":{"$match":"r*"}}).transitive()"#),
            REPO_EQ_REQUIRED
        );
        assert_eq!(
            err(r#"items.find({"$or":[{"repo":"a"},{"repo":"b"}]}).transitive()"#),
            SINGLE_REPO
        );
        assert_eq!(err("builds.find().transitive()"), ITEMS_ONLY);
    }

    #[test]
    fn the_same_repo_twice_is_one_repo() {
        let p = prepare(
            r#"items.find({"$or":[{"$and":[{"repo":"v","path":"d","name":"a"}]},{"$and":[{"repo":"v","path":"d","name":"b"}]}]}).transitive()"#,
        )
        .unwrap();
        assert_eq!(p.transitive_repo.as_deref(), Some("v"));
    }

    #[test]
    fn stat_fields_known_pass_unknown_refused() {
        assert!(prepare(
            r#"items.find({"repo":"r"}).include("name","stat.remote_downloads","stat.remote_downloaded","stat.remote_downloaded_by","stat.remote_origin","stat.remote_path","item.stat.downloads")"#
        )
        .is_ok());
        assert!(
            err(r#"items.find({"repo":"r"}).include("stat.remote_bogus_field")"#)
                .contains("stat.remote_bogus_field")
        );
    }

    #[test]
    fn chain_skips_parentheses_inside_strings() {
        let ch = chain(r#"items.find({"name":"a)b"}).transitive()"#).unwrap();
        assert_eq!(ch.domain, "items");
        assert_eq!(
            ch.calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["find", "transitive"]
        );
        assert!(chain("items.find(").is_none());
        assert!(chain("items").is_none());
    }

    #[test]
    fn exact_paths_follow_and_branches() {
        let q = parser::parse(
            r#"items.find({"repo":"v","$or":[{"$and":[{"path":{"$match":"d"},"name":{"$match":"h.txt"}}]},{"$and":[{"path":".","name":"top"}]},{"$and":[{"path":"d","name":"*.txt"}]}]})"#,
        )
        .unwrap();
        assert_eq!(exact_paths(&q.criteria), ["d/h.txt", "top"]);
        let q = parser::parse(r#"items.find({"repo":"v","path":"a/b","name":"c"})"#).unwrap();
        assert_eq!(exact_paths(&q.criteria), ["a/b/c"]);
        let q = parser::parse(r#"items.find({"repo":"v"})"#).unwrap();
        assert!(exact_paths(&q.criteria).is_empty());
    }

    #[test]
    fn a_row_through_a_virtual_names_the_serving_remote() {
        assert_eq!(row_repo("v", "r", true), "r");
        assert_eq!(row_repo("r", "r", false), "r");
    }

    #[test]
    fn a_fetched_row_carries_the_queried_repo_and_checksums() {
        let r = row("v", "d/h.txt", b"deep\n");
        assert_eq!(
            (r.repo.as_str(), r.path.as_str(), r.name.as_str()),
            ("v", "d", "h.txt")
        );
        assert_eq!(r.size, 5);
        assert_eq!(r.sha1.as_deref().map(str::len), Some(40));
        assert_eq!(r.md5.as_deref().map(str::len), Some(32));
        assert!(!r.folder);
    }
}
