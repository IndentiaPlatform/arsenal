//! One item loader for the storage API, the REST searches, AQL and builds
//! (compat/PLAN-core.md task 1.2).
//!
//! Every reader of "the files of a repository" goes through [`load`], so
//! they share one permission rule:
//!
//! * [`ReadScope`] holds the repositories the caller may read, each either
//!   wholly ([`RepoScope::Whole`]: native read, admin, public) or only on the
//!   paths a path-scoped permission target lets through
//!   ([`RepoScope::Paths`], the target's include/exclude patterns,
//!   REQ-AF-SEARCH-016, 033);
//! * [`ItemFilter`] narrows the rows in SQL (repository, parent path and
//!   name `LIKE`, checksum equality, creation range, property equality);
//! * [`load`] answers [`LoadedItem`]s: the AQL [`Item`] plus the fields only
//!   some readers need (depth, creator, client checksums, virtual repos).
//!
//! Folders are derived from the visible files only, so a folder holding
//! nothing the caller may read is not reported either.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use arsenal_store::{Graph, QueryBuilder, StorePool};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::services::token_service::scopes_grant_access;

use super::aql::eval::{self, FolderProps, Item};
use super::error::ArtifactoryError;
use super::security::path_grants::path_matches;
use super::security::permissions::{expand_repositories, native_action, PathScoped, Section};

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// Upper bound of the file and property rows one load reads (R26). A load
/// that would read more is refused, never answered partially (R36).
pub const FILE_CAP: i64 = 500_000;
pub const PROP_CAP: i64 = 500_000;

/// SQL of a row's parent folder (`.` at the root) and of its name.
pub const SQL_PARENT: &str = "CASE WHEN strpos(btrim(a.path, '/'), '/') = 0 THEN '.' \
     ELSE regexp_replace(btrim(a.path, '/'), '/[^/]*$', '') END";
pub const SQL_NAME: &str = "regexp_replace(btrim(a.path, '/'), '^.*/', '')";

/// How much of one repository the caller may read.
#[derive(Debug, Clone, PartialEq)]
pub enum RepoScope {
    /// Every path.
    Whole,
    /// Only the paths one of these path-scoped `repo` sections lets through.
    Paths(Vec<Section>),
}

impl RepoScope {
    /// Whether the file at `path` (repository-relative) is readable.
    pub fn admits(&self, path: &str) -> bool {
        match self {
            RepoScope::Whole => true,
            RepoScope::Paths(sections) => sections.iter().any(|s| path_matches(s, path)),
        }
    }
}

/// The readable repositories of one caller: `id -> (key, scope)`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReadScope {
    pub repos: HashMap<Uuid, (String, RepoScope)>,
}

impl ReadScope {
    /// Repositories readable as a whole (the result of
    /// [`crate::compat::auth::readable_repos_named`] and friends).
    pub fn whole(keys: impl IntoIterator<Item = (Uuid, String)>) -> Self {
        ReadScope {
            repos: keys
                .into_iter()
                .map(|(id, key)| (id, (key, RepoScope::Whole)))
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.repos.is_empty()
    }

    pub fn key(&self, id: &Uuid) -> Option<&str> {
        self.repos.get(id).map(|(k, _)| k.as_str())
    }

    /// Add the repositories the path-scoped targets let `users`/`groups`
    /// read on some paths, for those `wanted` accepts and `user`'s token
    /// may reach. A repository already readable as a whole stays whole.
    /// Admins and anonymous callers gain nothing here.
    pub(crate) fn add_path_grants(
        &mut self,
        scoped: &PathScoped,
        user: Option<&AuthExtension>,
        users: &[String],
        groups: &[String],
        wanted: impl Fn(&str) -> bool,
    ) {
        let Some(user) = user.filter(|u| !u.is_admin) else {
            return;
        };
        for (id, key, section) in read_sections(scoped, users, groups) {
            if !wanted(&key) || !user.can_access_repo(id) {
                continue;
            }
            let entry = self
                .repos
                .entry(id)
                .or_insert_with(|| (key, RepoScope::Paths(Vec::new())));
            if let RepoScope::Paths(sections) = &mut entry.1 {
                if !sections.contains(&section) {
                    sections.push(section);
                }
            }
        }
    }

    /// Whether the file `path` of repository `id` is readable.
    pub fn admits(&self, id: &Uuid, path: &str) -> bool {
        self.repos.get(id).is_some_and(|(_, s)| s.admits(path))
    }
}

/// `(repo id, key, section)` for every path-scoped `repo` section that
/// gives `users`/`groups` read (or manage, which implies it).
fn read_sections(
    scoped: &PathScoped,
    users: &[String],
    groups: &[String],
) -> Vec<(Uuid, String, Section)> {
    let mut out = Vec::new();
    for t in &scoped.targets {
        let Some(s) = t.sections.get("repo").filter(|s| !s.whole_repository()) else {
            continue;
        };
        let actions: Vec<String> = s
            .actions_of(users, groups)
            .iter()
            .filter_map(|a| native_action(a))
            .map(str::to_owned)
            .collect();
        let reads = scopes_grant_access(&actions, "read");
        if !reads {
            continue;
        }
        for r in expand_repositories(&s.repositories, &scoped.repos) {
            out.push((r.id, r.key.clone(), s.clone()));
        }
    }
    out
}

/// The caller's [`ReadScope`]: `whole` (already filtered by the native
/// read rule) plus the path-scoped grants of the caller's user name and
/// groups, `groups_only` when a group-narrowed token confines it to those
/// groups (PLAN 1.7 of the MVP).
pub async fn read_scope(
    state: &SharedState,
    user: Option<&AuthExtension>,
    whole: impl IntoIterator<Item = (Uuid, String)>,
    groups_only: Option<Vec<String>>,
    wanted: impl Fn(&str) -> bool,
) -> ReadScope {
    let mut scope = ReadScope::whole(whole);
    let Some(u) = user.filter(|u| !u.is_admin) else {
        return scope;
    };
    let scoped = super::security::permissions::path_scoped(&state.db).await;
    if scoped.targets.is_empty() {
        return scope;
    }
    let mut groups = super::content::access::group_names(state, u.user_id).await;
    let users = match groups_only {
        Some(only) => {
            groups.retain(|g| only.contains(g));
            Vec::new()
        }
        None => vec![u.username.clone()],
    };
    scope.add_path_grants(&scoped, user, &users, &groups, wanted);
    scope
}

/// Which rows to load, pushed to SQL. Empty vectors and `None` filter
/// nothing; every given criterion must hold.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemFilter {
    /// SQL `LIKE` patterns on the parent folder (`.` at the root).
    pub path_like: Vec<String>,
    /// SQL `LIKE` patterns on the file name.
    pub name_like: Vec<String>,
    /// Repository-relative path prefix (no leading `/`), e.g. `dir/sub/`.
    pub path_prefix: Option<String>,
    pub md5: Option<String>,
    pub sha1: Option<String>,
    pub sha256: Option<String>,
    pub created_from: Option<DateTime<Utc>>,
    pub created_to: Option<DateTime<Utc>>,
    /// `(key, value)` pairs the file must carry, each.
    pub props: Vec<(String, String)>,
}

/// Escape `%`, `_` and `\` for a literal SQL `LIKE` operand.
/// Kept for callers in other waves; it is the shared
/// [`crate::api::handlers::escape_like_literal`], used with `ESCAPE '\'`.
pub fn like_literal(s: &str) -> String {
    crate::api::handlers::escape_like_literal(s)
}

impl ItemFilter {
    /// Append the filter's conditions (each starting with ` AND `) on the
    /// `artifacts a` row to `qb`.
    pub fn push_sql(&self, qb: &mut QueryBuilder<Graph>) {
        for p in &self.path_like {
            qb.push(format!(" AND ({SQL_PARENT}) LIKE "));
            qb.push_bind(p.as_str());
        }
        for p in &self.name_like {
            qb.push(format!(" AND ({SQL_NAME}) LIKE "));
            qb.push_bind(p.as_str());
        }
        if let Some(prefix) = &self.path_prefix {
            qb.push(" AND btrim(a.path, '/') LIKE ");
            qb.push_bind(format!(
                "{}%",
                crate::api::handlers::escape_like_literal(prefix.trim_start_matches('/'))
            ));
            qb.push(" ESCAPE '\\'");
        }
        let checksums = [
            ("checksum_md5", &self.md5),
            ("checksum_sha1", &self.sha1),
            ("checksum_sha256", &self.sha256),
        ];
        for (column, value) in checksums {
            if let Some(v) = value {
                qb.push(format!(" AND lower(btrim(a.{column}::text)) = "));
                qb.push_bind(v.trim().to_ascii_lowercase());
            }
        }
        if let Some(t) = self.created_from {
            qb.push(" AND a.created_at >= ");
            qb.push_bind(t);
        }
        if let Some(t) = self.created_to {
            qb.push(" AND a.created_at <= ");
            qb.push_bind(t);
        }
        for (k, v) in &self.props {
            qb.push(
                " AND EXISTS (SELECT 1 FROM compat_properties cp \
                 WHERE cp.repository_id = a.repository_id \
                 AND btrim(cp.path, '/') = btrim(a.path, '/') AND cp.key = ",
            );
            qb.push_bind(k.as_str());
            qb.push(" AND cp.value = ");
            qb.push_bind(v.as_str());
            qb.push(")");
        }
    }

    /// Whether the filter only narrows files (so folder rows, which carry
    /// no checksum, date or property of their own, must not be derived).
    pub fn files_only(&self) -> bool {
        self.md5.is_some()
            || self.sha1.is_some()
            || self.sha256.is_some()
            || self.created_from.is_some()
            || self.created_to.is_some()
            || !self.props.is_empty()
    }
}

/// An [`Item`] with the fields only some readers need.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedItem {
    pub item: Item,
    pub repo_id: Uuid,
    /// Path segments below the repository root (a root file is `1`, the
    /// root folder `0`).
    pub depth: usize,
    pub created_by: Option<String>,
    pub modified_by: Option<String>,
    /// Checksums the client sent with the deploy (`compat_client_checksums`).
    pub original_md5: Option<String>,
    pub original_sha1: Option<String>,
    /// Keys of the virtual repositories that contain `item.repo`.
    pub virtual_repos: Vec<String>,
}

/// The depth of an item: its path segments below the root.
pub fn depth_of(path: &str, name: &str) -> usize {
    let parent = if path == "." || path.is_empty() {
        0
    } else {
        path.split('/').count()
    };
    if name == "." {
        parent
    } else {
        parent + 1
    }
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    crate::error::AppError::Database(e.to_string()).into()
}

pub(crate) fn within_cap<T>(rows: Vec<T>, cap: i64, what: &str) -> ApiResult<Vec<T>> {
    if rows.len() as i64 > cap {
        return Err(ArtifactoryError::bad_request(format!(
            "Query reads more than {cap} {what}; narrow it with repo, path, name or build criteria"
        )));
    }
    Ok(rows)
}

/// `(repo id, uploader, client md5, client sha1)` of a loaded file.
type FileExtra = (Uuid, Option<String>, Option<String>, Option<String>);

type FileRow = (
    Uuid,
    String,
    i64,
    Option<String>,
    Option<String>,
    String,
    DateTime<Utc>,
    DateTime<Utc>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// The live files (and, unless `filter` narrows files only, their derived
/// folders) of `scope` that pass `filter`, with their properties.
pub async fn load(
    db: &StorePool,
    scope: &ReadScope,
    filter: &ItemFilter,
) -> ApiResult<Vec<LoadedItem>> {
    if scope.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = scope.repos.keys().copied().collect();
    let mut props = load_props(db, scope, &ids, filter).await?;

    let mut qb = QueryBuilder::<Graph>::new(
        "SELECT a.repository_id, a.path, a.size_bytes, a.checksum_md5::text, \
                a.checksum_sha1::text, a.checksum_sha256::text, a.created_at, a.updated_at, \
                u.username, c.md5, c.sha1 \
         FROM artifacts a \
         LEFT JOIN users u ON u.id = a.uploaded_by \
         LEFT JOIN compat_client_checksums c ON c.repository_id = a.repository_id \
              AND btrim(c.path, '/') = btrim(a.path, '/') \
              AND c.sha256 = btrim(a.checksum_sha256::text) \
         WHERE a.is_deleted = false AND a.repository_id = ANY(",
    );
    qb.push_bind(&ids);
    qb.push(")");
    filter.push_sql(&mut qb);
    qb.push(" ORDER BY a.repository_id, a.path LIMIT ");
    qb.push_bind(FILE_CAP + 1);
    let rows: Vec<FileRow> = qb.build_query_as().fetch_all(db).await.map_err(db_err)?;
    let rows = within_cap(rows, FILE_CAP, "files")?;

    let virtuals = virtual_repos(db, &ids).await?;
    let mut extra: HashMap<(String, String), FileExtra> = HashMap::new();
    let mut files = Vec::with_capacity(rows.len());
    for (id, full, size, md5, sha1, sha256, created, modified, by, omd5, osha1) in rows {
        let Some(repo) = scope.key(&id) else { continue };
        let full = full.trim_matches('/').to_string();
        if !scope.admits(&id, &full) {
            continue;
        }
        let (path, name) = eval::split_path(&full);
        extra.insert((repo.to_string(), full.clone()), (id, by, omd5, osha1));
        files.push(Item {
            properties: props.remove(&(repo.to_string(), full)).unwrap_or_default(),
            repo: repo.to_string(),
            path,
            name,
            folder: false,
            size,
            created,
            modified,
            md5: md5.map(|s| s.trim().to_string()),
            sha1: sha1.map(|s| s.trim().to_string()),
            sha256: Some(sha256.trim().to_string()),
            ext: Default::default(),
        });
    }
    let items = if filter.files_only() {
        files
    } else {
        eval::with_folders(files, &props)
    };
    let repo_ids: HashMap<&str, Uuid> = scope
        .repos
        .iter()
        .map(|(id, (k, _))| (k.as_str(), *id))
        .collect();
    Ok(items
        .into_iter()
        .map(|mut item| {
            let full = full_path(&item);
            let (repo_id, by, omd5, osha1) =
                extra.remove(&(item.repo.clone(), full)).unwrap_or_else(|| {
                    let id = repo_ids
                        .get(item.repo.as_str())
                        .copied()
                        .unwrap_or_default();
                    (id, None, None, None)
                });
            let virtual_repos = virtuals.get(&repo_id).cloned().unwrap_or_default();
            item.ext = eval::ItemExt {
                created_by: by.clone(),
                modified_by: by.clone(),
                original_md5: omd5.as_ref().map(|s| s.trim().to_string()),
                original_sha1: osha1.as_ref().map(|s| s.trim().to_string()),
                virtual_repos: virtual_repos.clone(),
                stats: None,
            };
            LoadedItem {
                depth: depth_of(&item.path, &item.name),
                created_by: by.clone(),
                modified_by: by,
                original_md5: omd5.map(|s| s.trim().to_string()),
                original_sha1: osha1.map(|s| s.trim().to_string()),
                virtual_repos,
                repo_id,
                item,
            }
        })
        .collect())
}

/// The repository-relative path of an item (`""` for the root folder).
pub fn full_path(item: &Item) -> String {
    match (item.path.as_str(), item.name.as_str()) {
        (_, ".") => String::new(),
        (".", name) => name.to_string(),
        (path, name) => format!("{path}/{name}"),
    }
}

/// The properties of `scope`'s files and folders, keyed by
/// `(repo, repository-relative path)`. On a path-scoped repository a
/// file's properties are kept only when the file is readable; folder
/// properties are kept (a folder is shown only when it holds a readable
/// file, see [`eval::with_folders`]).
async fn load_props(
    db: &StorePool,
    scope: &ReadScope,
    ids: &[Uuid],
    filter: &ItemFilter,
) -> ApiResult<FolderProps> {
    let mut qb = QueryBuilder::<Graph>::new(
        "SELECT a.repository_id, a.path, a.key, a.value FROM compat_properties a \
         WHERE a.repository_id = ANY(",
    );
    qb.push_bind(ids);
    qb.push(")");
    // Only the name/path criteria apply to property rows: the others
    // describe files, and a folder's properties must still be found.
    let narrow = ItemFilter {
        path_like: filter.path_like.clone(),
        name_like: filter.name_like.clone(),
        path_prefix: filter.path_prefix.clone(),
        ..ItemFilter::default()
    };
    narrow.push_sql(&mut qb);
    qb.push(" ORDER BY a.repository_id, a.path, a.key, a.value LIMIT ");
    qb.push_bind(PROP_CAP + 1);
    let rows: Vec<(Uuid, String, String, String)> =
        qb.build_query_as().fetch_all(db).await.map_err(db_err)?;
    let rows = within_cap(rows, PROP_CAP, "property rows")?;
    let mut props: FolderProps = BTreeMap::new();
    for (id, path, k, v) in rows {
        if let Some(repo) = scope.key(&id) {
            let path = path.trim_matches('/').to_string();
            props
                .entry((repo.to_string(), path))
                .or_default()
                .push((k, v));
        }
    }
    Ok(props)
}

/// `member id -> sorted keys of the virtual repositories containing it`.
async fn virtual_repos(db: &StorePool, ids: &[Uuid]) -> ApiResult<HashMap<Uuid, Vec<String>>> {
    let rows: Vec<(Uuid, String)> = arsenal_store::query_as(
        "SELECT m.member_repo_id, r.key FROM virtual_repo_members m \
         JOIN repositories r ON r.id = m.virtual_repo_id \
         WHERE m.member_repo_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let mut out: HashMap<Uuid, BTreeSet<String>> = HashMap::new();
    for (member, key) in rows {
        out.entry(member).or_default().insert(key);
    }
    Ok(out
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::security::permissions::{RepoRef, Target};

    fn section(include: &[&str], exclude: &[&str], user: &str, actions: &[&str]) -> Section {
        Section {
            repositories: vec!["r".into()],
            include: include.iter().map(|s| s.to_string()).collect(),
            exclude: exclude.iter().map(|s| s.to_string()).collect(),
            users: [(
                user.to_string(),
                actions.iter().map(|s| s.to_string()).collect(),
            )]
            .into_iter()
            .collect(),
            groups: Default::default(),
        }
    }

    fn scoped(sections: Vec<Section>) -> (PathScoped, Uuid) {
        let id = Uuid::from_u128(1);
        let targets = sections
            .into_iter()
            .enumerate()
            .map(|(i, s)| Target {
                name: format!("t{i}"),
                sections: [("repo".to_string(), s)].into_iter().collect(),
            })
            .collect();
        let repos = vec![RepoRef {
            id,
            key: "r".into(),
            repo_type: "local".into(),
        }];
        (PathScoped { targets, repos }, id)
    }

    fn user(admin: bool) -> AuthExtension {
        AuthExtension {
            user_id: Uuid::from_u128(9),
            username: "u".into(),
            is_admin: admin,
            allowed_repo_ids: crate::models::access_scope::AccessScope::Admin,
            ..Default::default()
        }
    }

    #[test]
    fn whole_scope_admits_every_path() {
        let s = ReadScope::whole([(Uuid::from_u128(1), "r".to_string())]);
        assert!(s.admits(&Uuid::from_u128(1), "a/b.jar"));
        assert!(!s.admits(&Uuid::from_u128(2), "a/b.jar"));
        assert_eq!(s.key(&Uuid::from_u128(1)), Some("r"));
    }

    #[test]
    fn include_and_exclude_patterns_bound_a_path_grant() {
        let (scoped, id) = scoped(vec![section(
            &["dir/sub/**"],
            &["**/*.key"],
            "u",
            &["read"],
        )]);
        let mut s = ReadScope::default();
        s.add_path_grants(&scoped, Some(&user(false)), &["u".into()], &[], |_| true);
        assert!(s.admits(&id, "dir/sub/a.txt"));
        assert!(!s.admits(&id, "dir/b.jar"));
        assert!(!s.admits(&id, "dir/sub/x.key"));
    }

    #[test]
    fn a_path_grant_without_read_admits_nothing() {
        let (scoped, id) = scoped(vec![section(&["dir/**"], &[], "u", &["deploy"])]);
        let mut s = ReadScope::default();
        s.add_path_grants(&scoped, Some(&user(false)), &["u".into()], &[], |_| true);
        assert!(!s.admits(&id, "dir/a"));
        assert!(s.is_empty());
    }

    #[test]
    fn manage_implies_read_and_other_users_get_nothing() {
        let (scoped, id) = scoped(vec![section(&["dir/**"], &[], "u", &["manage"])]);
        let mut s = ReadScope::default();
        s.add_path_grants(&scoped, Some(&user(false)), &["other".into()], &[], |_| {
            true
        });
        assert!(s.is_empty());
        s.add_path_grants(&scoped, Some(&user(false)), &["u".into()], &[], |_| true);
        assert!(s.admits(&id, "dir/a"));
    }

    #[test]
    fn whole_repositories_stay_whole_and_admins_or_unwanted_gain_nothing() {
        let (scoped, id) = scoped(vec![section(&["dir/**"], &[], "u", &["read"])]);
        let mut s = ReadScope::whole([(id, "r".to_string())]);
        s.add_path_grants(&scoped, Some(&user(false)), &["u".into()], &[], |_| true);
        assert_eq!(s.repos[&id].1, RepoScope::Whole);

        let mut s = ReadScope::default();
        s.add_path_grants(&scoped, Some(&user(true)), &["u".into()], &[], |_| true);
        assert!(s.is_empty());
        s.add_path_grants(&scoped, None, &["u".into()], &[], |_| true);
        assert!(s.is_empty());
        s.add_path_grants(&scoped, Some(&user(false)), &["u".into()], &[], |k| {
            k != "r"
        });
        assert!(s.is_empty());
    }

    #[test]
    fn two_targets_on_one_repository_add_up() {
        let (scoped, id) = scoped(vec![
            section(&["a/**"], &[], "u", &["read"]),
            section(&["b/**"], &[], "u", &["read"]),
        ]);
        let mut s = ReadScope::default();
        s.add_path_grants(&scoped, Some(&user(false)), &["u".into()], &[], |_| true);
        assert!(s.admits(&id, "a/x") && s.admits(&id, "b/x"));
        assert!(!s.admits(&id, "c/x"));
    }

    fn sql_of(f: &ItemFilter) -> String {
        let mut qb = QueryBuilder::<Graph>::new("SELECT 1 FROM artifacts a WHERE true");
        f.push_sql(&mut qb);
        qb.sql().to_string()
    }

    #[test]
    fn an_empty_filter_adds_no_condition() {
        assert_eq!(
            sql_of(&ItemFilter::default()),
            "SELECT 1 FROM artifacts a WHERE true"
        );
        assert!(!ItemFilter::default().files_only());
    }

    #[test]
    fn each_criterion_becomes_one_bound_condition() {
        let f = ItemFilter {
            path_like: vec!["dir/%".into()],
            name_like: vec!["%.jar".into()],
            path_prefix: Some("/dir/".into()),
            md5: Some("AB".into()),
            sha1: Some("cd".into()),
            sha256: Some("ef".into()),
            created_from: Some(Utc::now()),
            created_to: Some(Utc::now()),
            props: vec![("color".into(), "red".into())],
        };
        let sql = sql_of(&f);
        assert!(sql.contains(&format!("({SQL_PARENT}) LIKE $1")), "{sql}");
        assert!(sql.contains(&format!("({SQL_NAME}) LIKE $2")), "{sql}");
        assert!(sql.contains("btrim(a.path, '/') LIKE $3"), "{sql}");
        assert!(sql.contains("a.checksum_md5::text)) = $4"), "{sql}");
        assert!(sql.contains("a.checksum_sha1::text)) = $5"), "{sql}");
        assert!(sql.contains("a.checksum_sha256::text)) = $6"), "{sql}");
        assert!(sql.contains("a.created_at >= $7"), "{sql}");
        assert!(sql.contains("a.created_at <= $8"), "{sql}");
        assert!(sql.contains("cp.key = $9 AND cp.value = $10)"), "{sql}");
        assert!(f.files_only());
    }

    #[test]
    fn like_literals_escape_wildcards() {
        assert_eq!(like_literal("a_b%c\\d"), "a\\_b\\%c\\\\d");
        assert_eq!(like_literal("plain/dir"), "plain/dir");
    }

    #[test]
    fn depth_and_full_path_follow_the_segments() {
        assert_eq!(depth_of(".", "."), 0);
        assert_eq!(depth_of(".", "a.txt"), 1);
        assert_eq!(depth_of("dir/sub", "a.txt"), 3);
        assert_eq!(depth_of("dir", "sub"), 2);
        let mut item = Item {
            repo: "r".into(),
            path: ".".into(),
            name: ".".into(),
            folder: true,
            size: 0,
            created: Utc::now(),
            modified: Utc::now(),
            md5: None,
            sha1: None,
            sha256: None,
            properties: vec![],
            ext: Default::default(),
        };
        assert_eq!(full_path(&item), "");
        item.name = "a".into();
        assert_eq!(full_path(&item), "a");
        item.path = "d/e".into();
        assert_eq!(full_path(&item), "d/e/a");
    }

    /// A non-admin reading through a path-scoped target sees only the
    /// files its include pattern lets through, and only their folders.
    #[tokio::test]
    async fn a_path_grant_hides_files_outside_its_patterns() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let key = format!("items-{}", Uuid::new_v4());
        let repo: Uuid = arsenal_store::query_scalar(
            "INSERT INTO repositories (key, name, format, repo_type, storage_path) \
             VALUES ($1, $1, 'generic', 'local', '/tmp/items-test') RETURNING id",
        )
        .bind(&key)
        .fetch_one(&db)
        .await
        .unwrap();
        for (path, sha) in [("dir/sub/a.txt", "a"), ("dir/b.jar", "b")] {
            arsenal_store::query(
                "INSERT INTO artifacts (repository_id, path, name, size_bytes, checksum_sha256, \
                 checksum_md5, content_type, storage_key) \
                 VALUES ($1, $2, $2, 6, repeat($3, 64), repeat($3, 32), 'text/plain', $2)",
            )
            .bind(repo)
            .bind(path)
            .bind(sha)
            .execute(&db)
            .await
            .unwrap();
        }
        for (path, k, v) in [
            ("dir/sub/a.txt", "color", "red"),
            ("dir/b.jar", "color", "blue"),
        ] {
            arsenal_store::query(
                "INSERT INTO compat_properties (repository_id, path, key, value) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(repo)
            .bind(path)
            .bind(k)
            .bind(v)
            .execute(&db)
            .await
            .unwrap();
        }
        arsenal_store::query(
            "INSERT INTO compat_client_checksums (repository_id, path, md5, sha256) \
             VALUES ($1, $2, $3, repeat('a', 64))",
        )
        .bind(repo)
        .bind("dir/sub/a.txt")
        .bind("client-md5")
        .execute(&db)
        .await
        .unwrap();

        let names = |items: &[LoadedItem]| {
            let mut v: Vec<String> = items.iter().map(|i| full_path(&i.item)).collect();
            v.sort();
            v
        };
        let whole = ReadScope::whole([(repo, key.clone())]);
        let all = load(&db, &whole, &ItemFilter::default()).await.unwrap();
        assert_eq!(
            names(&all),
            ["", "dir", "dir/b.jar", "dir/sub", "dir/sub/a.txt"]
        );

        let (scoped, _) = scoped(vec![section(&["dir/sub/**"], &[], "u", &["read"])]);
        let scoped = PathScoped {
            repos: vec![RepoRef {
                id: repo,
                key: key.clone(),
                repo_type: "local".into(),
            }],
            targets: scoped
                .targets
                .into_iter()
                .map(|mut t| {
                    for s in t.sections.values_mut() {
                        s.repositories = vec![key.clone()];
                    }
                    t
                })
                .collect(),
        };
        let mut narrow = ReadScope::default();
        narrow.add_path_grants(&scoped, Some(&user(false)), &["u".into()], &[], |_| true);
        let seen = load(&db, &narrow, &ItemFilter::default()).await.unwrap();
        assert_eq!(names(&seen), ["", "dir", "dir/sub", "dir/sub/a.txt"]);
        let a = seen.iter().find(|i| i.item.name == "a.txt").unwrap();
        assert_eq!(
            a.item.properties,
            [("color".to_string(), "red".to_string())]
        );
        assert_eq!(a.original_md5.as_deref(), Some("client-md5"));
        assert_eq!(a.depth, 3);
        assert_eq!(a.repo_id, repo);

        let by_md5 = ItemFilter {
            md5: Some("b".repeat(32)),
            ..Default::default()
        };
        assert!(load(&db, &narrow, &by_md5).await.unwrap().is_empty());
        assert_eq!(
            names(&load(&db, &whole, &by_md5).await.unwrap()),
            ["dir/b.jar"]
        );
        let by_prop = ItemFilter {
            props: vec![("color".into(), "red".into())],
            ..Default::default()
        };
        assert_eq!(
            names(&load(&db, &whole, &by_prop).await.unwrap()),
            ["dir/sub/a.txt"]
        );

        arsenal_store::query("DELETE FROM repositories WHERE id = $1")
            .bind(repo)
            .execute(&db)
            .await
            .unwrap();
    }
}
