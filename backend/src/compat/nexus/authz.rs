//! The Nexus privilege engine over the fork's native principals
//! (REQ-NEXUS-SECURITY-023..027, SYSTEM-029 groundwork).
//!
//! Nexus authorizes with Apache Shiro wildcard permissions
//! (`nexus:<domain>:<actions>`, `nexus:repository-view:<fmt>:<repo>:<actions>`,
//! ...). A principal holds roles, a role holds privileges and child roles, a
//! privilege expands to one permission. This module implements that chain:
//!
//! - [`Permission`]: Shiro's `WildcardPermission` (case-insensitive parts,
//!   `,` lists, `*`, implied trailing parts);
//! - [`Privilege`]: the privilege types and the permission each expands to,
//!   including the built-in (`nx-all`, `nx-users-read`, ...) and the
//!   generated per-repository privileges (`nx-repository-view-raw-r-read`),
//!   which are computed from their name and never stored;
//! - [`SecurityCatalog`]: where roles and privileges come from. The native
//!   catalog reads the principal's roles from the fork's `user_roles`; the
//!   Nexus role and privilege stores (N4.2/N4.3) plug in behind the same
//!   trait;
//! - [`effective_permissions`]: the nested-role expansion, evaluated fresh on
//!   every request (no cache, so a revoked privilege is gone on the next
//!   request);
//! - [`ENDPOINTS`]: the endpoint → permission table, used by
//!   [`nexus_authz_middleware`] and by the permission catalogue (SYSTEM-029).
//!
//! A denial is `403` for an authenticated caller and on the REST API for the
//! anonymous user; on `/repository/...` the anonymous user gets the `401`
//! challenge instead, so clients retry with credentials (SECURITY-029).

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::sync::Arc;

use arsenal_store::StorePool;
use async_trait::async_trait;
use axum::{
    extract::{Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

use super::auth::{challenge_scope, NexusPrincipal};
use super::error::{ChallengeScope, NexusError};

// ---------------------------------------------------------------- permission

/// A Shiro `WildcardPermission`: `:`-separated parts, each a set of
/// `,`-separated tokens, compared case-insensitively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permission {
    parts: Vec<BTreeSet<String>>,
}

impl Permission {
    /// Parse `s`. Empty parts are dropped token-wise; a permission with no
    /// tokens at all is `None` (Shiro refuses it).
    pub fn parse(s: &str) -> Option<Self> {
        let parts: Vec<BTreeSet<String>> = s
            .trim()
            .split(':')
            .map(|part| {
                part.split(',')
                    .map(|t| t.trim().to_ascii_lowercase())
                    .filter(|t| !t.is_empty())
                    .collect::<BTreeSet<_>>()
            })
            .collect();
        if parts.iter().any(BTreeSet::is_empty) {
            return None;
        }
        Some(Self { parts })
    }

    fn part_is_wildcard(part: &BTreeSet<String>) -> bool {
        part.contains("*")
    }

    /// Whether holding `self` allows `other` (Shiro `implies`).
    pub fn implies(&self, other: &Permission) -> bool {
        for (i, other_part) in other.parts.iter().enumerate() {
            // A shorter held permission implies everything below it.
            let Some(part) = self.parts.get(i) else {
                return true;
            };
            if !Self::part_is_wildcard(part) && !other_part.is_subset(part) {
                return false;
            }
        }
        // Remaining held parts must be wildcards.
        self.parts[other.parts.len().min(self.parts.len())..]
            .iter()
            .all(Self::part_is_wildcard)
    }
}

impl std::fmt::Display for Permission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = self
            .parts
            .iter()
            .map(|p| p.iter().cloned().collect::<Vec<_>>().join(","))
            .collect();
        f.write_str(&parts.join(":"))
    }
}

/// The permissions a principal holds, after role expansion.
#[derive(Debug, Clone, Default)]
pub struct PermissionSet {
    held: Vec<Permission>,
    /// The presenting credential's ceiling (a scoped or repository-restricted
    /// API token); `None` for an unrestricted credential.
    ceiling: Option<TokenCeiling>,
}

/// What a scoped or repository-restricted native credential may do through
/// the Nexus layer, whatever its owner's roles grant: the owner's Nexus
/// permissions are intersected with this.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenCeiling {
    /// The token's scopes; `None` = action-unrestricted.
    pub scopes: Option<Vec<String>>,
    /// The repository keys (lower-cased) the token is restricted to; `None`
    /// = every repository.
    pub repositories: Option<Vec<String>>,
}

impl TokenCeiling {
    /// The ceiling of `ext`, `None` when it restricts nothing.
    pub fn of(
        ext: &crate::api::middleware::auth::AuthExtension,
        repository_keys: Option<Vec<String>>,
    ) -> Option<Self> {
        (ext.scopes.is_some() || repository_keys.is_some()).then(|| Self {
            scopes: ext.scopes.clone(),
            repositories: repository_keys
                .map(|keys| keys.into_iter().map(|k| k.to_ascii_lowercase()).collect()),
        })
    }

    fn has_scope(&self, scope: &str) -> bool {
        match &self.scopes {
            None => true,
            Some(s) => crate::services::token_service::scopes_grant_access(s, scope),
        }
    }

    /// The native scope a Nexus `domain`/`action` pair needs.
    fn scope_for(domain: &str, action: &str) -> &'static str {
        let read = matches!(action, "read" | "browse");
        match domain {
            "repository-view" | "repository-content-selector" => match action {
                "read" | "browse" => "read:artifacts",
                "add" | "edit" => "write:artifacts",
                "delete" => "delete:artifacts",
                _ => "admin",
            },
            "repository-admin" => match action {
                "read" | "browse" => "read:repositories",
                "add" | "edit" | "create" | "update" => "write:repositories",
                "delete" => "delete:repositories",
                _ => "admin",
            },
            "search" | "healthcheck" if read => "read:artifacts",
            "users" if read => "read:users",
            "users" => "write:users",
            _ => "admin",
        }
    }

    /// Whether the ceiling lets `wanted` through. Fails closed: a permission
    /// whose shape it does not know needs the `admin` scope and no
    /// repository restriction.
    pub fn allows(&self, wanted: &Permission) -> bool {
        let part = |i: usize| wanted.parts.get(i);
        if part(0).is_none_or(|p| p.len() != 1 || !p.contains("nexus")) {
            return false;
        }
        let Some(domains) = part(1) else {
            return false;
        };
        for domain in domains {
            let repo_scoped = matches!(
                domain.as_str(),
                "repository-view" | "repository-admin" | "repository-content-selector"
            );
            // Below `nexus:<domain>` the action is the last part.
            let action_part = if repo_scoped { 4 } else { 2 };
            let actions: Vec<&str> = match part(action_part) {
                Some(a) => a.iter().map(String::as_str).collect(),
                // Asking for every action asks for all of them.
                None => vec!["*"],
            };
            for action in actions {
                if !self.has_scope(Self::scope_for(domain, action)) {
                    return false;
                }
            }
            if let Some(allowed) = &self.repositories {
                if repo_scoped {
                    let Some(repos) = part(3) else {
                        return false;
                    };
                    if repos.iter().any(|r| r == "*" || !allowed.contains(r)) {
                        return false;
                    }
                } else if !matches!(domain.as_str(), "search" | "healthcheck") {
                    // A repository-restricted credential administers nothing.
                    return false;
                }
            }
        }
        true
    }
}

impl PermissionSet {
    pub fn push(&mut self, p: Permission) {
        if !self.held.contains(&p) {
            self.held.push(p);
        }
    }

    pub fn permits(&self, wanted: &Permission) -> bool {
        self.held.iter().any(|h| h.implies(wanted))
            && self.ceiling.as_ref().is_none_or(|c| c.allows(wanted))
    }

    /// This set under `ceiling`.
    pub fn with_ceiling(mut self, ceiling: Option<TokenCeiling>) -> Self {
        self.ceiling = ceiling;
        self
    }

    /// [`permits`](Self::permits) for a permission string; an unparseable
    /// string is never permitted.
    pub fn permits_str(&self, wanted: &str) -> bool {
        Permission::parse(wanted).is_some_and(|w| self.permits(&w))
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

// ----------------------------------------------------------------- privilege

/// The `nexus:repository-view` / `nexus:repository-admin` permission's
/// domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryDomain {
    View,
    Admin,
}

impl RepositoryDomain {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::View => "repository-view",
            Self::Admin => "repository-admin",
        }
    }
}

/// A Nexus privilege, by type (`/v1/security/privileges/<type>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Privilege {
    /// `nexus:<domain>:<actions>` with CRUD actions.
    Application {
        domain: String,
        actions: Vec<String>,
    },
    /// A raw permission pattern.
    Wildcard { pattern: String },
    /// `nexus:repository-{view,admin}:<fmt>:<repo>:<actions>` with BREAD actions.
    Repository {
        domain: RepositoryDomain,
        format: String,
        repository: String,
        actions: Vec<String>,
    },
    /// `nexus:repository-content-selector:<selector>:<fmt>:<repo>:<actions>`.
    /// Path matching against the selector is the content dispatcher's job
    /// (N4.5); here it only grants the permission string.
    ContentSelector {
        selector: String,
        format: String,
        repository: String,
        actions: Vec<String>,
    },
    /// `nexus:script:<name>:<actions>`.
    Script { name: String, actions: Vec<String> },
}

/// A privilege action as the REST API spells it (`READ`, `ALL`, ...) in
/// Nexus's CRUD vocabulary (application privileges).
pub fn crud_action(action: &str) -> String {
    match action.to_ascii_uppercase().as_str() {
        "ALL" => "*".into(),
        "ADD" | "CREATE" => "create".into(),
        "READ" | "BROWSE" => "read".into(),
        "EDIT" | "UPDATE" => "update".into(),
        other => other.to_ascii_lowercase(),
    }
}

/// A privilege action in Nexus's BREAD vocabulary (repository, selector and
/// script privileges).
pub fn bread_action(action: &str) -> String {
    match action.to_ascii_uppercase().as_str() {
        "ALL" => "*".into(),
        other => other.to_ascii_lowercase(),
    }
}

fn actions_part(actions: &[String]) -> String {
    if actions.is_empty() {
        // Shiro refuses an empty part; a privilege without actions grants
        // nothing, which a never-matching token expresses.
        return "-".into();
    }
    actions.join(",")
}

impl Privilege {
    /// The permission string this privilege grants (`actions` already in
    /// the vocabulary of the type, see [`crud_action`]/[`bread_action`]).
    pub fn permission_string(&self) -> String {
        match self {
            Self::Application { domain, actions } => {
                format!("nexus:{domain}:{}", actions_part(actions))
            }
            Self::Wildcard { pattern } => pattern.clone(),
            Self::Repository {
                domain,
                format,
                repository,
                actions,
            } => format!(
                "nexus:{}:{format}:{repository}:{}",
                domain.as_str(),
                actions_part(actions)
            ),
            // The format segment is always `*`: the stored format only shows
            // in the properties (REQ-NEXUS-SECURITY-050).
            Self::ContentSelector {
                selector,
                format: _,
                repository,
                actions,
            } => {
                format!(
                    "nexus:repository-content-selector:{selector}:*:{repository}:{}",
                    actions_part(actions)
                )
            }
            Self::Script { name, actions } => {
                format!("nexus:script:{name}:{}", actions_part(actions))
            }
        }
    }

    pub fn permission(&self) -> Option<Permission> {
        Permission::parse(&self.permission_string())
    }
}

/// The built-in "all" privilege.
pub const NX_ALL: &str = "nx-all";
/// The built-in administrator role.
pub const NX_ADMIN: &str = "nx-admin";
/// The built-in anonymous role.
pub const NX_ANONYMOUS: &str = "nx-anonymous";

/// Actions of the generated repository-view privileges, in Nexus's order.
pub const VIEW_ACTIONS: [&str; 6] = ["*", "add", "browse", "delete", "edit", "read"];
/// Actions of the generated repository-admin privileges.
pub const ADMIN_ACTIONS: [&str; 5] = ["*", "browse", "delete", "edit", "read"];

/// Application domains of the built-in `nx-<domain>-<action>` privileges.
pub const BUILTIN_APP_DOMAINS: [&str; 22] = [
    "analytics",
    "apikey",
    "atlas",
    "blobstores",
    "capabilities",
    "component-upload",
    "datastores",
    "healthcheck",
    "ldap",
    "licensing",
    "logging",
    "metrics",
    "privileges",
    "roles",
    "search",
    "selectors",
    "settings",
    "ssl-truststore",
    "tasks",
    "users",
    "wonderland",
    "iq-violation-summary",
];

const BUILTIN_APP_ACTIONS: [&str; 6] = ["all", "browse", "create", "delete", "read", "update"];

/// The privilege named `name` when it is built in or generated, so it never
/// needs storing: `nx-all`, `nx-userschangepw`, `nx-<domain>-<action>`,
/// `nx-repository-{view,admin}-<fmt>-<repo>-<action>`,
/// `nx-script-<name>-<action>`.
pub fn builtin_privilege(name: &str) -> Option<Privilege> {
    if name == NX_ALL {
        return Some(Privilege::Wildcard {
            pattern: "nexus:*".into(),
        });
    }
    if name == "nx-userschangepw" {
        return Some(Privilege::Application {
            domain: "userschangepw".into(),
            actions: vec!["create".into(), "read".into()],
        });
    }
    if let Some(p) = generated_repository_privilege(name) {
        return Some(p);
    }
    let rest = name.strip_prefix("nx-")?;
    if let Some(script) = rest.strip_prefix("script-") {
        let (script, action) = script.rsplit_once('-')?;
        if script.is_empty() || !VIEW_ACTIONS.contains(&action) && action != "run" {
            return None;
        }
        return Some(Privilege::Script {
            name: script.into(),
            actions: vec![action.into()],
        });
    }
    let (domain, action) = rest.rsplit_once('-')?;
    (BUILTIN_APP_DOMAINS.contains(&domain) && BUILTIN_APP_ACTIONS.contains(&action)).then(|| {
        Privilege::Application {
            domain: domain.into(),
            actions: vec![crud_action(action)],
        }
    })
}

/// `nx-repository-view-<fmt>-<repo>-<action>` (and `-admin-`). The format
/// never contains `-` and the action is the last segment, so the repository
/// is everything between (names may contain `-`).
pub fn generated_repository_privilege(name: &str) -> Option<Privilege> {
    let (domain, rest, actions): (_, _, &[&str]) =
        if let Some(rest) = name.strip_prefix("nx-repository-view-") {
            (RepositoryDomain::View, rest, &VIEW_ACTIONS)
        } else {
            let rest = name.strip_prefix("nx-repository-admin-")?;
            (RepositoryDomain::Admin, rest, &ADMIN_ACTIONS)
        };
    let (format, rest) = rest.split_once('-')?;
    let (repository, action) = rest.rsplit_once('-')?;
    if format.is_empty() || repository.is_empty() || !actions.contains(&action) {
        return None;
    }
    Some(Privilege::Repository {
        domain,
        format: format.into(),
        repository: repository.into(),
        actions: vec![action.into()],
    })
}

/// The name of a generated privilege.
pub fn generated_name(domain: RepositoryDomain, format: &str, repo: &str, action: &str) -> String {
    format!("nx-{}-{format}-{repo}-{action}", domain.as_str())
}

// --------------------------------------------------------------------- roles

/// A role's grants: privilege names and child role ids.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleDef {
    pub privileges: Vec<String>,
    pub roles: Vec<String>,
}

/// The built-in roles (read-only in Nexus).
pub fn builtin_role(id: &str) -> Option<RoleDef> {
    match id {
        NX_ADMIN => Some(RoleDef {
            privileges: vec![NX_ALL.into()],
            roles: vec![],
        }),
        NX_ANONYMOUS => Some(RoleDef {
            privileges: vec![
                "nx-healthcheck-read".into(),
                "nx-search-read".into(),
                "nx-repository-view-*-*-read".into(),
                "nx-repository-view-*-*-browse".into(),
            ],
            roles: vec![],
        }),
        _ => None,
    }
}

/// Who is asked about: a resolved native user, or a Nexus user id (the
/// anonymous user, `access-check`'s `userId`).
#[derive(Debug, Clone)]
pub enum Subject {
    Native { user_id: uuid::Uuid, is_admin: bool },
    UserId(String),
}

impl Subject {
    pub fn of(principal: &NexusPrincipal) -> Option<Self> {
        match principal {
            NexusPrincipal::Unauthenticated => None,
            NexusPrincipal::Anonymous { user_id } => Some(Self::UserId(user_id.clone())),
            NexusPrincipal::User(ext) => Some(Self::Native {
                user_id: ext.user_id,
                is_admin: ext.is_admin,
            }),
        }
    }
}

/// Where roles and privileges are looked up. Implementations must not cache
/// across requests: a change applies on the next request.
#[async_trait]
pub trait SecurityCatalog: Send + Sync {
    /// The role ids directly assigned to `subject`.
    async fn subject_roles(&self, subject: &Subject) -> Vec<String>;
    /// A role's grants; `None` for an unknown role.
    async fn role(&self, id: &str) -> Option<RoleDef>;
    /// A privilege by name; `None` for an unknown one.
    async fn privilege(&self, name: &str) -> Option<Privilege>;
    /// The keys of the repositories `ids` (a restricted token's allowlist).
    /// Fails closed: an unknown id names no repository.
    async fn repository_keys(&self, _ids: &[uuid::Uuid]) -> Vec<String> {
        Vec::new()
    }
}

/// Roles of a subject, nested roles expanded (cycle-safe), in discovery
/// order.
pub async fn effective_roles(catalog: &dyn SecurityCatalog, subject: &Subject) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    let mut queue: VecDeque<String> = catalog.subject_roles(subject).await.into();
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id.clone()) {
            continue;
        }
        order.push(id.clone());
        if let Some(def) = catalog.role(&id).await {
            queue.extend(def.roles);
        }
    }
    order
}

/// Every permission `subject` holds through its roles.
pub async fn effective_permissions(
    catalog: &dyn SecurityCatalog,
    subject: &Subject,
) -> PermissionSet {
    let mut set = PermissionSet::default();
    let mut seen = HashSet::new();
    for role in effective_roles(catalog, subject).await {
        let Some(def) = catalog.role(&role).await else {
            continue;
        };
        for name in def.privileges {
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(p) = catalog.privilege(&name).await.and_then(|p| p.permission()) {
                set.push(p);
            }
        }
    }
    set
}

/// The catalog over the fork's own tables: a principal's roles are its
/// native `user_roles` (by role name), native admins hold `nx-admin`, roles
/// are the built-ins and `nexus_role_config` (N4.2), and privileges resolve
/// to the built-ins until the privilege store (N4.3) extends this.
pub struct NativeCatalog {
    pub db: StorePool,
}

/// The roles of a Nexus user id. The built-in `anonymous` user is listed
/// without a native row until an administrator edits it
/// ([`super::security::users::builtin_anonymous`]); until then it holds the
/// built-in `nx-anonymous` role, as it does on a fresh Nexus. Without this
/// the production setting (anonymous access on, user `anonymous`) granted
/// anonymous callers nothing.
async fn user_id_roles(db: &StorePool, name: &str) -> arsenal_store::Result<Vec<String>> {
    let roles = arsenal_store::query_scalar::<_, String>(
        "SELECT r.name FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
         JOIN users u ON u.id = ur.user_id WHERE u.username = $1 ORDER BY r.name",
    )
    .bind(name)
    .fetch_all(db)
    .await?;
    if !roles.is_empty() || name != super::security::users::ANONYMOUS_ID {
        return Ok(roles);
    }
    let native: bool =
        arsenal_store::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE username = $1)")
            .bind(name)
            .fetch_one(db)
            .await?;
    Ok(if native {
        roles
    } else {
        vec![NX_ANONYMOUS.to_string()]
    })
}

#[async_trait]
impl SecurityCatalog for NativeCatalog {
    async fn subject_roles(&self, subject: &Subject) -> Vec<String> {
        let (rows, admin) = match subject {
            Subject::Native { user_id, is_admin } => (
                arsenal_store::query_scalar::<_, String>(
                    "SELECT r.name FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
                     WHERE ur.user_id = $1 ORDER BY r.name",
                )
                .bind(user_id)
                .fetch_all(&self.db)
                .await,
                *is_admin,
            ),
            Subject::UserId(name) => (user_id_roles(&self.db, name).await, false),
        };
        let mut roles = rows.unwrap_or_else(|e| {
            // Fail closed: no roles means no privileges.
            tracing::warn!(error = %e, "nexus authz: reading user roles failed");
            Vec::new()
        });
        if admin && !roles.iter().any(|r| r == NX_ADMIN) {
            roles.insert(0, NX_ADMIN.into());
        }
        // SECURITY-057: every authenticated principal holds the default role.
        if matches!(subject, Subject::Native { .. }) {
            let fx = crate::compat::nexus::system::capability_effects::current(&self.db).await;
            roles = crate::compat::nexus::system::capability_effects::with_default_role(roles, &fx);
        }
        roles
    }

    async fn role(&self, id: &str) -> Option<RoleDef> {
        if let Some(def) = builtin_role(id) {
            return Some(def);
        }
        // The Nexus roles (N4.2, migration 641), read fresh every time.
        let row: Option<(Vec<String>, Vec<String>)> = arsenal_store::query_as(
            "SELECT c.privileges, c.child_roles FROM roles r \
             JOIN nexus_role_config c ON c.role_id = r.id WHERE r.name = $1",
        )
        .bind(id)
        .fetch_optional(&self.db)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "nexus authz: reading role failed");
            None
        });
        row.map(|(privileges, roles)| RoleDef { privileges, roles })
    }

    async fn privilege(&self, name: &str) -> Option<Privilege> {
        // Stored privileges (N4.3, migration 642) first, read fresh.
        match super::security::privileges::stored(&self.db, name).await {
            Ok(Some(p)) => return p.to_authz(),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(error = %e, "nexus authz: reading privilege failed");
                return None;
            }
        }
        builtin_privilege(name)
    }

    async fn repository_keys(&self, ids: &[uuid::Uuid]) -> Vec<String> {
        arsenal_store::query_scalar::<_, String>("SELECT key FROM repositories WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(&self.db)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "nexus authz: reading token repositories failed");
                Vec::new()
            })
    }
}

// ----------------------------------------------------------------- endpoints

/// How an endpoint's permission is enforced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// No authentication (`authenticated:false`).
    Open,
    /// The middleware checks the permission before the handler runs.
    Static,
    /// The handler checks per object (repository-scoped permissions,
    /// filtered listings); the permission is what the catalogue reports.
    Handler,
}

/// One row of the endpoint → permission table.
#[derive(Debug, Clone, Copy)]
pub struct Endpoint {
    pub method: &'static str,
    /// Absolute path, `{name}` matches one segment.
    pub pattern: &'static str,
    pub permission: Option<&'static str>,
    pub description: &'static str,
    pub tag: &'static str,
    pub gate: Gate,
}

macro_rules! ep {
    ($m:literal, $p:literal, open, $d:literal, $t:literal) => {
        Endpoint {
            method: $m,
            pattern: concat!("/service/rest", $p),
            permission: None,
            description: $d,
            tag: $t,
            gate: Gate::Open,
        }
    };
    ($m:literal, $p:literal, $perm:literal, $gate:ident, $d:literal, $t:literal) => {
        Endpoint {
            method: $m,
            pattern: concat!("/service/rest", $p),
            permission: Some($perm),
            description: $d,
            tag: $t,
            gate: Gate::$gate,
        }
    };
}

/// The endpoint → permission table (one place, also the source of
/// `/internal/ui/api/permissions` and `access-check`).
pub const ENDPOINTS: &[Endpoint] = &[
    ep!(
        "GET",
        "/v1/status",
        open,
        "Get system status (no auth required)",
        "Status"
    ),
    ep!(
        "GET",
        "/v1/status/writable",
        open,
        "Health check endpoint that validates server can respond to read and write requests",
        "Status"
    ),
    ep!(
        "GET",
        "/v1/status/check",
        "nexus:metrics:read",
        Static,
        "Get system status checks",
        "Status"
    ),
    ep!(
        "GET",
        "/v1/system/node",
        "nexus:*",
        Static,
        "Get the node id",
        "Manage node id"
    ),
    ep!(
        "GET",
        "/beta/status/check/cluster",
        "nexus:metrics:read",
        Static,
        "Get the system status checks of every node",
        "Status"
    ),
    ep!(
        "GET",
        "/beta/status/check/{nodeId}",
        "nexus:metrics:read",
        Static,
        "Get the system status checks of one node",
        "Status"
    ),
    ep!(
        "GET",
        "/v1/lifecycle/phase",
        open,
        "Get current lifecycle phase",
        "Lifecycle"
    ),
    ep!(
        "PUT",
        "/v1/lifecycle/phase",
        "nexus:*",
        Static,
        "Move to new lifecycle phase",
        "Lifecycle"
    ),
    ep!(
        "PUT",
        "/v1/lifecycle/bounce",
        "nexus:*",
        Static,
        "Bounce lifecycle phase",
        "Lifecycle"
    ),
    ep!(
        "GET",
        "/v1/system/eula",
        "nexus:settings:read",
        Static,
        "Get the current EULA status",
        "System: EULA"
    ),
    ep!(
        "POST",
        "/v1/system/eula",
        "nexus:settings:update",
        Static,
        "Set the EULA acceptance status",
        "System: EULA"
    ),
    ep!(
        "GET",
        "/v1/system/mandatory-telemetry-acknowledgement",
        "nexus:settings:read",
        Static,
        "Get the mandatory telemetry acknowledgement record",
        "Mandatory Telemetry Acknowledgement"
    ),
    ep!(
        "POST",
        "/v1/system/mandatory-telemetry-acknowledgement",
        "nexus:settings:update",
        Static,
        "Record mandatory telemetry acknowledgement",
        "Mandatory Telemetry Acknowledgement"
    ),
    ep!(
        "GET",
        "/v1/system/license",
        "nexus:licensing:read",
        Static,
        "Get the current license status.",
        "Product Licensing"
    ),
    ep!(
        "POST",
        "/v1/system/license",
        "nexus:licensing:create",
        Static,
        "Upload a new license file.",
        "Product Licensing"
    ),
    ep!(
        "DELETE",
        "/v1/system/license",
        "nexus:licensing:uninstall",
        Static,
        "Uninstall license if present.",
        "Product Licensing"
    ),
    ep!(
        "POST",
        "/v1/support/supportzip",
        "nexus:atlas:create",
        Static,
        "Creates and downloads a support zip",
        "Support"
    ),
    ep!(
        "POST",
        "/v1/support/supportzippath",
        "nexus:atlas:create",
        Static,
        "Creates a support zip and returns the path",
        "Support"
    ),
    // repositories: per-repository checks in the handlers
    ep!(
        "GET",
        "/v1/repositories",
        "nexus:repository-admin:*:*:read",
        Handler,
        "List all repositories",
        "Repository Management"
    ),
    ep!(
        "GET",
        "/v1/repositorySettings",
        "nexus:repository-admin:*:*:read",
        Handler,
        "List repositories with detailed configuration",
        "Repository Management"
    ),
    ep!(
        "DELETE",
        "/v1/repositories/{repositoryName}",
        "nexus:repository-admin:*:*:delete",
        Handler,
        "Delete repository of any format",
        "Repository Management"
    ),
    ep!(
        "GET",
        "/v1/components",
        "nexus:repository-view:*:*:read",
        Handler,
        "List components",
        "components"
    ),
    ep!(
        "GET",
        "/v1/assets",
        "nexus:repository-view:*:*:read",
        Handler,
        "List assets",
        "assets"
    ),
    ep!(
        "GET",
        "/v1/search",
        "nexus:search:read",
        Static,
        "Search components",
        "search"
    ),
    ep!(
        "GET",
        "/v1/search/assets",
        "nexus:search:read",
        Static,
        "Search assets",
        "search"
    ),
    // atlas
    ep!(
        "GET",
        "/atlas/security-diagnostic/user/{userId}",
        "nexus:atlas:read",
        Static,
        "Security diagnostic for a user",
        "Atlas"
    ),
    ep!(
        "GET",
        "/atlas/system-information",
        "nexus:atlas:read",
        Static,
        "Get the system information",
        "Atlas"
    ),
    // security: users
    ep!(
        "GET",
        "/v1/security/users",
        "nexus:users:read",
        Static,
        "Retrieve a list of users",
        "Security management: users"
    ),
    ep!(
        "POST",
        "/v1/security/users",
        "nexus:users:create",
        Static,
        "Create a new user in the default source",
        "Security management: users"
    ),
    ep!(
        "PUT",
        "/v1/security/users/{userId}",
        "nexus:users:update",
        Static,
        "Update an existing user",
        "Security management: users"
    ),
    ep!(
        "DELETE",
        "/v1/security/users/{userId}",
        "nexus:users:delete",
        Static,
        "Delete a user",
        "Security management: users"
    ),
    ep!(
        "PUT",
        "/v1/security/users/{userId}/change-password",
        "nexus:userschangepw:create",
        Static,
        "Change a user's password",
        "Security management: users"
    ),
    ep!(
        "GET",
        "/v1/security/user-sources",
        "nexus:users:read",
        Static,
        "Retrieve a list of the available user sources",
        "Security management"
    ),
    // roles
    ep!(
        "GET",
        "/v1/security/roles",
        "nexus:roles:read",
        Static,
        "List roles",
        "Security management: roles"
    ),
    ep!(
        "POST",
        "/v1/security/roles",
        "nexus:roles:create",
        Static,
        "Create role",
        "Security management: roles"
    ),
    ep!(
        "GET",
        "/v1/security/roles/{id}",
        "nexus:roles:read",
        Static,
        "Get role",
        "Security management: roles"
    ),
    ep!(
        "PUT",
        "/v1/security/roles/{id}",
        "nexus:roles:update",
        Static,
        "Update role",
        "Security management: roles"
    ),
    ep!(
        "DELETE",
        "/v1/security/roles/{id}",
        "nexus:roles:delete",
        Static,
        "Delete role",
        "Security management: roles"
    ),
    // privileges
    ep!(
        "GET",
        "/v1/security/privileges",
        "nexus:privileges:read",
        Static,
        "Retrieve a list of privileges",
        "Security management: privileges"
    ),
    ep!(
        "GET",
        "/v1/security/privileges/{privilegeName}",
        "nexus:privileges:read",
        Static,
        "Retrieve a privilege by name",
        "Security management: privileges"
    ),
    ep!(
        "DELETE",
        "/v1/security/privileges/{privilegeName}",
        "nexus:privileges:delete",
        Static,
        "Delete a privilege by name",
        "Security management: privileges"
    ),
    ep!(
        "POST",
        "/v1/security/privileges/{type}",
        "nexus:privileges:create",
        Static,
        "Create a privilege",
        "Security management: privileges"
    ),
    ep!(
        "PUT",
        "/v1/security/privileges/{type}/{privilegeName}",
        "nexus:privileges:update",
        Static,
        "Update a privilege",
        "Security management: privileges"
    ),
    // content selectors
    ep!(
        "GET",
        "/v1/security/content-selectors",
        "nexus:selectors:read",
        Static,
        "List content selectors",
        "Security management: content selectors"
    ),
    ep!(
        "POST",
        "/v1/security/content-selectors",
        "nexus:selectors:create",
        Static,
        "Create a new content selector",
        "Security management: content selectors"
    ),
    ep!(
        "GET",
        "/v1/security/content-selectors/{name}",
        "nexus:selectors:read",
        Static,
        "Get a content selector by name",
        "Security management: content selectors"
    ),
    ep!(
        "PUT",
        "/v1/security/content-selectors/{name}",
        "nexus:selectors:update",
        Static,
        "Update a content selector",
        "Security management: content selectors"
    ),
    ep!(
        "DELETE",
        "/v1/security/content-selectors/{name}",
        "nexus:selectors:delete",
        Static,
        "Delete a content selector",
        "Security management: content selectors"
    ),
    // settings
    ep!(
        "GET",
        "/v1/security/anonymous",
        "nexus:settings:read",
        Static,
        "Get Anonymous Access settings",
        "Security management: anonymous access"
    ),
    ep!(
        "PUT",
        "/v1/security/anonymous",
        "nexus:settings:update",
        Static,
        "Update Anonymous Access settings",
        "Security management: anonymous access"
    ),
    ep!(
        "GET",
        "/v1/security/realms/active",
        "nexus:settings:read",
        Static,
        "List the active realm IDs in order",
        "Security management: realms"
    ),
    ep!(
        "PUT",
        "/v1/security/realms/active",
        "nexus:settings:update",
        Static,
        "Set the active security realms in the order they should be used",
        "Security management: realms"
    ),
    ep!(
        "GET",
        "/v1/security/realms/available",
        "nexus:settings:read",
        Static,
        "List the available realms",
        "Security management: realms"
    ),
    ep!(
        "GET",
        "/v1/security/ssrf-protection",
        "nexus:settings:read",
        Static,
        "Get SSRF protection settings",
        "Security management: SSRF protection"
    ),
    ep!(
        "PUT",
        "/v1/security/ssrf-protection",
        "nexus:settings:update",
        Static,
        "Update SSRF protection settings",
        "Security management: SSRF protection"
    ),
    // ldap
    ep!(
        "GET",
        "/v1/security/ldap",
        "nexus:ldap:read",
        Static,
        "List LDAP servers",
        "Security management: LDAP"
    ),
    ep!(
        "POST",
        "/v1/security/ldap",
        "nexus:ldap:create",
        Static,
        "Create LDAP server",
        "Security management: LDAP"
    ),
    ep!(
        "GET",
        "/v1/security/ldap/{name}",
        "nexus:ldap:read",
        Static,
        "Get LDAP server",
        "Security management: LDAP"
    ),
    ep!(
        "PUT",
        "/v1/security/ldap/{name}",
        "nexus:ldap:update",
        Static,
        "Update LDAP server",
        "Security management: LDAP"
    ),
    ep!(
        "DELETE",
        "/v1/security/ldap/{name}",
        "nexus:ldap:delete",
        Static,
        "Delete LDAP server",
        "Security management: LDAP"
    ),
    // trust store
    ep!(
        "GET",
        "/v1/security/ssl/truststore",
        "nexus:ssl-truststore:read",
        Static,
        "Retrieve all certificates added to the truststore",
        "Security certificates"
    ),
    ep!(
        "POST",
        "/v1/security/ssl/truststore",
        "nexus:ssl-truststore:create",
        Static,
        "Add a certificate to the truststore",
        "Security certificates"
    ),
    ep!(
        "DELETE",
        "/v1/security/ssl/truststore/{id}",
        "nexus:ssl-truststore:delete",
        Static,
        "Remove a certificate in the truststore",
        "Security certificates"
    ),
    ep!(
        "GET",
        "/v1/security/ssl",
        "nexus:ssl-truststore:read",
        Static,
        "Helper method to retrieve certificate details from a remote system",
        "Security certificates"
    ),
    // system
    ep!(
        "GET",
        "/v1/tasks",
        "nexus:tasks:read",
        Static,
        "List scheduled tasks",
        "Tasks"
    ),
    ep!(
        "GET",
        "/v1/tasks/{id}",
        "nexus:tasks:read",
        Static,
        "Get a single task by id",
        "Tasks"
    ),
    ep!(
        "POST",
        "/v1/tasks",
        "nexus:tasks:create",
        Static,
        "Create task",
        "Tasks"
    ),
    ep!(
        "PUT",
        "/v1/tasks/{id}",
        "nexus:tasks:update",
        Static,
        "Update an existing task",
        "Tasks"
    ),
    ep!(
        "DELETE",
        "/v1/tasks/{id}",
        "nexus:tasks:delete",
        Static,
        "Delete task by id",
        "Tasks"
    ),
    ep!(
        "POST",
        "/v1/tasks/{id}/run",
        "nexus:tasks:start",
        Static,
        "Run task",
        "Tasks"
    ),
    ep!(
        "POST",
        "/v1/tasks/{id}/stop",
        "nexus:tasks:stop",
        Static,
        "Stop task",
        "Tasks"
    ),
    ep!(
        "GET",
        "/v1/tasks/templates",
        "nexus:tasks:read",
        Static,
        "List task templates",
        "Tasks"
    ),
    ep!(
        "GET",
        "/v1/tasks/templates/{typeId}",
        "nexus:tasks:read",
        Static,
        "Get a task template by type",
        "Tasks"
    ),
    ep!(
        "GET",
        "/v1/script",
        "nexus:script:*:browse",
        Static,
        "List all stored scripts",
        "Script"
    ),
    ep!(
        "POST",
        "/v1/script",
        "nexus:script:*:add",
        Static,
        "Add a new script",
        "Script"
    ),
    ep!(
        "GET",
        "/v1/script/{name}",
        "nexus:script:*:read",
        Static,
        "Read stored script by name",
        "Script"
    ),
    ep!(
        "PUT",
        "/v1/script/{name}",
        "nexus:script:*:edit",
        Static,
        "Update stored script by name",
        "Script"
    ),
    ep!(
        "DELETE",
        "/v1/script/{name}",
        "nexus:script:*:delete",
        Static,
        "Delete stored script by name",
        "Script"
    ),
    ep!(
        "POST",
        "/v1/script/{name}/run",
        "nexus:script:*:run",
        Static,
        "Run stored script by name",
        "Script"
    ),
    ep!(
        "POST",
        "/v1/email/verify",
        "nexus:settings:update",
        Static,
        "Send a test email to the email address provided in the request body",
        "Email"
    ),
    ep!(
        "GET",
        "/v1/blobstores",
        "nexus:blobstores:read",
        Static,
        "List the blob stores",
        "Blob store"
    ),
    ep!(
        "GET",
        "/v1/email",
        "nexus:settings:read",
        Static,
        "Retrieve the current email configuration",
        "Email"
    ),
    ep!(
        "PUT",
        "/v1/email",
        "nexus:settings:update",
        Static,
        "Set the current email configuration",
        "Email"
    ),
    ep!(
        "DELETE",
        "/v1/email",
        "nexus:settings:delete",
        Static,
        "Disable and clear the email configuration",
        "Email"
    ),
    ep!(
        "GET",
        "/v1/http",
        "nexus:settings:read",
        Static,
        "Get HTTP system settings",
        "Manage HTTP system settings"
    ),
    ep!(
        "PUT",
        "/v1/http",
        "nexus:settings:update",
        Static,
        "Update HTTP system settings",
        "Manage HTTP system settings"
    ),
    ep!(
        "DELETE",
        "/v1/http",
        "nexus:settings:update",
        Static,
        "Reset HTTP system settings",
        "Manage HTTP system settings"
    ),
    // migration API (N3.10 / N5.8)
    ep!(
        "GET",
        "/v1/capabilities",
        "nexus:capabilities:read",
        Static,
        "List capabilities",
        "Capabilities"
    ),
    ep!(
        "POST",
        "/v1/capabilities",
        "nexus:capabilities:create",
        Static,
        "Create a capability",
        "Capabilities"
    ),
    ep!(
        "GET",
        "/v1/capabilities/types",
        "nexus:capabilities:read",
        Static,
        "List capability types",
        "Capabilities"
    ),
    ep!(
        "PUT",
        "/v1/capabilities/{id}",
        "nexus:capabilities:update",
        Static,
        "Update a capability",
        "Capabilities"
    ),
    ep!(
        "DELETE",
        "/v1/capabilities/{id}",
        "nexus:capabilities:delete",
        Static,
        "Delete a capability",
        "Capabilities"
    ),
    ep!(
        "GET",
        "/v1/configuration",
        "nexus:settings:read",
        Static,
        "Export the configuration for migration",
        "Migration"
    ),
    ep!(
        "POST",
        "/v1/configuration/cipher",
        "nexus:settings:update",
        Static,
        "Set the migration cipher password",
        "Migration"
    ),
    ep!(
        "DELETE",
        "/v1/configuration/cipher",
        "nexus:settings:update",
        Static,
        "Clear the migration cipher password",
        "Migration"
    ),
    ep!(
        "POST",
        "/v1/configuration/transfer-complete",
        "nexus:settings:update",
        Static,
        "Notify that a migration transfer completed",
        "Migration"
    ),
    ep!(
        "GET",
        "/v1/configuration/assets",
        "nexus:settings:read",
        Static,
        "List the assets of a repository for migration",
        "Migration"
    ),
    ep!(
        "POST",
        "/v1/configuration/assets/{repository}/import",
        "nexus:settings:update",
        Static,
        "Import an asset into a repository",
        "Migration"
    ),
    ep!(
        "GET",
        "/v1/plan",
        "nexus:blobstores:read",
        Static,
        "List data repair plans",
        "Blob Store Reconciliation"
    ),
    ep!(
        "GET",
        "/v1/plan/summary",
        "nexus:blobstores:read",
        Static,
        "Summarise data repair plans",
        "Blob Store Reconciliation"
    ),
    ep!(
        "GET",
        "/v1/plan/details",
        "nexus:blobstores:read",
        Static,
        "List data repair plan details",
        "Blob Store Reconciliation"
    ),
    ep!(
        "POST",
        "/v1/plan",
        "nexus:blobstores:create",
        Static,
        "Create data repair plans",
        "Blob Store Reconciliation"
    ),
    ep!(
        "PUT",
        "/v1/plan",
        "nexus:blobstores:update",
        Static,
        "Execute every data repair plan",
        "Blob Store Reconciliation"
    ),
    ep!(
        "DELETE",
        "/v1/plan",
        "nexus:blobstores:delete",
        Static,
        "Delete every planned data repair plan",
        "Blob Store Reconciliation"
    ),
    ep!(
        "GET",
        "/v1/plan/{id}",
        "nexus:blobstores:read",
        Static,
        "Get one data repair plan",
        "Blob Store Reconciliation"
    ),
    ep!(
        "PUT",
        "/v1/plan/{id}",
        "nexus:blobstores:update",
        Static,
        "Execute one data repair plan",
        "Blob Store Reconciliation"
    ),
    ep!(
        "DELETE",
        "/v1/plan/{id}",
        "nexus:blobstores:delete",
        Static,
        "Delete one data repair plan",
        "Blob Store Reconciliation"
    ),
    ep!(
        "POST",
        "/v1/recovery-mode",
        "nexus:*",
        Static,
        "Enables recovery mode and cancels conflicting tasks if running",
        "Recovery Mode"
    ),
    ep!(
        "DELETE",
        "/v1/recovery-mode",
        "nexus:*",
        Static,
        "Disables recovery mode",
        "Recovery Mode"
    ),
    ep!(
        "GET",
        "/beta/data-store",
        "nexus:datastores:read",
        Static,
        "Get the data store configuration",
        "Data Store"
    ),
    ep!(
        "PUT",
        "/beta/data-store",
        "nexus:datastores:update",
        Static,
        "Update the data store configuration",
        "Data Store"
    ),
    ep!(
        "PUT",
        "/v1/secrets/encryption/re-encrypt",
        "nexus:*",
        Static,
        "Re-encrypt secrets using the specified key",
        "Security management: secrets encryption"
    ),
    ep!(
        "GET",
        "/v1/iq",
        "nexus:settings:read",
        Static,
        "Get the IQ Server configuration",
        "Manage IQ Server configuration"
    ),
    ep!(
        "PUT",
        "/v1/iq",
        "nexus:settings:update",
        Static,
        "Update the IQ Server configuration",
        "Manage IQ Server configuration"
    ),
    ep!(
        "POST",
        "/v1/iq/enable",
        "nexus:settings:update",
        Static,
        "Enable the IQ Server connection",
        "Manage IQ Server configuration"
    ),
    ep!(
        "POST",
        "/v1/iq/disable",
        "nexus:settings:update",
        Static,
        "Disable the IQ Server connection",
        "Manage IQ Server configuration"
    ),
    ep!(
        "POST",
        "/v1/iq/verify-connection",
        "nexus:settings:read",
        Static,
        "Verify the configured IQ Server connection",
        "Manage IQ Server configuration"
    ),
    ep!(
        "POST",
        "/v1/iq/test-new-connection",
        "nexus:settings:read",
        Static,
        "Test an unsaved IQ Server connection",
        "Manage IQ Server configuration"
    ),
    ep!(
        "GET",
        "/v1/iq/capabilities",
        "nexus:settings:read",
        Static,
        "Get the IQ Server capabilities",
        "Manage IQ Server configuration"
    ),
    ep!(
        "POST",
        "/v1/iq/capabilities/test",
        "nexus:settings:read",
        Static,
        "Test the capabilities of an unsaved IQ Server connection",
        "Manage IQ Server configuration"
    ),
    ep!(
        "GET",
        "/v1/monthly-metrics",
        "nexus:*",
        Static,
        "Get the monthly usage metrics of the last 12 months",
        "Usage metrics"
    ),
    ep!(
        "GET",
        "/v1/usage-history",
        "nexus:metrics:read",
        Static,
        "Get the daily or monthly history of a usage metric",
        "Usage metrics"
    ),
    ep!(
        "GET",
        "/metrics/ping",
        "nexus:metrics:read",
        Handler,
        "Ping the metrics servlet",
        "Metrics"
    ),
    ep!(
        "GET",
        "/metrics/threads",
        "nexus:metrics:read",
        Handler,
        "Get a thread dump",
        "Metrics"
    ),
    ep!(
        "GET",
        "/metrics/data",
        "nexus:metrics:read",
        Handler,
        "Get the metrics registry",
        "Metrics"
    ),
    ep!(
        "GET",
        "/metrics/prometheus",
        "nexus:metrics:read",
        Handler,
        "Get the metrics in the Prometheus text format",
        "Metrics"
    ),
    ep!(
        "GET",
        "/v1/malicious-risk/enabledRegistries",
        "nexus:*",
        Static,
        "Get the upstream registries covered by the malicious-risk check",
        "Malicious risk"
    ),
    ep!(
        "POST",
        "/internal/ui/security/access-check",
        "nexus:settings:read",
        Static,
        "Check if a user or role has access to an API endpoint",
        "Security management: API access"
    ),
    ep!(
        "GET",
        "/internal/ui/api/permissions",
        "nexus:settings:read",
        Static,
        "List REST endpoints with permission metadata for the API documentation UI",
        "Internal UI: API permissions"
    ),
];

/// Whether `pattern` (with `{x}` segment placeholders) matches `path`.
pub fn pattern_matches(pattern: &str, path: &str) -> bool {
    let path = path.trim_end_matches('/');
    let mut ps = pattern.split('/');
    let mut xs = path.split('/');
    loop {
        match (ps.next(), xs.next()) {
            (None, None) => return true,
            (Some(p), Some(x)) => {
                let placeholder = p.starts_with('{') && p.ends_with('}');
                if placeholder && x.is_empty() || !placeholder && p != x {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// The table row for `method path`. A literal pattern wins over one with a
/// placeholder in the same position (`/privileges/wildcard` POST vs
/// `/privileges/{name}` DELETE are different methods; for the same method
/// the most literal segments win).
pub fn endpoint_for(method: &Method, path: &str) -> Option<&'static Endpoint> {
    // HEAD is authorized like GET.
    let method = if method == Method::HEAD {
        "GET"
    } else {
        method.as_str()
    };
    ENDPOINTS
        .iter()
        .filter(|e| e.method == method && pattern_matches(e.pattern, path))
        .max_by_key(|e| e.pattern.split('/').filter(|s| !s.starts_with('{')).count())
}

/// Every endpoint requiring `permission` (`relatedEndpoints`).
pub fn endpoints_requiring(permission: &str) -> impl Iterator<Item = &'static Endpoint> + '_ {
    ENDPOINTS
        .iter()
        .filter(move |e| e.permission == Some(permission))
}

// ------------------------------------------------------------- enforcement

/// The answer to a denied request: `401` with the challenge where the
/// caller may still log in (no principal; the anonymous user on content),
/// else `403`.
pub fn deny(principal: &NexusPrincipal, path: &str) -> Response {
    let scope = challenge_scope(path);
    match (principal, scope) {
        (NexusPrincipal::Unauthenticated, _)
        | (NexusPrincipal::Anonymous { .. }, ChallengeScope::Content) => {
            NexusError::unauthorized(scope).into_response()
        }
        (_, ChallengeScope::Content) => NexusError::empty(StatusCode::FORBIDDEN).into_response(),
        (_, _) => NexusError::siesta(StatusCode::FORBIDDEN).into_response(),
    }
}

/// The privilege engine as request state.
#[derive(Clone)]
pub struct Authz {
    pub catalog: Arc<dyn SecurityCatalog>,
}

impl Authz {
    pub fn native(db: StorePool) -> Self {
        Self {
            catalog: Arc::new(NativeCatalog { db }),
        }
    }

    /// The permissions of `principal` (empty when unauthenticated).
    /// A scoped or repository-restricted credential is held to its ceiling
    /// ([`TokenCeiling`]), whatever its owner's roles grant.
    pub async fn permissions_of(&self, principal: &NexusPrincipal) -> PermissionSet {
        let Some(s) = Subject::of(principal) else {
            return PermissionSet::default();
        };
        let set = effective_permissions(self.catalog.as_ref(), &s).await;
        match principal {
            NexusPrincipal::User(ext) => {
                let repos = match &ext.allowed_repo_ids {
                    crate::models::access_scope::AccessScope::Admin => None,
                    crate::models::access_scope::AccessScope::Restricted(ids) => {
                        Some(self.catalog.repository_keys(ids).await)
                    }
                };
                set.with_ceiling(TokenCeiling::of(ext, repos))
            }
            _ => set,
        }
    }

    /// `Ok` when `principal` holds `permission`, else the denial for `path`.
    pub async fn require(
        &self,
        principal: &NexusPrincipal,
        permission: &str,
        path: &str,
    ) -> Result<(), Response> {
        if self.permissions_of(principal).await.permits_str(permission) {
            Ok(())
        } else {
            Err(deny(principal, path))
        }
    }
}

/// Enforces the [`Gate::Static`] rows of [`ENDPOINTS`]; runs inside
/// [`super::auth::nexus_auth_middleware`] and stores [`Authz`] in the
/// request extensions for the handlers' per-object checks.
///
/// Fails closed for the routes the table does not know: a matched
/// `/service/rest` route with neither an [`ENDPOINTS`] row nor a
/// [`HANDLER_GATED`] declaration is served to holders of `nexus:*` only
/// (so an oracle-shaped `405` or handler answer stays for administrators),
/// and refused to everyone else. The `/service/rest` catch-all (the Siesta
/// `404`) is not a route.
pub async fn nexus_authz_middleware(
    State(authz): State<Authz>,
    mut request: Request,
    next: Next,
) -> Response {
    let principal = request
        .extensions()
        .get::<NexusPrincipal>()
        .cloned()
        .unwrap_or(NexusPrincipal::Unauthenticated);
    let path = request.uri().path().to_string();
    let method = request.method().clone();
    let matched = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|m| m.as_str().to_string());
    match endpoint_for(&method, &path) {
        Some(ep) => {
            if let (Gate::Static, Some(perm)) = (ep.gate, ep.permission) {
                if let Err(resp) = authz.require(&principal, perm, &path).await {
                    return resp;
                }
            }
        }
        None => {
            if let Some(route) = matched.filter(|r| needs_default_deny(r)) {
                if !authz
                    .permissions_of(&principal)
                    .await
                    .permits_str("nexus:*")
                {
                    tracing::warn!(
                        target: "security",
                        route,
                        %method,
                        "nexus authz: route without a permission row refused"
                    );
                    return match principal {
                        NexusPrincipal::User(_) => deny(&principal, &path),
                        _ => super::auth::unauthorized(&path),
                    };
                }
            }
        }
    }
    request.extensions_mut().insert(authz);
    next.run(request).await
}

/// `/service/rest` routes that are not in [`ENDPOINTS`] because their
/// handlers decide per object (a repository, a blob store, a policy) or
/// authenticate the caller themselves. Every entry must check in its handler;
/// a route in neither list is refused to non-administrators.
pub const HANDLER_GATED: &[&str] = &[
    // the Swagger document is public
    "/service/rest/swagger.json",
    "/service/rest/swagger.yaml",
    // NuGet login: authenticates the body's credentials itself
    "/service/rest/wonderland/authenticate",
    // `nexus:apikey:*`, checked in the handler
    "/service/rest/internal/nuget-api-key",
    // `nexus:blobstores:*`, checked in the handlers
    "/service/rest/v1/blobstores/*",
    // per repository (`nexus:repository-admin|view:<format>:<repo>:*`)
    "/service/rest/v1/repositories/*",
    // the HTML browse pages: per repository browse right
    "/service/rest/repository/browse*",
    // per asset/component repository, and listings filtered by view rights
    "/service/rest/v1/assets/*",
    "/service/rest/v1/components/*",
    "/service/rest/v1/search/*",
    "/service/rest/v1/formats/*",
    // `nexus:*` routing-rules / cleanup-policies privileges in the handlers
    "/service/rest/v1/routing-rules*",
    "/service/rest/v1/cleanup/run*",
    "/service/rest/internal/cleanup-policies*",
];

/// Whether `route` (an axum route pattern) falls under the default deny.
/// The beta and legacy forwarders re-enter the router with the outer
/// `MatchedPath` still set, which axum prefixes to the inner one: the route
/// is the part from the last `/service/rest` on.
fn needs_default_deny(route: &str) -> bool {
    let Some(at) = route.rfind(super::REST_PREFIX) else {
        return false;
    };
    let route = &route[at..];
    let rest = &route[super::REST_PREFIX.len()..];
    // the catch-all: an unknown path, answered with the Siesta 404
    if rest.is_empty() || rest == "/" || rest == "/{*rest}" {
        return false;
    }
    !HANDLER_GATED.iter().any(|g| match g.strip_suffix('*') {
        Some(prefix) => route.starts_with(prefix),
        None => route == *g,
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use axum::http::header;
    use std::collections::HashMap;

    fn p(s: &str) -> Permission {
        Permission::parse(s).unwrap()
    }

    #[test]
    fn wildcard_permission_semantics() {
        let cases = [
            ("nexus:*", "nexus:users:read", true),
            ("nexus", "nexus:users:read", true),
            ("nexus:users:read", "nexus:users:read", true),
            ("nexus:users:read", "nexus:users:create", false),
            ("nexus:users:read,create", "nexus:users:create", true),
            ("nexus:users:read", "nexus:users:read,create", false),
            ("nexus:users:*", "nexus:users", true),
            ("nexus:users:read", "nexus:users", false),
            ("NEXUS:Users:READ", "nexus:users:read", true),
            (
                "nexus:repository-view:*:*:read",
                "nexus:repository-view:raw:r:read",
                true,
            ),
            (
                "nexus:repository-view:raw:r:read",
                "nexus:repository-view:raw:other:read",
                false,
            ),
            (
                "nexus:repository-view:raw:r:*",
                "nexus:repository-view:raw:r:edit",
                true,
            ),
            (
                "nexus:repository-admin:raw:r:read",
                "nexus:repository-view:raw:r:read",
                false,
            ),
        ];
        for (held, wanted, ok) in cases {
            assert_eq!(p(held).implies(&p(wanted)), ok, "{held} => {wanted}");
        }
        assert!(Permission::parse("").is_none());
        assert!(Permission::parse("nexus::read").is_none());
        assert_eq!(p("a:b,c:d").to_string(), "a:b,c:d");
    }

    #[test]
    fn privilege_types_expand_to_their_permission() {
        let app = Privilege::Application {
            domain: "users".into(),
            actions: vec![crud_action("READ")],
        };
        assert_eq!(app.permission_string(), "nexus:users:read");
        assert_eq!(crud_action("ADD"), "create");
        assert_eq!(crud_action("EDIT"), "update");
        assert_eq!(crud_action("ALL"), "*");
        assert_eq!(bread_action("ALL"), "*");
        assert_eq!(bread_action("BROWSE"), "browse");
        let view = Privilege::Repository {
            domain: RepositoryDomain::View,
            format: "raw".into(),
            repository: "r".into(),
            actions: vec!["read".into(), "edit".into()],
        };
        assert_eq!(
            view.permission_string(),
            "nexus:repository-view:raw:r:read,edit"
        );
        let sel = Privilege::ContentSelector {
            selector: "s".into(),
            format: "raw".into(),
            repository: "r".into(),
            actions: vec!["read".into()],
        };
        assert_eq!(
            sel.permission_string(),
            "nexus:repository-content-selector:s:*:r:read"
        );
        let script = Privilege::Script {
            name: "x".into(),
            actions: vec!["run".into()],
        };
        assert_eq!(script.permission_string(), "nexus:script:x:run");
        // no actions grants nothing
        let none = Privilege::Application {
            domain: "users".into(),
            actions: vec![],
        };
        assert!(!p(&none.permission_string()).implies(&p("nexus:users:read")));
    }

    #[test]
    fn generated_privilege_names_parse_with_dashed_repositories() {
        assert_eq!(
            builtin_privilege("nx-repository-view-raw-my-repo-read")
                .unwrap()
                .permission_string(),
            "nexus:repository-view:raw:my-repo:read"
        );
        assert_eq!(
            builtin_privilege("nx-repository-view-*-*-browse")
                .unwrap()
                .permission_string(),
            "nexus:repository-view:*:*:browse"
        );
        assert_eq!(
            builtin_privilege("nx-repository-admin-maven2-m-*")
                .unwrap()
                .permission_string(),
            "nexus:repository-admin:maven2:m:*"
        );
        // admin has no `add`
        assert!(builtin_privilege("nx-repository-admin-raw-r-add").is_none());
        assert!(builtin_privilege("nx-repository-view-raw-r-run").is_none());
        assert!(builtin_privilege("nx-repository-view-raw").is_none());
        assert_eq!(
            generated_name(RepositoryDomain::View, "raw", "a-b", "edit"),
            "nx-repository-view-raw-a-b-edit"
        );
    }

    #[test]
    fn application_builtins_and_unknowns() {
        let perm = |n: &str| builtin_privilege(n).map(|p| p.permission_string());
        assert_eq!(perm("nx-all").as_deref(), Some("nexus:*"));
        assert_eq!(perm("nx-users-read").as_deref(), Some("nexus:users:read"));
        assert_eq!(perm("nx-users-all").as_deref(), Some("nexus:users:*"));
        assert_eq!(
            perm("nx-ssl-truststore-create").as_deref(),
            Some("nexus:ssl-truststore:create")
        );
        assert_eq!(
            perm("nx-userschangepw").as_deref(),
            Some("nexus:userschangepw:create,read")
        );
        assert_eq!(
            perm("nx-script-*-browse").as_deref(),
            Some("nexus:script:*:browse")
        );
        assert_eq!(perm("nx-unknown-read"), None);
        assert_eq!(perm("my-privilege"), None);
    }

    /// An in-memory catalog: user → roles, role → def, custom privileges.
    #[derive(Default)]
    struct Mem {
        users: HashMap<String, Vec<String>>,
        roles: HashMap<String, RoleDef>,
        privs: HashMap<String, Privilege>,
    }

    #[async_trait]
    impl SecurityCatalog for Mem {
        async fn subject_roles(&self, s: &Subject) -> Vec<String> {
            match s {
                Subject::UserId(u) => self.users.get(u).cloned().unwrap_or_default(),
                Subject::Native { is_admin, .. } => {
                    if *is_admin {
                        vec![NX_ADMIN.into()]
                    } else {
                        vec![]
                    }
                }
            }
        }
        async fn role(&self, id: &str) -> Option<RoleDef> {
            self.roles.get(id).cloned().or_else(|| builtin_role(id))
        }
        async fn privilege(&self, name: &str) -> Option<Privilege> {
            self.privs
                .get(name)
                .cloned()
                .or_else(|| builtin_privilege(name))
        }
    }

    fn role(privs: &[&str], roles: &[&str]) -> RoleDef {
        RoleDef {
            privileges: privs.iter().map(|s| s.to_string()).collect(),
            roles: roles.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn token_of_admin(scopes: Option<&[&str]>, repos: AccessScopeT) -> NexusPrincipal {
        NexusPrincipal::User(AuthExtension {
            user_id: uuid::Uuid::nil(),
            username: "admin".into(),
            is_admin: true,
            is_api_token: true,
            scopes: scopes.map(|s| s.iter().map(|x| x.to_string()).collect()),
            allowed_repo_ids: repos,
            ..Default::default()
        })
    }

    type AccessScopeT = crate::models::access_scope::AccessScope;

    struct Keys(Mem);

    #[async_trait]
    impl SecurityCatalog for Keys {
        async fn subject_roles(&self, s: &Subject) -> Vec<String> {
            self.0.subject_roles(s).await
        }
        async fn role(&self, id: &str) -> Option<RoleDef> {
            self.0.role(id).await
        }
        async fn privilege(&self, name: &str) -> Option<Privilege> {
            self.0.privilege(name).await
        }
        async fn repository_keys(&self, ids: &[uuid::Uuid]) -> Vec<String> {
            ids.iter()
                .filter(|id| **id == uuid::Uuid::from_u128(1))
                .map(|_| "Allowed".to_string())
                .collect()
        }
    }

    /// C1: a read-scoped token of an admin reads, but administers nothing.
    #[tokio::test]
    async fn scoped_token_is_held_to_its_scopes() {
        let authz = Authz {
            catalog: Arc::new(Keys(Mem::default())),
        };
        let read = token_of_admin(Some(&["read:artifacts"]), AccessScopeT::Admin);
        let perms = authz.permissions_of(&read).await;
        assert!(perms.permits_str("nexus:repository-view:raw:r:read"));
        assert!(perms.permits_str("nexus:repository-view:raw:r:browse"));
        assert!(!perms.permits_str("nexus:repository-view:raw:r:add"));
        assert!(!perms.permits_str("nexus:repository-view:raw:r:delete"));
        assert!(!perms.permits_str("nexus:users:create"));
        assert!(!perms.permits_str("nexus:users:read"));
        assert!(!perms.permits_str("nexus:settings:update"));
        assert!(!perms.permits_str("nexus:ssrf-protection:update"));
        assert!(!perms.permits_str("nexus:repository-admin:raw:r:delete"));
        assert!(authz
            .require(
                &read,
                "nexus:users:create",
                "/service/rest/v1/security/users"
            )
            .await
            .is_err());

        let admin = token_of_admin(Some(&["admin"]), AccessScopeT::Admin);
        assert!(authz
            .permissions_of(&admin)
            .await
            .permits_str("nexus:users:create"));
        let interactive = token_of_admin(None, AccessScopeT::Admin);
        assert!(authz
            .permissions_of(&interactive)
            .await
            .permits_str("nexus:users:create"));
    }

    /// C1: a repository-restricted token reaches only its repositories.
    #[tokio::test]
    async fn repository_restricted_token_is_held_to_its_repositories() {
        let authz = Authz {
            catalog: Arc::new(Keys(Mem::default())),
        };
        let restricted = token_of_admin(
            None,
            AccessScopeT::Restricted(vec![uuid::Uuid::from_u128(1), uuid::Uuid::from_u128(2)]),
        );
        let perms = authz.permissions_of(&restricted).await;
        assert!(perms.permits_str("nexus:repository-view:raw:allowed:read"));
        assert!(perms.permits_str("nexus:repository-view:raw:allowed:add"));
        assert!(!perms.permits_str("nexus:repository-view:raw:other:read"));
        assert!(!perms.permits_str("nexus:repository-view:*:*:read"));
        assert!(!perms.permits_str("nexus:users:read"));
        assert!(!perms.permits_str("nexus:blobstores:create"));
        assert!(perms.permits_str("nexus:search:read"));
        // Nothing at all for an empty allowlist.
        let none = token_of_admin(None, AccessScopeT::Restricted(vec![]));
        assert!(!authz
            .permissions_of(&none)
            .await
            .permits_str("nexus:repository-view:raw:allowed:read"));
    }

    /// M8: a REST route without a permission row is default-denied unless it
    /// is declared handler-gated; the catch-all and other spaces are not.
    #[test]
    fn unlisted_rest_routes_are_default_denied() {
        assert!(needs_default_deny(
            "/service/rest/v1/azureblobstore/test-connection"
        ));
        assert!(needs_default_deny(
            "/service/rest/v1/evaluation/repositories"
        ));
        assert!(needs_default_deny(
            "/service/rest/v1/malicious-risk/risk-on-disk"
        ));
        assert!(!needs_default_deny("/service/rest/{*rest}"));
        assert!(!needs_default_deny("/service/rest"));
        assert!(!needs_default_deny("/repository/{*rest}"));
        assert!(!needs_default_deny("/service/rest/v1/routing-rules/{name}"));
        assert!(!needs_default_deny(
            "/service/rest/v1/blobstores/file/{name}"
        ));
        assert!(!needs_default_deny("/service/rest/swagger.json"));
        assert!(!needs_default_deny(
            "/service/rest/repository/browse/{*rest}"
        ));
        assert!(needs_default_deny("/service/rest/swagger.jsonx"));
        // re-entered from a beta alias
        assert!(!needs_default_deny(
            "/service/rest/beta/{*rest}/service/rest/v1/routing-rules/{name}"
        ));
        assert!(needs_default_deny(
            "/service/rest/beta/{*rest}/service/rest/v1/azureblobstore/test-connection"
        ));
    }

    #[tokio::test]
    async fn nested_roles_expand_and_cycles_terminate() {
        let mut m = Mem::default();
        m.users.insert("u".into(), vec!["parent".into()]);
        m.roles.insert("parent".into(), role(&[], &["child"]));
        m.roles
            .insert("child".into(), role(&["custom"], &["parent", "grandchild"]));
        m.roles
            .insert("grandchild".into(), role(&["nx-users-read"], &[]));
        m.privs.insert(
            "custom".into(),
            Privilege::Wildcard {
                pattern: "nexus:repository-view:raw:r:read".into(),
            },
        );
        let s = Subject::UserId("u".into());
        assert_eq!(
            effective_roles(&m, &s).await,
            ["parent", "child", "grandchild"]
        );
        let perms = effective_permissions(&m, &s).await;
        assert!(perms.permits_str("nexus:users:read"));
        assert!(perms.permits_str("nexus:repository-view:raw:r:read"));
        assert!(!perms.permits_str("nexus:roles:read"));
        assert!(!perms.permits_str("nexus:users:create"));

        // revoking the child role revokes on the next evaluation
        m.roles.insert("parent".into(), role(&[], &[]));
        let perms = effective_permissions(&m, &s).await;
        assert!(perms.is_empty());
    }

    #[tokio::test]
    async fn anonymous_role_and_admin() {
        let mut m = Mem::default();
        m.users
            .insert("anonymous".into(), vec![NX_ANONYMOUS.into()]);
        let anon = effective_permissions(&m, &Subject::UserId("anonymous".into())).await;
        assert!(anon.permits_str("nexus:repository-view:raw:r:read"));
        assert!(anon.permits_str("nexus:search:read"));
        assert!(!anon.permits_str("nexus:repository-view:raw:r:edit"));
        assert!(!anon.permits_str("nexus:users:read"));
        assert!(!anon.permits_str("nexus:settings:read"));
        let admin = effective_permissions(
            &m,
            &Subject::Native {
                user_id: uuid::Uuid::nil(),
                is_admin: true,
            },
        )
        .await;
        assert!(admin.permits_str("nexus:users:delete"));
        assert!(admin.permits_str("nexus:repository-view:raw:r:edit"));
        // unknown privileges grant nothing
        m.roles.insert("r".into(), role(&["does-not-exist"], &[]));
        m.users
            .insert("x".into(), vec!["r".into(), "unknown-role".into()]);
        assert!(effective_permissions(&m, &Subject::UserId("x".into()))
            .await
            .is_empty());
    }

    #[test]
    fn endpoint_table_lookup() {
        let get = |path| endpoint_for(&Method::GET, path).and_then(|e| e.permission);
        assert_eq!(
            get("/service/rest/v1/security/users"),
            Some("nexus:users:read")
        );
        assert_eq!(
            get("/service/rest/v1/security/users/"),
            Some("nexus:users:read")
        );
        assert_eq!(
            get("/service/rest/v1/security/roles/x"),
            Some("nexus:roles:read")
        );
        assert_eq!(get("/service/rest/v1/tasks"), Some("nexus:tasks:read"));
        assert_eq!(get("/service/rest/v1/nope"), None);
        assert_eq!(
            endpoint_for(&Method::HEAD, "/service/rest/v1/security/realms/active")
                .and_then(|e| e.permission),
            Some("nexus:settings:read")
        );
        let status = endpoint_for(&Method::GET, "/service/rest/v1/status").unwrap();
        assert_eq!((status.gate, status.permission), (Gate::Open, None));
        // the more literal pattern wins
        let e = endpoint_for(
            &Method::PUT,
            "/service/rest/v1/security/users/u/change-password",
        )
        .unwrap();
        assert_eq!(e.permission, Some("nexus:userschangepw:create"));
        assert!(endpoint_for(
            &Method::POST,
            "/service/rest/v1/security/privileges/wildcard"
        )
        .is_some_and(|e| e.permission == Some("nexus:privileges:create")));
        assert!(!pattern_matches("/a/{x}", "/a/"));
        assert!(!pattern_matches("/a/{x}", "/a/b/c"));
        assert!(endpoints_requiring("nexus:users:read").count() >= 2);
    }

    #[test]
    fn endpoint_table_is_well_formed() {
        let mut seen = HashSet::new();
        for e in ENDPOINTS {
            assert!(seen.insert((e.method, e.pattern)), "duplicate {e:?}");
            assert!(e.pattern.starts_with("/service/rest/"), "{e:?}");
            assert_eq!(e.permission.is_none(), e.gate == Gate::Open, "{e:?}");
            if let Some(perm) = e.permission {
                assert!(Permission::parse(perm).is_some(), "{e:?}");
            }
            assert!(!e.description.is_empty() && !e.tag.is_empty());
        }
        // every endpoint the auth middleware serves without credentials is open
        for e in ENDPOINTS.iter().filter(|e| e.gate == Gate::Open) {
            assert!(super::super::auth::is_unauthenticated_endpoint(
                &Method::GET,
                e.pattern
            ));
        }
    }

    #[test]
    fn denial_shapes() {
        let user = NexusPrincipal::User(AuthExtension::default());
        let anon = NexusPrincipal::Anonymous {
            user_id: "anonymous".into(),
        };
        let rest = "/service/rest/v1/security/users";
        let content = "/repository/r/a.txt";
        assert_eq!(deny(&user, rest).status(), StatusCode::FORBIDDEN);
        assert_eq!(deny(&user, content).status(), StatusCode::FORBIDDEN);
        assert_eq!(deny(&anon, rest).status(), StatusCode::FORBIDDEN);
        let r = deny(&anon, content);
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert!(r.headers()[header::WWW_AUTHENTICATE]
            .to_str()
            .unwrap()
            .starts_with("BASIC realm="));
        let r = deny(&NexusPrincipal::Unauthenticated, rest);
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert!(r.headers()[header::WWW_AUTHENTICATE]
            .to_str()
            .unwrap()
            .starts_with("Basic realm="));
    }

    #[tokio::test]
    async fn middleware_enforces_static_rows_only() {
        use axum::body::Body;
        use axum::{routing::any, Router};
        use tower::ServiceExt;

        let mut m = Mem::default();
        m.users.insert("ro".into(), vec!["users-ro".into()]);
        m.roles
            .insert("users-ro".into(), role(&["nx-users-read"], &[]));
        let authz = Authz {
            catalog: Arc::new(m),
        };
        let app = Router::new()
            .route("/{*rest}", any(|| async { StatusCode::OK }))
            .layer(axum::middleware::from_fn_with_state(
                authz,
                nexus_authz_middleware,
            ));
        let call = |method: &str, path: &str, who: NexusPrincipal| {
            let mut req = axum::http::Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap();
            req.extensions_mut().insert(who);
            app.clone().oneshot(req)
        };
        let ro = || NexusPrincipal::Anonymous {
            user_id: "ro".into(),
        };
        let s = |r: Response| r.status();
        assert_eq!(
            s(call("GET", "/service/rest/v1/security/users", ro())
                .await
                .unwrap()),
            StatusCode::OK
        );
        assert_eq!(
            s(call("POST", "/service/rest/v1/security/users", ro())
                .await
                .unwrap()),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            s(call("GET", "/service/rest/v1/security/roles", ro())
                .await
                .unwrap()),
            StatusCode::FORBIDDEN
        );
        // handler-gated and unknown paths pass through
        assert_eq!(
            s(call("GET", "/service/rest/v1/repositories", ro())
                .await
                .unwrap()),
            StatusCode::OK
        );
        assert_eq!(
            s(call("GET", "/service/rest/v1/whatever", ro())
                .await
                .unwrap()),
            StatusCode::OK
        );
        assert_eq!(
            s(call(
                "GET",
                "/service/rest/v1/status",
                NexusPrincipal::Unauthenticated
            )
            .await
            .unwrap()),
            StatusCode::OK
        );
    }
}
