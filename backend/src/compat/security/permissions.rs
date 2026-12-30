//! `/artifactory/api/v2/security/permissions[/<name>]` (REQ-SECURITY-017..025).
//!
//! - `PUT <name>` creates or replaces a target (`200`); a replace drops every
//!   section and principal the body omits (REQ-SECURITY-018).
//! - `POST <name>` creates (`201`), or answers `409` when the name is taken.
//! - `GET <name>` returns the stored target with defaults filled in, `HEAD`
//!   checks existence, `GET` lists `{name, uri}`, `DELETE` removes it.
//! - `GET users/<user>` / `groups/<group>` list the targets that grant that
//!   principal something, with its actions as a flat array; the user view
//!   includes grants through the user's groups.
//!
//! A body naming a repository that does not exist (other than `ANY`,
//! `ANY LOCAL`, `ANY REMOTE`), an unknown user or group, or an unknown action
//! is a `400`; a body `name` other than the path's is a `409`.
//!
//! Targets live in `compat_permission_targets`. The `repo` section is
//! enforced through the fork's `permissions` table: [`sync_grants`]
//! recomputes the rows the compat layer owns (`compat_permission_grants`)
//! from all targets, so the native read/write gates apply them. Only targets
//! whose patterns cover the whole repository (`include ["**"]`, no excludes)
//! are materialised; a path-scoped target is decided per request by the
//! compat content layer ([`super::path_grants`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    Json,
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::handlers::artifactory_base;
use crate::services::permission_service::ANONYMOUS_PRINCIPAL_TYPE;

use super::{db_err, group_ids, parse_object, text_ok, user_ids, ApiResult};

/// The three section kinds of a v2 permission target, in document order.
pub const SECTIONS: [&str; 3] = ["repo", "build", "releaseBundle"];

/// Repository keys that stand for a set of repositories.
pub const PSEUDO_REPOS: [&str; 3] = ["ANY", "ANY LOCAL", "ANY REMOTE"];

/// The canonical v2 action names, in the order a document lists them.
pub const ACTIONS: [&str; 7] = [
    "read",
    "write",
    "annotate",
    "delete",
    "manage",
    "managedXrayMeta",
    "distribute",
];

/// The user name Artifactory uses for unauthenticated access.
pub const ANONYMOUS_USER: &str = "anonymous";

/// Canonical name of an action, accepting the v1 single-letter forms.
pub fn canonical_action(action: &str) -> Option<&'static str> {
    let a = match action {
        "r" => "read",
        "w" => "write",
        "n" => "annotate",
        "d" => "delete",
        "m" => "manage",
        "mxm" => "managedXrayMeta",
        "x" => "distribute",
        other => other,
    };
    ACTIONS.iter().copied().find(|c| *c == a)
}

/// The fork's action for a canonical one: `manage` is the fork's `admin`;
/// actions the fork has no gate for (`managedXrayMeta`, `distribute`) map to
/// nothing. `annotate` is stored under its own name.
pub fn native_action(action: &str) -> Option<&'static str> {
    match action {
        "read" => Some("read"),
        "write" => Some("write"),
        "annotate" => Some("annotate"),
        "delete" => Some("delete"),
        "manage" => Some("admin"),
        _ => None,
    }
}

/// One section (`repo`, `build` or `releaseBundle`) of a permission target.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Section {
    pub repositories: Vec<String>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub users: BTreeMap<String, Vec<String>>,
    pub groups: BTreeMap<String, Vec<String>>,
}

impl Section {
    /// True when the patterns cover every path (`["**"]`, no excludes).
    pub fn whole_repository(&self) -> bool {
        self.include == ["**"] && self.exclude.is_empty()
    }

    fn document(&self) -> Value {
        let mut actions = Map::new();
        if !self.users.is_empty() {
            actions.insert("users".into(), json!(self.users));
        }
        if !self.groups.is_empty() {
            actions.insert("groups".into(), json!(self.groups));
        }
        json!({
            "repositories": self.repositories,
            "include-patterns": self.include,
            "exclude-patterns": self.exclude,
            "actions": actions,
        })
    }

    /// The flat actions `users` and `groups` hold here (union, canonical
    /// order); empty when none of them is named.
    pub fn actions_of(&self, users: &[String], groups: &[String]) -> Vec<String> {
        let held: BTreeSet<&str> = users
            .iter()
            .filter_map(|u| self.users.get(u))
            .chain(groups.iter().filter_map(|g| self.groups.get(g)))
            .flatten()
            .map(String::as_str)
            .collect();
        ACTIONS
            .iter()
            .filter(|a| held.contains(*a))
            .map(|a| a.to_string())
            .collect()
    }
}

/// A parsed, normalised permission target.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub name: String,
    pub sections: BTreeMap<String, Section>,
}

/// Why a body was refused: `409` for a name mismatch, `400` otherwise.
#[derive(Debug, PartialEq)]
pub enum ParseError {
    NameMismatch(String),
    Invalid(String),
}

impl From<ParseError> for ArtifactoryError {
    fn from(e: ParseError) -> Self {
        match e {
            ParseError::NameMismatch(m) => ArtifactoryError::new(StatusCode::CONFLICT, m),
            ParseError::Invalid(m) => ArtifactoryError::bad_request(m),
        }
    }
}

/// A list of strings, given as an array or as a comma-separated string (the
/// `jf` CLI template form). `None` when the field is absent or null.
fn string_list(value: Option<&Value>, field: &str) -> Result<Option<Vec<String>>, ParseError> {
    let bad = || ParseError::Invalid(format!("'{field}' must be an array of strings"));
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(
            s.split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect(),
        )),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string).ok_or_else(bad))
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(bad()),
    }
}

/// `actions.users` / `actions.groups`: principal → actions, canonicalised,
/// de-duplicated and ordered. A principal with no action is dropped.
fn principal_actions(
    value: Option<&Value>,
    field: &str,
) -> Result<BTreeMap<String, Vec<String>>, ParseError> {
    let map = match value {
        None | Some(Value::Null) => return Ok(BTreeMap::new()),
        Some(Value::Object(m)) => m,
        Some(_) => {
            return Err(ParseError::Invalid(format!(
                "'actions.{field}' must be an object"
            )))
        }
    };
    let mut out = BTreeMap::new();
    for (principal, actions) in map {
        let given = string_list(Some(actions), &format!("actions.{field}.{principal}"))?
            .unwrap_or_default();
        let mut held = BTreeSet::new();
        for a in &given {
            let c = canonical_action(a).ok_or_else(|| {
                ParseError::Invalid(format!(
                    "Unknown action '{a}' for '{principal}'; expected one of {}",
                    ACTIONS.join(", ")
                ))
            })?;
            held.insert(c);
        }
        let ordered: Vec<String> = ACTIONS
            .iter()
            .filter(|a| held.contains(*a))
            .map(|a| a.to_string())
            .collect();
        if !ordered.is_empty() {
            out.insert(principal.clone(), ordered);
        }
    }
    Ok(out)
}

fn parse_section(kind: &str, value: &Value) -> Result<Section, ParseError> {
    let obj = value
        .as_object()
        .ok_or_else(|| ParseError::Invalid(format!("'{kind}' must be an object")))?;
    let include = string_list(obj.get("include-patterns"), "include-patterns")?
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| vec!["**".to_string()]);
    let exclude = string_list(obj.get("exclude-patterns"), "exclude-patterns")?.unwrap_or_default();
    let repositories = string_list(obj.get("repositories"), "repositories")?.unwrap_or_default();
    let (users, groups) = match obj.get("actions") {
        None | Some(Value::Null) => (BTreeMap::new(), BTreeMap::new()),
        Some(Value::Object(a)) => (
            principal_actions(a.get("users"), "users")?,
            principal_actions(a.get("groups"), "groups")?,
        ),
        Some(_) => {
            return Err(ParseError::Invalid(format!(
                "'{kind}.actions' must be an object"
            )))
        }
    };
    Ok(Section {
        repositories,
        include,
        exclude,
        users,
        groups,
    })
}

impl Target {
    /// Parse a PUT/POST body (or a stored document) for the target `name`.
    pub fn parse(name: &str, body: &Map<String, Value>) -> Result<Self, ParseError> {
        match body.get("name") {
            None | Some(Value::Null) => {}
            Some(Value::String(n)) if n == name => {}
            Some(Value::String(n)) => {
                return Err(ParseError::NameMismatch(format!(
                    "The permission target name in the body ('{n}') does not match the \
                     name in the path ('{name}')"
                )))
            }
            Some(_) => return Err(ParseError::Invalid("'name' must be a string".into())),
        }
        let mut sections = BTreeMap::new();
        for kind in SECTIONS {
            if let Some(v) = body.get(kind).filter(|v| !v.is_null()) {
                sections.insert(kind.to_string(), parse_section(kind, v)?);
            }
        }
        if sections.is_empty() {
            return Err(ParseError::Invalid(
                "A permission target needs at least one of 'repo', 'build', 'releaseBundle'".into(),
            ));
        }
        Ok(Self {
            name: name.to_string(),
            sections,
        })
    }

    /// The Artifactory document, defaults filled in.
    pub fn document(&self) -> Value {
        let mut doc = Map::new();
        doc.insert("name".into(), json!(self.name));
        for kind in SECTIONS {
            if let Some(s) = self.sections.get(kind) {
                doc.insert(kind.into(), s.document());
            }
        }
        Value::Object(doc)
    }

    /// The per-principal view (REQ-SECURITY-025): `None` when the target
    /// grants none of `users`/`groups` anything.
    pub fn principal_view(&self, users: &[String], groups: &[String]) -> Option<Value> {
        let mut doc = Map::new();
        for kind in SECTIONS {
            let Some(s) = self.sections.get(kind) else {
                continue;
            };
            let actions = s.actions_of(users, groups);
            if !actions.is_empty() {
                doc.insert(
                    kind.into(),
                    json!({
                        "actions": actions,
                        "repositories": s.repositories,
                        "include-patterns": s.include,
                        "exclude-patterns": s.exclude,
                    }),
                );
            }
        }
        if doc.is_empty() {
            return None;
        }
        doc.insert("name".into(), json!(self.name));
        Some(Value::Object(doc))
    }

    /// Render each bound principal under its current name and drop the
    /// names whose principal is gone (P1: grants follow the identity, not
    /// the name). `anonymous` names no principal row and is kept as is.
    pub fn rebind(&mut self, bound: &Bindings) {
        for s in self.sections.values_mut() {
            s.users = rebound(std::mem::take(&mut s.users), &bound.users, true);
            s.groups = rebound(std::mem::take(&mut s.groups), &bound.groups, false);
        }
    }

    /// Every user and group name the target references.
    fn principals(&self) -> (Vec<String>, Vec<String>) {
        let mut users = BTreeSet::new();
        let mut groups = BTreeSet::new();
        for s in self.sections.values() {
            users.extend(s.users.keys().cloned());
            groups.extend(s.groups.keys().cloned());
        }
        users.remove(ANONYMOUS_USER);
        (users.into_iter().collect(), groups.into_iter().collect())
    }
}

/// The principals a stored target is bound to: the name it was written with
/// → the principal's current name. A name whose principal is gone is absent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bindings {
    pub users: HashMap<String, String>,
    pub groups: HashMap<String, String>,
}

/// One principal map rebound through `bound`; actions of two names that now
/// render the same are merged in canonical order.
fn rebound(
    map: BTreeMap<String, Vec<String>>,
    bound: &HashMap<String, String>,
    keep_anonymous: bool,
) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, actions) in map {
        let current = if keep_anonymous && name == ANONYMOUS_USER {
            name
        } else {
            match bound.get(&name) {
                Some(current) => current.clone(),
                None => continue,
            }
        };
        out.entry(current).or_default().extend(actions);
    }
    out.into_iter()
        .map(|(name, held)| {
            let ordered = ACTIONS
                .iter()
                .filter(|a| held.contains(**a))
                .map(|a| a.to_string())
                .collect();
            (name, ordered)
        })
        .collect()
}

/// The bindings of every target (or of `only` one), by target name.
async fn load_bindings<'e>(
    db: impl arsenal_store::Executor<'e, Database = arsenal_store::Graph>,
    only: Option<&str>,
) -> ApiResult<HashMap<String, Bindings>> {
    let rows: Vec<(String, String, String, String)> = arsenal_store::query_as(
        "SELECT b.target, b.kind, b.name, COALESCE(u.username, g.name) \
         FROM compat_permission_principals b \
         LEFT JOIN users u ON b.kind = 'user' AND u.id = b.principal_id \
         LEFT JOIN groups g ON b.kind = 'group' AND g.id = b.principal_id \
         WHERE ($1::text IS NULL OR b.target = $1) \
           AND COALESCE(u.username, g.name) IS NOT NULL",
    )
    .bind(only)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let mut out: HashMap<String, Bindings> = HashMap::new();
    for (target, kind, name, current) in rows {
        let b = out.entry(target).or_default();
        let map = if kind == "group" {
            &mut b.groups
        } else {
            &mut b.users
        };
        map.insert(name, current);
    }
    Ok(out)
}

/// The first principal `t` names that the binding insert did not resolve
/// (`bound`: the `(kind, name)` rows it wrote), as the 400 message. `None`
/// when every named user and group was bound.
fn first_unbound(
    users: &[String],
    groups: &[String],
    bound: &[(String, String)],
) -> Option<String> {
    let has = |kind: &str, name: &str| bound.iter().any(|(k, n)| k == kind && n == name);
    users
        .iter()
        .find(|u| !has("user", u))
        .map(|u| format!("User '{u}' does not exist"))
        .or_else(|| {
            groups
                .iter()
                .find(|g| !has("group", g))
                .map(|g| format!("Group '{g}' does not exist"))
        })
}

/// Write target `t` (`replace`: over an existing one) together with the ids
/// its principal names resolve to now. `false` when `replace` is off and the
/// target exists. Serialised with [`sync_grants`] by the same advisory lock.
/// A user or group that is gone by now (deleted after `validated`) is a 400
/// and nothing is written: a target never silently grants nothing to a name.
pub(crate) async fn store_target(db: &StorePool, t: &Target, replace: bool) -> ApiResult<bool> {
    store_target_as(db, t, replace, None).await
}

async fn store_target_as(
    db: &StorePool,
    t: &Target,
    replace: bool,
    delegate: Option<Uuid>,
) -> ApiResult<bool> {
    let sql = if replace {
        "INSERT INTO compat_permission_targets (name, document) VALUES ($1, $2) \
         ON CONFLICT (name) DO UPDATE SET document = $2, updated_at = now()"
    } else {
        "INSERT INTO compat_permission_targets (name, document) VALUES ($1, $2) \
         ON CONFLICT (name) DO NOTHING"
    };
    let (users, groups) = t.principals();
    let mut tx = db.begin().await.map_err(db_err)?;
    arsenal_store::query("SELECT registry_tx_lease(hashtext('compat_permission_targets'))")
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    // Authorize the exact version we replace, under the lease above. A
    // concurrent change or deletion must not let a delegate recreate a target
    // or inherit broader permissions.
    if let Some(id) = delegate {
        let doc: Option<Value> = arsenal_store::query_scalar(
            "SELECT document FROM compat_permission_targets WHERE name = $1",
        )
        .bind(&t.name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;
        let bindings = load_bindings(&mut *tx, Some(&t.name)).await?;
        let existing = doc
            .as_ref()
            .and_then(|d| bound_target(&t.name, d, &bindings))
            .ok_or_else(|| {
                ArtifactoryError::forbidden("Only administrators can create permission targets")
            })?;
        let username: String =
            arsenal_store::query_scalar("SELECT username FROM users WHERE id = $1 AND is_active")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?
                .ok_or_else(|| ArtifactoryError::forbidden("Active user required"))?;
        let groups: Vec<String> = arsenal_store::query_scalar(
            "SELECT g.name FROM user_group_members m JOIN groups g ON g.id = m.group_id WHERE m.user_id = $1",
        ).bind(id).fetch_all(&mut *tx).await.map_err(db_err)?;
        validate_non_admin_delegation(&existing, t, &username, &groups)
            .map_err(ArtifactoryError::forbidden)?;
    }
    let written = arsenal_store::query(sql)
        .bind(&t.name)
        .bind(t.document())
        .execute(&mut *tx)
        .await
        .map_err(db_err)?
        .rows_affected();
    if written == 0 {
        return Ok(false);
    }
    arsenal_store::query("DELETE FROM compat_permission_principals WHERE target = $1")
        .bind(&t.name)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    let bound: Vec<(String, String)> = arsenal_store::query_as(
        "INSERT INTO compat_permission_principals (target, kind, name, principal_id) \
         SELECT $1, 'user', username, id FROM users WHERE username = ANY($2) \
         UNION ALL \
         SELECT $1, 'group', name, id FROM groups WHERE name = ANY($3) \
         RETURNING kind, name",
    )
    .bind(&t.name)
    .bind(&users)
    .bind(&groups)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    if let Some(message) = first_unbound(&users, &groups, &bound) {
        // Dropping `tx` rolls the target write back.
        return Err(ArtifactoryError::bad_request(message));
    }
    tx.commit().await.map_err(db_err)?;
    Ok(true)
}

/// A principal in the fork's `permissions` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Principal {
    User(Uuid),
    Group(Uuid),
    Anonymous,
}

impl Principal {
    fn columns(self) -> (&'static str, Uuid) {
        match self {
            Self::User(id) => ("user", id),
            Self::Group(id) => ("group", id),
            Self::Anonymous => (ANONYMOUS_PRINCIPAL_TYPE, Uuid::nil()),
        }
    }
}

/// A repository as the grant expansion sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoRef {
    pub id: Uuid,
    pub key: String,
    pub repo_type: String,
}

/// The repositories a section's `repositories` list names, pseudo keys
/// expanded.
pub fn expand_repositories<'a>(keys: &[String], repos: &'a [RepoRef]) -> Vec<&'a RepoRef> {
    repos
        .iter()
        .filter(|r| {
            keys.iter().any(|k| match k.as_str() {
                "ANY" => true,
                "ANY LOCAL" => r.repo_type == "local",
                "ANY REMOTE" => r.repo_type == "remote",
                key => r.key == key,
            })
        })
        .collect()
}

/// The fork grants every target's `repo` section implies: (principal,
/// repository) → native actions (union over targets). Names that resolve to
/// no principal are skipped; an anonymous principal only ever gets `read`.
pub fn desired_grants(
    targets: &[Target],
    repos: &[RepoRef],
    users: &HashMap<String, Uuid>,
    groups: &HashMap<String, Uuid>,
) -> BTreeMap<(Principal, Uuid), BTreeSet<&'static str>> {
    let mut out: BTreeMap<(Principal, Uuid), BTreeSet<&'static str>> = BTreeMap::new();
    for t in targets {
        let Some(s) = t.sections.get("repo").filter(|s| s.whole_repository()) else {
            continue;
        };
        let covered = expand_repositories(&s.repositories, repos);
        let principals = s
            .users
            .iter()
            .filter_map(|(name, actions)| {
                let p = if name == ANONYMOUS_USER {
                    Principal::Anonymous
                } else {
                    Principal::User(*users.get(name)?)
                };
                Some((p, actions))
            })
            .chain(
                s.groups
                    .iter()
                    .filter_map(|(name, a)| Some((Principal::Group(*groups.get(name)?), a))),
            );
        for (p, actions) in principals {
            let native: BTreeSet<&'static str> = actions
                .iter()
                .filter_map(|a| native_action(a))
                .filter(|a| p != Principal::Anonymous || *a == "read")
                .collect();
            if native.is_empty() {
                continue;
            }
            for r in &covered {
                out.entry((p, r.id)).or_default().extend(&native);
            }
        }
    }
    out
}

pub(crate) async fn load_targets(db: &StorePool) -> ApiResult<Vec<Target>> {
    let rows: Vec<(String, Value)> = arsenal_store::query_as(
        "SELECT name, document FROM compat_permission_targets ORDER BY name",
    )
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let bindings = load_bindings(db, None).await?;
    Ok(rows
        .iter()
        .filter_map(|(name, doc)| bound_target(name, doc, &bindings))
        .collect())
}

/// A stored document parsed and rebound to its principals' current names.
fn bound_target(name: &str, doc: &Value, bindings: &HashMap<String, Bindings>) -> Option<Target> {
    let mut t = Target::parse(name, doc.as_object()?).ok()?;
    t.rebind(bindings.get(name).unwrap_or(&Bindings::default()));
    Some(t)
}

async fn name_ids(
    db: &StorePool,
    query: &'static str,
    names: &[String],
) -> ApiResult<HashMap<String, Uuid>> {
    let rows: Vec<(String, Uuid)> = arsenal_store::query_as(query)
        .bind(names)
        .fetch_all(db)
        .await
        .map_err(db_err)?;
    Ok(rows.into_iter().collect())
}

/// Every repository, as the grant expansion sees it.
pub(crate) async fn repo_refs(db: &StorePool) -> ApiResult<Vec<RepoRef>> {
    Ok(arsenal_store::query_as::<_, (Uuid, String, String)>(
        "SELECT id, key, repo_type::text FROM repositories",
    )
    .fetch_all(db)
    .await
    .map_err(db_err)?
    .into_iter()
    .map(|(id, key, repo_type)| RepoRef { id, key, repo_type })
    .collect())
}

/// The path-scoped targets and the repositories their grants expand over,
/// as the content layer decides them per request.
#[derive(Debug, Default)]
pub(crate) struct PathScoped {
    pub targets: Vec<Target>,
    pub repos: Vec<RepoRef>,
}

impl PathScoped {
    /// Whether some path-scoped target covers one of `keys` (pseudo keys
    /// expanded over the known repositories).
    pub fn covers(&self, keys: &[String]) -> bool {
        self.targets
            .iter()
            .filter_map(|t| t.sections.get("repo"))
            .any(|s| {
                expand_repositories(&s.repositories, &self.repos)
                    .iter()
                    .any(|r| keys.contains(&r.key))
            })
    }
}

/// How long a [`PathScoped`] snapshot is reused. Writes through this
/// instance invalidate it at once ([`invalidate_path_scoped`]); the TTL
/// bounds what another replica's target write, or a repository created
/// through the native API, waits for.
const PATH_SCOPED_TTL: Duration = Duration::from_secs(5);

struct Snapshot {
    loaded: Instant,
    generation: u64,
    value: Arc<PathScoped>,
}

static PATH_SCOPED: RwLock<Option<Snapshot>> = RwLock::new(None);
static PATH_SCOPED_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Drop the cached [`PathScoped`] snapshot: a permission target or a
/// repository changed.
pub(crate) fn invalidate_path_scoped() {
    PATH_SCOPED_GENERATION.fetch_add(1, Ordering::SeqCst);
    *PATH_SCOPED.write().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The path-scoped targets and repository refs, cached (finding 6 of the
/// 2026-11-23 review: they were loaded on every content request). A load
/// error is not cached and yields no targets (the native gate decides
/// alone, which never widens access).
pub(crate) async fn path_scoped(db: &StorePool) -> Arc<PathScoped> {
    let generation = PATH_SCOPED_GENERATION.load(Ordering::SeqCst);
    if let Some(s) = PATH_SCOPED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|s| s.generation == generation && s.loaded.elapsed() < PATH_SCOPED_TTL)
    {
        return s.value.clone();
    }
    let loaded = Instant::now();
    let Ok(all) = load_targets(db).await else {
        return Arc::default();
    };
    let targets: Vec<Target> = all
        .into_iter()
        .filter(|t| {
            t.sections
                .get("repo")
                .is_some_and(|s| !s.whole_repository())
        })
        .collect();
    // Without path-scoped targets the repositories are never consulted.
    let repos = if targets.is_empty() {
        Vec::new()
    } else {
        match repo_refs(db).await {
            Ok(r) => r,
            Err(_) => return Arc::default(),
        }
    };
    let value = Arc::new(PathScoped { targets, repos });
    let mut slot = PATH_SCOPED.write().unwrap_or_else(|e| e.into_inner());
    // A write that invalidated the cache while this load ran wins: the
    // loaded value may predate it, so it is used once but not kept.
    if PATH_SCOPED_GENERATION.load(Ordering::SeqCst) == generation {
        *slot = Some(Snapshot {
            loaded,
            generation,
            value: value.clone(),
        });
    }
    value
}

/// Recompute the `permissions` rows the compat layer owns from every stored
/// target, in one transaction serialised by an advisory lock. Call after any
/// change to targets, and when a repository covered by a pseudo key appears.
pub async fn sync_grants(state: &SharedState) -> ApiResult<()> {
    // The targets or the repositories changed: drop the content layer's
    // snapshot now, even if the recomputation below fails.
    invalidate_path_scoped();
    let db = &state.db;
    let targets = load_targets(db).await?;
    let (mut users, mut groups) = (BTreeSet::new(), BTreeSet::new());
    for t in &targets {
        let (u, g) = t.principals();
        users.extend(u);
        groups.extend(g);
    }
    let users: Vec<String> = users.into_iter().collect();
    let groups: Vec<String> = groups.into_iter().collect();
    let user_map = name_ids(
        db,
        "SELECT username, id FROM users WHERE username = ANY($1)",
        &users,
    )
    .await?;
    let group_map = name_ids(
        db,
        "SELECT name, id FROM groups WHERE name = ANY($1)",
        &groups,
    )
    .await?;
    let repos = repo_refs(db).await?;
    let desired = desired_grants(&targets, &repos, &user_map, &group_map);

    let mut tx = db.begin().await.map_err(db_err)?;
    arsenal_store::query("SELECT registry_tx_lease(hashtext('compat_permission_targets'))")
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    arsenal_store::query(
        "DELETE FROM permissions WHERE id IN (SELECT permission_id FROM compat_permission_grants)",
    )
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    for ((principal, repo_id), actions) in &desired {
        let (ptype, pid) = principal.columns();
        let actions: Vec<&str> = actions.iter().copied().collect();
        // A row the native API already owns for this pair wins: it is left
        // untouched and the compat layer does not claim it.
        let id: Option<Uuid> = arsenal_store::query_scalar(
            "INSERT INTO permissions (principal_type, principal_id, target_type, target_id, actions) \
             VALUES ($1, $2, 'repository', $3, $4) \
             ON CONFLICT (principal_type, principal_id, target_type, target_id) DO NOTHING \
             RETURNING id",
        )
        .bind(ptype)
        .bind(pid)
        .bind(repo_id)
        .bind(&actions)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;
        if let Some(id) = id {
            arsenal_store::query(
                "INSERT INTO compat_permission_grants (permission_id) VALUES ($1)",
            )
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
    }
    tx.commit().await.map_err(db_err)?;
    state.permission_service.invalidate_cache();
    invalidate_path_scoped();
    Ok(())
}

fn unknown_target(name: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("Permission target '{name}' does not exist"))
}

/// Parse a body and check every name it references exists: repositories of
/// the `repo` section (pseudo keys aside), users and groups.
async fn validated(state: &SharedState, name: &str, body: &[u8]) -> ApiResult<Target> {
    let target = Target::parse(name, &parse_object(body)?)?;
    check_references(state, &target).await?;
    Ok(target)
}

/// Check every name `target` references exists: repositories of the `repo`
/// section (pseudo keys aside), users and groups (`400` otherwise).
pub(crate) async fn check_references(state: &SharedState, target: &Target) -> ApiResult<()> {
    if let Some(repo) = target.sections.get("repo") {
        let keys: Vec<String> = repo
            .repositories
            .iter()
            .filter(|k| !PSEUDO_REPOS.contains(&k.as_str()))
            .cloned()
            .collect();
        let found: Vec<String> =
            arsenal_store::query_scalar("SELECT key FROM repositories WHERE key = ANY($1)")
                .bind(&keys)
                .fetch_all(&state.db)
                .await
                .map_err(db_err)?;
        if let Some(missing) = keys.iter().find(|k| !found.contains(k)) {
            return Err(ArtifactoryError::bad_request(format!(
                "Repository '{missing}' does not exist"
            )));
        }
    }
    let (users, groups) = target.principals();
    user_ids(&state.db, &users).await?;
    group_ids(&state.db, &groups).await?;
    Ok(())
}

pub(crate) async fn find_target(state: &SharedState, name: &str) -> ApiResult<Option<Target>> {
    let doc: Option<Value> = arsenal_store::query_scalar(
        "SELECT document FROM compat_permission_targets WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?;
    let Some(doc) = doc else {
        return Ok(None);
    };
    let bindings = load_bindings(&state.db, Some(name)).await?;
    Ok(bound_target(name, &doc, &bindings))
}

/// `<base>/api/v2/security/permissions/<name>`.
pub fn target_uri(base: &str, name: &str) -> String {
    format!(
        "{base}/api/v2/security/permissions/{}",
        urlencoding::encode(name).into_owned()
    )
}

/// `GET /artifactory/api/v2/security/permissions`.
pub async fn list(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> ApiResult<Json<Value>> {
    let names: Vec<String> =
        arsenal_store::query_scalar("SELECT name FROM compat_permission_targets ORDER BY name")
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?;
    let base = artifactory_base(&headers, &uri);
    Ok(Json(Value::Array(
        names
            .iter()
            .map(|n| json!({"name": n, "uri": target_uri(&base, n)}))
            .collect(),
    )))
}

/// `GET` (and `HEAD`) `/artifactory/api/v2/security/permissions/<name>`.
pub async fn get_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let t = find_target(&state, &name)
        .await?
        .ok_or_else(|| unknown_target(&name))?;
    Ok(Json(t.document()))
}

/// Validate that a non-admin caller who holds `manage` on `existing` only
/// grants actions they hold themselves in `updated`, and never grants `manage`
/// (`REQ-LATER-MISC-052`).
pub(crate) fn validate_non_admin_delegation(
    existing: &Target,
    updated: &Target,
    caller_username: &str,
    caller_groups: &[String],
) -> Result<(), String> {
    if existing.sections.keys().ne(updated.sections.keys()) {
        return Err("Only administrators can change permission target sections".into());
    }
    let caller_users = vec![caller_username.to_string()];
    for (sec_name, new_sec) in &updated.sections {
        let old_sec = &existing.sections[sec_name];
        if new_sec.repositories != old_sec.repositories
            || new_sec.include != old_sec.include
            || new_sec.exclude != old_sec.exclude
        {
            return Err("Only administrators can change repository or path coverage".into());
        }
        let held = old_sec.actions_of(&caller_users, caller_groups);
        if !held.iter().any(|a| a == "manage") {
            return Err(format!(
                "Caller lacks manage permission on section {sec_name} of {}",
                existing.name
            ));
        }
        let delegable: std::collections::BTreeSet<&str> = held
            .iter()
            .map(String::as_str)
            .filter(|a| *a != "manage")
            .collect();

        let check_map = |new_map: &BTreeMap<String, Vec<String>>,
                         old_map: &BTreeMap<String, Vec<String>>,
                         kind: &str|
         -> Result<(), String> {
            for (principal, new_actions) in new_map {
                let prev: std::collections::BTreeSet<&str> = old_map
                    .get(principal)
                    .map(|v| v.iter().map(String::as_str).collect())
                    .unwrap_or_default();
                for act in new_actions {
                    if prev.contains(act.as_str()) {
                        continue;
                    }
                    if act == "manage" {
                        return Err(format!(
                            "Non-admin cannot grant manage to {kind} {principal}"
                        ));
                    }
                    if !delegable.contains(act.as_str()) {
                        return Err(format!(
                            "Non-admin cannot grant {act} to {kind} {principal} without holding it"
                        ));
                    }
                }
            }
            Ok(())
        };

        check_map(&new_sec.users, &old_sec.users, "user")?;
        check_map(&new_sec.groups, &old_sec.groups, "group")?;
    }
    Ok(())
}

/// `PUT /artifactory/api/v2/security/permissions/<name>`: create or replace.
/// Admins have full access; non-admins with `manage` on an existing target may
/// update it subject to [`validate_non_admin_delegation`] (`REQ-LATER-MISC-052`).
pub async fn create_or_replace(
    State(state): State<SharedState>,
    CompatUser(caller): CompatUser,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    if matches!(
        caller.allowed_repo_ids,
        crate::models::access_scope::AccessScope::Restricted(_)
    ) {
        return Err(ArtifactoryError::forbidden(
            crate::compat::auth::SCOPED_TOKEN_REFUSED,
        ));
    }
    if !caller.has_scope("admin") {
        return Err(ArtifactoryError::forbidden(
            "Token cannot manage permissions",
        ));
    }
    let t = validated(&state, &name, &body).await?;
    store_target_as(
        &state.db,
        &t,
        true,
        (!caller.is_admin).then_some(caller.user_id),
    )
    .await?;
    sync_grants(&state).await?;
    Ok(text_ok(StatusCode::OK, String::new()))
}

/// `POST /artifactory/api/v2/security/permissions/<name>`: create only.
pub async fn create(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let t = validated(&state, &name, &body).await?;
    if !store_target(&state.db, &t, false).await? {
        return Err(ArtifactoryError::new(
            StatusCode::CONFLICT,
            format!("Permission target '{name}' already exists"),
        ));
    }
    sync_grants(&state).await?;
    Ok(text_ok(StatusCode::CREATED, String::new()))
}

/// `DELETE /artifactory/api/v2/security/permissions/<name>`. The
/// repositories and principals it references are untouched.
pub async fn delete(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    if !remove_target(&state, &name).await? {
        return Err(unknown_target(&name));
    }
    Ok(text_ok(
        StatusCode::OK,
        format!("Permission Target '{name}' has been removed successfully."),
    ))
}

/// Remove target `name` and recompute the grants; `false` when it did not
/// exist.
pub(crate) async fn remove_target(state: &SharedState, name: &str) -> ApiResult<bool> {
    let removed = arsenal_store::query("DELETE FROM compat_permission_targets WHERE name = $1")
        .bind(name)
        .execute(&state.db)
        .await
        .map_err(db_err)?
        .rows_affected();
    if removed == 0 {
        return Ok(false);
    }
    sync_grants(state).await?;
    Ok(true)
}

async fn views(state: &SharedState, users: &[String], groups: &[String]) -> ApiResult<Json<Value>> {
    let targets = load_targets(&state.db).await?;
    Ok(Json(Value::Array(
        targets
            .iter()
            .filter_map(|t| t.principal_view(users, groups))
            .collect(),
    )))
}

/// `GET /artifactory/api/v2/security/permissions/users/<user>`: the targets
/// granting the user something, directly or through its groups.
pub async fn user_view(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(user): Path<String>,
) -> ApiResult<Json<Value>> {
    if user == ANONYMOUS_USER {
        return views(&state, &[user], &[]).await;
    }
    let id = user_ids(&state.db, std::slice::from_ref(&user))
        .await
        .map_err(|_| ArtifactoryError::not_found(format!("User '{user}' does not exist")))?[0];
    let groups: Vec<String> = arsenal_store::query_scalar(
        "SELECT g.name FROM user_group_members m JOIN groups g ON g.id = m.group_id \
         WHERE m.user_id = $1",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    views(&state, &[user], &groups).await
}

/// `GET /artifactory/api/v2/security/permissions/groups/<group>`.
pub async fn group_view(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(group): Path<String>,
) -> ApiResult<Json<Value>> {
    group_ids(&state.db, std::slice::from_ref(&group))
        .await
        .map_err(|_| ArtifactoryError::not_found(format!("Group '{group}' does not exist")))?;
    views(&state, &[], &[group]).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn parse(name: &str, v: Value) -> Result<Target, ParseError> {
        Target::parse(name, v.as_object().unwrap())
    }

    fn sample() -> Target {
        parse(
            "p",
            json!({"name": "p", "repo": {"repositories": ["r1"],
                "actions": {"users": {"u": ["w", "read", "read"]}, "groups": {"g": ["annotate"]}}},
                "build": {"repositories": ["artifactory-build-info"],
                "actions": {"users": {"u": ["read"]}}}}),
        )
        .unwrap()
    }

    #[test]
    fn defaults_are_filled_and_actions_canonical() {
        let doc = sample().document();
        assert_eq!(doc["name"], "p");
        assert_eq!(doc["repo"]["include-patterns"], json!(["**"]));
        assert_eq!(doc["repo"]["exclude-patterns"], json!([]));
        assert_eq!(
            doc["repo"]["actions"]["users"]["u"],
            json!(["read", "write"])
        );
        assert_eq!(doc["repo"]["actions"]["groups"]["g"], json!(["annotate"]));
        assert!(doc.get("releaseBundle").is_none());
        // A stored document parses back to the same target.
        assert_eq!(parse("p", doc).unwrap(), sample());
    }

    #[test]
    fn empty_actions_render_as_an_empty_object() {
        let t = parse("p", json!({"repo": {"repositories": ["r"], "actions": {}}})).unwrap();
        assert_eq!(t.document()["repo"]["actions"], json!({}));
        let t = parse(
            "p",
            json!({"repo": {"repositories": ["r"], "actions": {"users": {"u": []}}}}),
        )
        .unwrap();
        assert!(t.sections["repo"].users.is_empty());
    }

    #[test]
    fn cli_template_strings_are_lists() {
        let t = parse(
            "p",
            json!({"repo": {"repositories": "a, b", "include-patterns": "**",
                "exclude-patterns": "", "actions": {"groups": {"g": "read,write"}}}}),
        )
        .unwrap();
        let s = &t.sections["repo"];
        assert_eq!(s.repositories, ["a", "b"]);
        assert_eq!(s.include, ["**"]);
        assert!(s.exclude.is_empty());
        assert_eq!(s.groups["g"], ["read", "write"]);
        assert!(s.whole_repository());
    }

    #[test]
    fn refusals() {
        assert!(matches!(
            parse("p", json!({"name": "q", "repo": {"repositories": ["r"]}})),
            Err(ParseError::NameMismatch(_))
        ));
        for body in [
            json!({"name": "p"}),
            json!({"repo": {"repositories": ["r"], "actions": {"users": {"u": ["fly"]}}}}),
            json!({"repo": {"repositories": [1]}}),
            json!({"repo": "x"}),
            json!({"repo": {"actions": []}}),
            json!({"name": 1, "repo": {}}),
        ] {
            assert!(
                matches!(parse("p", body.clone()), Err(ParseError::Invalid(_))),
                "{body}"
            );
        }
        let e: ArtifactoryError = ParseError::NameMismatch("x".into()).into();
        assert_eq!(e.status, StatusCode::CONFLICT);
        let e: ArtifactoryError = ParseError::Invalid("x".into()).into();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn rebinding_follows_the_identity_not_the_name() {
        let mut t = parse(
            "p",
            json!({"repo": {"repositories": ["r1"], "actions": {
                "users": {"gone": ["read"], "old": ["write"], "kept": ["read"],
                          "anonymous": ["read"]},
                "groups": {"g": ["delete"], "dropped": ["read"]}}}}),
        )
        .unwrap();
        let bound = Bindings {
            users: HashMap::from([
                ("old".to_string(), "kept".to_string()),
                ("kept".to_string(), "kept".to_string()),
            ]),
            groups: HashMap::from([("g".to_string(), "g2".to_string())]),
        };
        t.rebind(&bound);
        let s = &t.sections["repo"];
        assert_eq!(
            s.users,
            BTreeMap::from([
                ("anonymous".to_string(), vec!["read".to_string()]),
                (
                    "kept".to_string(),
                    vec!["read".to_string(), "write".to_string()]
                ),
            ])
        );
        assert_eq!(
            s.groups,
            BTreeMap::from([("g2".to_string(), vec!["delete".to_string()])])
        );
        // Nothing bound: only anonymous survives.
        t.rebind(&Bindings::default());
        assert_eq!(
            t.sections["repo"].users.keys().collect::<Vec<_>>(),
            ["anonymous"]
        );
        assert!(t.sections["repo"].groups.is_empty());
    }

    #[test]
    fn principal_views_are_flat() {
        let t = sample();
        let v = t
            .principal_view(&["u".to_string()], &["g".to_string()])
            .unwrap();
        assert_eq!(v["repo"]["actions"], json!(["read", "write", "annotate"]));
        assert_eq!(v["repo"]["repositories"], json!(["r1"]));
        assert_eq!(v["build"]["actions"], json!(["read"]));
        let v = t.principal_view(&[], &["g".to_string()]).unwrap();
        assert_eq!(v["repo"]["actions"], json!(["annotate"]));
        assert!(v.get("build").is_none());
        assert!(t.principal_view(&["x".to_string()], &[]).is_none());
    }

    fn repos() -> Vec<RepoRef> {
        [("l", "local"), ("r", "remote"), ("v", "virtual")]
            .iter()
            .enumerate()
            .map(|(i, (k, t))| RepoRef {
                id: Uuid::from_u128(i as u128 + 1),
                key: k.to_string(),
                repo_type: t.to_string(),
            })
            .collect()
    }

    #[test]
    fn pseudo_keys_expand() {
        let repos = repos();
        let keys = |ks: &[&str]| -> Vec<String> {
            let k: Vec<String> = ks.iter().map(|s| s.to_string()).collect();
            expand_repositories(&k, &repos)
                .iter()
                .map(|r| r.key.clone())
                .collect()
        };
        assert_eq!(keys(&["ANY"]), ["l", "r", "v"]);
        assert_eq!(keys(&["ANY LOCAL"]), ["l"]);
        assert_eq!(keys(&["ANY REMOTE"]), ["r"]);
        assert_eq!(keys(&["v", "nope"]), ["v"]);
    }

    #[test]
    fn grants_union_and_skip_patterned_targets() {
        let repos = repos();
        let uid = Uuid::from_u128(10);
        let gid = Uuid::from_u128(20);
        let users = HashMap::from([("u".to_string(), uid)]);
        let groups = HashMap::from([("g".to_string(), gid)]);
        let t1 = parse(
            "a",
            json!({"repo": {"repositories": ["l"], "actions": {
                "users": {"u": ["read", "manage", "distribute"], "ghost": ["read"],
                          "anonymous": ["read", "write"]},
                "groups": {"g": ["annotate"]}}}}),
        )
        .unwrap();
        let t2 = parse(
            "b",
            json!({"repo": {"repositories": ["ANY LOCAL"], "actions": {"users": {"u": ["delete"]}}}}),
        )
        .unwrap();
        let patterned = parse(
            "c",
            json!({"repo": {"repositories": ["r"], "include-patterns": ["a/**"],
                "actions": {"users": {"u": ["read"]}}}}),
        )
        .unwrap();
        let build_only = parse(
            "d",
            json!({"build": {"repositories": ["r"], "actions": {"users": {"u": ["read"]}}}}),
        )
        .unwrap();
        let g = desired_grants(&[t1, t2, patterned, build_only], &repos, &users, &groups);
        let l = repos[0].id;
        assert_eq!(g.len(), 3, "{g:?}");
        assert_eq!(
            g[&(Principal::User(uid), l)],
            BTreeSet::from(["read", "admin", "delete"])
        );
        assert_eq!(g[&(Principal::Group(gid), l)], BTreeSet::from(["annotate"]));
        assert_eq!(g[&(Principal::Anonymous, l)], BTreeSet::from(["read"]));
    }

    #[test]
    fn action_names() {
        assert_eq!(canonical_action("r"), Some("read"));
        assert_eq!(canonical_action("managedXrayMeta"), Some("managedXrayMeta"));
        assert_eq!(canonical_action("admin"), None);
        assert_eq!(native_action("manage"), Some("admin"));
        assert_eq!(native_action("distribute"), None);
        assert_eq!(
            Principal::Anonymous.columns(),
            (ANONYMOUS_PRINCIPAL_TYPE, Uuid::nil())
        );
        assert_eq!(
            target_uri("http://h/artifactory", "a b"),
            "http://h/artifactory/api/v2/security/permissions/a%20b"
        );
    }

    #[test]
    fn path_scoped_covers_named_and_pseudo_keys() {
        let repos = vec![
            RepoRef {
                id: Uuid::from_u128(1),
                key: "loc".into(),
                repo_type: "local".into(),
            },
            RepoRef {
                id: Uuid::from_u128(2),
                key: "rem".into(),
                repo_type: "remote".into(),
            },
        ];
        let scoped = |keys: &[&str]| PathScoped {
            targets: vec![Target {
                name: "t".into(),
                sections: BTreeMap::from([(
                    "repo".to_string(),
                    Section {
                        repositories: keys.iter().map(|k| k.to_string()).collect(),
                        include: vec!["a/**".into()],
                        ..Section::default()
                    },
                )]),
            }],
            repos: repos.clone(),
        };
        let k = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(scoped(&["loc"]).covers(&k(&["loc"])));
        assert!(!scoped(&["loc"]).covers(&k(&["rem"])));
        assert!(scoped(&["ANY REMOTE"]).covers(&k(&["x", "rem"])));
        assert!(!scoped(&["ANY LOCAL"]).covers(&k(&["rem"])));
        assert!(scoped(&["ANY"]).covers(&k(&["loc"])));
        // A key no repository has is covered by nothing, pseudo keys included.
        assert!(!scoped(&["ANY"]).covers(&k(&["gone"])));
        assert!(!PathScoped::default().covers(&k(&["loc"])));
    }

    #[test]
    fn a_principal_left_unbound_is_named() {
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let row = |k: &str, n: &str| (k.to_string(), n.to_string());
        let bound = vec![row("user", "u"), row("group", "g")];
        assert_eq!(first_unbound(&v(&["u"]), &v(&["g"]), &bound), None);
        assert_eq!(first_unbound(&[], &[], &[]), None);
        assert_eq!(
            first_unbound(&v(&["u", "ghost"]), &v(&["g"]), &bound).as_deref(),
            Some("User 'ghost' does not exist")
        );
        // A group bound under a user's name does not count, nor the reverse.
        assert_eq!(
            first_unbound(&v(&["u"]), &v(&["u"]), &bound).as_deref(),
            Some("Group 'u' does not exist")
        );
        assert_eq!(
            first_unbound(&v(&["g"]), &[], &bound).as_deref(),
            Some("User 'g' does not exist")
        );
    }

    /// A principal deleted between `validated` and the write (the race
    /// `validated` cannot see) is a 400 and leaves no target behind.
    #[tokio::test]
    async fn store_target_refuses_a_principal_that_is_gone() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let name = format!("r39-{}", Uuid::new_v4());
        let ghost = format!("ghost-{}", Uuid::new_v4());
        let t = parse(
            &name,
            json!({"repo": {"repositories": ["ANY"], "actions": {"users": {ghost.clone(): ["read"]}}}}),
        )
        .unwrap();
        for replace in [false, true] {
            let err = store_target(&db, &t, replace).await.unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST);
            assert_eq!(err.messages, [format!("User '{ghost}' does not exist")]);
            let left: i64 = arsenal_store::query_scalar(
                "SELECT count(*) FROM compat_permission_targets WHERE name = $1",
            )
            .bind(&name)
            .fetch_one(&db)
            .await
            .unwrap();
            assert_eq!(
                left, 0,
                "replace={replace}: the target write is rolled back"
            );
        }
        // Only anonymous: nothing to bind, the write goes through.
        let anon = parse(
            &name,
            json!({"repo": {"repositories": ["ANY"], "actions": {"users": {"anonymous": ["read"]}}}}),
        )
        .unwrap();
        assert!(store_target(&db, &anon, false).await.unwrap());
        arsenal_store::query("DELETE FROM compat_permission_targets WHERE name = $1")
            .bind(&name)
            .execute(&db)
            .await
            .unwrap();
    }

    /// A failed load is not cached and grants nothing; an invalidation
    /// forces the next request to reload.
    #[tokio::test]
    async fn path_scoped_fails_closed_and_is_invalidated() {
        let db = arsenal_store::driver::PoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(200))
            .connect_lazy("http://127.0.0.1:1")
            .unwrap();
        let before = PATH_SCOPED_GENERATION.load(Ordering::SeqCst);
        let got = path_scoped(&db).await;
        assert!(got.targets.is_empty() && got.repos.is_empty());
        assert!(
            PATH_SCOPED.read().unwrap().is_none(),
            "errors are not cached"
        );
        invalidate_path_scoped();
        assert!(PATH_SCOPED_GENERATION.load(Ordering::SeqCst) > before);
    }
}
