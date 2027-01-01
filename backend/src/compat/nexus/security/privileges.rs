//! `/v1/security/privileges` (REQ-NEXUS-SECURITY-013..020, 048..050).
//!
//! Three kinds of privilege share one name space:
//!
//! - **built-in** (`nx-all`, `nx-userschangepw`, `nx-<domain>-<action>`,
//!   `nx-script-*-<action>`, `nx-repository-{view,admin}-*-*-<action>` and the
//!   per-format `nx-repository-{view,admin}-<fmt>-*-<action>`): computed from
//!   the name ([`authz::builtin_privilege`]), read-only;
//! - **generated** (`nx-repository-{view,admin}-<fmt>-<repo>-<action>`):
//!   computed from the repositories, so they appear and disappear with the
//!   repository whatever API created or deleted it, read-only;
//! - **stored**: created through this API, rows of `nexus_privileges`
//!   (migration 642) with the type fields as the REST API spells them.
//!
//! [`ApiPrivilege`] is the REST view (upper-case actions as given); its
//! [`ApiPrivilege::to_authz`] is the permission the privilege engine checks
//! (REQ-048..050).

use std::collections::BTreeMap;

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, put},
    Router,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::SharedState;
use crate::compat::nexus::authz::{
    self, bread_action, builtin_privilege, crud_action, Privilege, RepositoryDomain, ADMIN_ACTIONS,
    NX_ALL, VIEW_ACTIONS,
};
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{self, NexusJson, Violations};
use crate::compat::nexus::repos::formats;
use crate::models::repository::{RepositoryFormat, DELETING_PREFIX};

pub const PRIVILEGES: &str = "/service/rest/v1/security/privileges";
/// `GET`/`DELETE` by privilege name, `POST` by type: one route, since the
/// router refuses two parameter names in the same position.
pub const PRIVILEGE: &str = "/service/rest/v1/security/privileges/{name}";
pub const TYPED: &str = "/service/rest/v1/security/privileges/{name}/{privilege}";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(PRIVILEGES, get(list_privileges))
        .route(
            PRIVILEGE,
            get(get_privilege)
                .delete(delete_privilege)
                .post(create_privilege),
        )
        .route(TYPED, put(update_privilege))
}

// -------------------------------------------------------------------- model

crate::nexus_enum! {
    /// `PrivilegeAction`, the REST action enum.
    pub enum Action: "org.sonatype.nexus.security.privilege.rest.PrivilegeAction" {
        Read = "READ",
        Browse = "BROWSE",
        Add = "ADD",
        Edit = "EDIT",
        Delete = "DELETE",
        Run = "RUN",
        Associate = "ASSOCIATE",
        Disassociate = "DISASSOCIATE",
        Start = "START",
        Stop = "STOP",
        All = "ALL",
    }
}

/// The privilege types, as named in the REST paths and the `type` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Application,
    Wildcard,
    RepositoryView,
    RepositoryAdmin,
    ContentSelector,
    Script,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "application" => Self::Application,
            "wildcard" => Self::Wildcard,
            "repository-view" => Self::RepositoryView,
            "repository-admin" => Self::RepositoryAdmin,
            "repository-content-selector" => Self::ContentSelector,
            "script" => Self::Script,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Application => "application",
            Self::Wildcard => "wildcard",
            Self::RepositoryView => "repository-view",
            Self::RepositoryAdmin => "repository-admin",
            Self::ContentSelector => "repository-content-selector",
            Self::Script => "script",
        }
    }

    /// Whether a privilege of this type may carry `action`
    /// (`PrivilegeAction.getCrudActions` / `getBreadActions` /
    /// `getBreadRunActions`).
    pub fn allows(self, action: Action) -> bool {
        use Action as A;
        match self {
            Self::Wildcard => true,
            Self::Application => !matches!(action, A::Browse | A::Run),
            Self::RepositoryView | Self::RepositoryAdmin | Self::ContentSelector => matches!(
                action,
                A::Browse | A::Read | A::Edit | A::Add | A::Delete | A::All
            ),
            Self::Script => matches!(
                action,
                A::Browse | A::Read | A::Edit | A::Add | A::Delete | A::Run | A::All
            ),
        }
    }
}

/// The REST view of a privilege: `type`, `name`, `description`, `readOnly`
/// and exactly the fields of its type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ApiPrivilege {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub description: String,
    pub read_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_selector: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<String>>,
}

fn s(v: &Option<String>) -> String {
    v.clone().unwrap_or_default()
}

impl ApiPrivilege {
    fn kind(&self) -> Option<Kind> {
        Kind::parse(&self.kind)
    }

    fn actions(&self) -> Vec<String> {
        self.actions.clone().unwrap_or_default()
    }

    /// The permission this privilege grants (REQ-048..050): application
    /// actions in the CRUD vocabulary (`ADD` → `create`, `EDIT` →
    /// `update`), repository/selector/script actions lower-cased, `ALL` →
    /// `*`, in the order given.
    pub fn to_authz(&self) -> Option<Privilege> {
        let bread = || self.actions().iter().map(|a| bread_action(a)).collect();
        Some(match self.kind()? {
            Kind::Application => Privilege::Application {
                domain: s(&self.domain),
                actions: self.actions().iter().map(|a| crud_action(a)).collect(),
            },
            Kind::Wildcard => Privilege::Wildcard {
                pattern: s(&self.pattern),
            },
            Kind::RepositoryView | Kind::RepositoryAdmin => Privilege::Repository {
                domain: if self.kind()? == Kind::RepositoryView {
                    RepositoryDomain::View
                } else {
                    RepositoryDomain::Admin
                },
                format: s(&self.format),
                repository: s(&self.repository),
                actions: bread(),
            },
            Kind::ContentSelector => Privilege::ContentSelector {
                selector: s(&self.content_selector),
                format: s(&self.format),
                repository: s(&self.repository),
                actions: bread(),
            },
            Kind::Script => Privilege::Script {
                name: s(&self.script_name),
                actions: bread(),
            },
        })
    }

    /// The permission string ([`Self::to_authz`]).
    pub fn permission(&self) -> String {
        self.to_authz()
            .map(|p| p.permission_string())
            .unwrap_or_default()
    }

    /// The privilege's `properties` as the security diagnostic shows them
    /// (REQ-048..050), in Nexus's key order: the verbs comma-joined.
    pub fn properties(&self) -> Vec<(&'static str, String)> {
        let verbs = |p: &Privilege| match p {
            Privilege::Application { actions, .. }
            | Privilege::Repository { actions, .. }
            | Privilege::ContentSelector { actions, .. }
            | Privilege::Script { actions, .. } => actions.join(","),
            Privilege::Wildcard { .. } => String::new(),
        };
        let Some(p) = self.to_authz() else {
            return Vec::new();
        };
        match self.kind() {
            Some(Kind::Application) => vec![("actions", verbs(&p)), ("domain", s(&self.domain))],
            Some(Kind::Wildcard) => vec![("pattern", s(&self.pattern))],
            Some(Kind::RepositoryView | Kind::RepositoryAdmin) => vec![
                ("format", s(&self.format)),
                ("repository", s(&self.repository)),
                ("actions", verbs(&p)),
            ],
            Some(Kind::ContentSelector) => vec![
                ("format", s(&self.format)),
                ("contentSelector", s(&self.content_selector)),
                ("repository", s(&self.repository)),
                ("actions", verbs(&p)),
            ],
            Some(Kind::Script) => vec![("name", s(&self.script_name)), ("actions", verbs(&p))],
            None => Vec::new(),
        }
    }
}

/// The REST action of a permission verb (`create` → `ADD`, `*` → `ALL`).
fn rest_action(verb: &str) -> String {
    match verb {
        "*" => "ALL".into(),
        "create" => "ADD".into(),
        "update" => "EDIT".into(),
        other => other.to_ascii_uppercase(),
    }
}

/// The REST view of a built-in or generated privilege (no repository check).
pub fn builtin(name: &str) -> Option<ApiPrivilege> {
    let p = builtin_privilege(name)?;
    let rest = |actions: &[String]| Some(actions.iter().map(|a| rest_action(a)).collect());
    let mut out = ApiPrivilege {
        name: name.into(),
        read_only: true,
        ..Default::default()
    };
    match p {
        Privilege::Wildcard { pattern } => {
            out.kind = Kind::Wildcard.as_str().into();
            out.description = if name == NX_ALL {
                "All permissions".into()
            } else {
                String::new()
            };
            out.pattern = Some(pattern);
        }
        Privilege::Application { domain, actions } => {
            out.kind = Kind::Application.as_str().into();
            out.description = format!("{} permission for {domain}", verb_label(&actions));
            out.domain = Some(domain);
            out.actions = rest(&actions);
        }
        Privilege::Repository {
            domain,
            format,
            repository,
            actions,
        } => {
            out.kind = match domain {
                RepositoryDomain::View => Kind::RepositoryView,
                RepositoryDomain::Admin => Kind::RepositoryAdmin,
            }
            .as_str()
            .into();
            let what = if domain == RepositoryDomain::View {
                "Repository View"
            } else {
                "Repository Admin"
            };
            out.description = format!(
                "{} permission for {} {what}",
                verb_label(&actions),
                repo_label(&format, &repository)
            );
            out.format = Some(format);
            out.repository = Some(repository);
            out.actions = rest(&actions);
        }
        Privilege::Script {
            name: script,
            actions,
        } => {
            out.kind = Kind::Script.as_str().into();
            // Every script privilege but `*` includes reading the script.
            let mut actions: Vec<String> = actions.iter().map(|a| rest_action(a)).collect();
            if !actions.iter().any(|a| a == "ALL" || a == "READ") {
                actions.push("READ".into());
            }
            out.description = format!(
                "{} permission for Script {script}",
                actions.first().map(String::as_str).unwrap_or("All")
            );
            out.script_name = Some(script);
            out.actions = Some(actions);
        }
        Privilege::ContentSelector { .. } => return None,
    }
    Some(out)
}

fn verb_label(actions: &[String]) -> String {
    match actions.first().map(String::as_str) {
        None | Some("*") => "All".into(),
        Some(v) => {
            let mut c = v.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        }
    }
}

fn repo_label(format: &str, repository: &str) -> String {
    match (format, repository) {
        ("*", "*") => "all".into(),
        (f, "*") => format!("all '{f}'-format"),
        (_, r) => r.into(),
    }
}

/// Names of the built-ins that do not depend on a repository.
fn builtin_names() -> Vec<String> {
    let mut names = vec![NX_ALL.to_string(), "nx-userschangepw".to_string()];
    for domain in authz::BUILTIN_APP_DOMAINS {
        for action in ["all", "create", "read", "update", "delete"] {
            names.push(format!("nx-{domain}-{action}"));
        }
    }
    for action in ["*", "add", "browse", "delete", "edit", "read", "run"] {
        names.push(format!("nx-script-*-{action}"));
    }
    let mut fmts = vec!["*"];
    fmts.extend(formats::FORMATS.iter().map(|f| f.name));
    for fmt in fmts {
        for a in VIEW_ACTIONS {
            names.push(authz::generated_name(RepositoryDomain::View, fmt, "*", a));
        }
        for a in ADMIN_ACTIONS {
            names.push(authz::generated_name(RepositoryDomain::Admin, fmt, "*", a));
        }
    }
    names
}

/// Names of the privileges generated for one repository.
pub fn generated_names(format: &str, repo: &str) -> Vec<String> {
    VIEW_ACTIONS
        .iter()
        .map(|a| authz::generated_name(RepositoryDomain::View, format, repo, a))
        .chain(
            ADMIN_ACTIONS
                .iter()
                .map(|a| authz::generated_name(RepositoryDomain::Admin, format, repo, a)),
        )
        .collect()
}

// ------------------------------------------------------------------ storage

fn db_err(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

#[derive(arsenal_store::FromRow)]
struct Row {
    name: String,
    #[store(rename = "type")]
    kind: String,
    description: String,
    read_only: bool,
    attrs: Value,
}

impl Row {
    fn into_api(self) -> ApiPrivilege {
        let mut p: ApiPrivilege = serde_json::from_value(self.attrs).unwrap_or_default();
        p.kind = self.kind;
        p.name = self.name;
        p.description = self.description;
        p.read_only = self.read_only;
        p
    }
}

/// The type fields of `p` as stored in `attrs`.
fn attrs(p: &ApiPrivilege) -> Value {
    let mut v = serde_json::to_value(p).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        for k in ["type", "name", "description", "readOnly"] {
            o.remove(k);
        }
    }
    v
}

const ROW_SELECT: &str = "SELECT name, type, description, read_only, attrs FROM nexus_privileges";
const ROW_BY_NAME: &str =
    "SELECT name, type, description, read_only, attrs FROM nexus_privileges WHERE name = $1";

/// A stored privilege.
pub async fn stored(
    db: &StorePool,
    name: &str,
) -> Result<Option<ApiPrivilege>, arsenal_store::Error> {
    Ok(arsenal_store::query_as::<_, Row>(ROW_BY_NAME)
        .bind(name)
        .fetch_optional(db)
        .await?
        .map(Row::into_api))
}

/// The Nexus format of every live repository, by name.
async fn repository_formats(
    db: &StorePool,
) -> Result<BTreeMap<String, String>, arsenal_store::Error> {
    let rows: Vec<(String, RepositoryFormat, Option<String>)> = arsenal_store::query_as(
        "SELECT r.key, r.format, c.nexus_format FROM repositories r \
         LEFT JOIN nexus_repo_config c ON c.repository_id = r.id \
         WHERE NOT starts_with(r.key, $1)",
    )
    .bind(DELETING_PREFIX)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(key, fmt, side)| {
            let f = side.unwrap_or_else(|| crate::compat::nexus::format::of(&fmt).to_string());
            (key, f)
        })
        .collect())
}

/// The Nexus format of the live repository `name`.
async fn repository_format(
    db: &StorePool,
    name: &str,
) -> Result<Option<String>, arsenal_store::Error> {
    let row: Option<(RepositoryFormat, Option<String>)> = arsenal_store::query_as(
        "SELECT r.format, c.nexus_format FROM repositories r \
         LEFT JOIN nexus_repo_config c ON c.repository_id = r.id \
         WHERE r.key = $1 AND NOT starts_with(r.key, $2)",
    )
    .bind(name)
    .bind(DELETING_PREFIX)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(fmt, side)| {
        side.unwrap_or_else(|| crate::compat::nexus::format::of(&fmt).to_string())
    }))
}

/// Whether a generated privilege's repository exists with its format
/// (`docker` repositories also carry the `oci` spelling, and vice versa).
fn format_matches(wanted: &str, actual: &str) -> bool {
    wanted == "*" || wanted == actual
}

/// The privilege named `name`: stored, built-in, or generated for a live
/// repository.
pub async fn lookup(
    db: &StorePool,
    name: &str,
) -> Result<Option<ApiPrivilege>, arsenal_store::Error> {
    if let Some(p) = stored(db, name).await? {
        return Ok(Some(p));
    }
    let Some(p) = builtin(name) else {
        return Ok(None);
    };
    let repository = p.repository.as_deref().unwrap_or("*");
    if repository == "*" {
        // A per-format built-in names a format Nexus knows.
        let fmt = p.format.as_deref().unwrap_or("*");
        return Ok((fmt == "*" || formats::by_name(fmt).is_some()).then_some(p));
    }
    let actual = repository_format(db, repository).await?;
    Ok(actual
        .filter(|a| format_matches(p.format.as_deref().unwrap_or("*"), a))
        .map(|_| p))
}

/// Every privilege, by name.
pub async fn list(db: &StorePool) -> Result<Vec<ApiPrivilege>, arsenal_store::Error> {
    let mut out: BTreeMap<String, ApiPrivilege> = BTreeMap::new();
    for name in builtin_names() {
        if let Some(p) = builtin(&name) {
            out.insert(name, p);
        }
    }
    for (repo, fmt) in repository_formats(db).await? {
        for name in generated_names(&fmt, &repo) {
            if let Some(p) = builtin(&name) {
                out.insert(name, p);
            }
        }
    }
    let rows = arsenal_store::query_as::<_, Row>(ROW_SELECT)
        .fetch_all(db)
        .await?;
    for r in rows {
        let p = r.into_api();
        out.insert(p.name.clone(), p);
    }
    Ok(out.into_values().collect())
}

// --------------------------------------------------------------- validation

/// The create/update body of every type.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivilegeRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub actions: Option<Vec<Action>>,
    pub domain: Option<String>,
    pub pattern: Option<String>,
    pub format: Option<String>,
    pub repository: Option<String>,
    pub content_selector: Option<String>,
    pub script_name: Option<String>,
}

fn bad(msg: String) -> NexusError {
    NexusError::star(StatusCode::BAD_REQUEST, msg)
}

pub fn not_found(name: &str) -> NexusError {
    NexusError::star(
        StatusCode::NOT_FOUND,
        format!("Privilege '{name}' not found."),
    )
}

pub fn internal(name: &str) -> NexusError {
    bad(format!(
        "Privilege '{name}' is internal and cannot be modified or deleted."
    ))
}

fn wrong_type(name: &str, actual: &str, endpoint: Kind) -> NexusError {
    NexusError::star(
        StatusCode::CONFLICT,
        format!(
            "Privilege '{name}' is of type '{actual}' and cannot be updated via the '{}' endpoint.",
            endpoint.as_str()
        ),
    )
}

/// What the validation needs from the database.
pub struct Lookups {
    /// The Nexus format of the named repository, `None` when it does not
    /// exist (only asked for a repository other than `*`).
    pub repository_format: Option<String>,
    pub selector_exists: bool,
}

impl PrivilegeRequest {
    /// Bean validation of the common fields and the type's own checks that
    /// need no database.
    pub fn check_shape(&self, kind: Kind) -> NexusResult<()> {
        let mut v = Violations::new(format!("ApiPrivilegeRequest.{}", kind.as_str()));
        v.not_empty("name", self.name.as_deref());
        if kind != Kind::Wildcard && self.actions.as_ref().is_none_or(Vec::is_empty) {
            v.add("actions", "must not be empty");
        }
        v.finish()?;
        if kind == Kind::Wildcard {
            if self.pattern.as_deref().is_none_or(|p| p.trim().is_empty()) {
                return Err(bad("Wildcard privilege pattern must not be blank.".into()));
            }
            return Ok(());
        }
        let refused: Vec<&str> = self
            .actions
            .iter()
            .flatten()
            .filter(|a| !kind.allows(**a))
            .map(|a| crate::compat::nexus::json::NexusEnum::as_constant(a))
            .collect();
        if !refused.is_empty() {
            return Err(bad(format!(
                "Privilege of type '{}' cannot use action(s) of type '{}'.",
                kind.as_str(),
                refused.join(", ")
            )));
        }
        if kind == Kind::Script {
            // No script can exist (script creation is disabled, N5.3).
            return Err(bad(format!(
                "Invalid script '{}' supplied.",
                self.script_name.as_deref().unwrap_or("null")
            )));
        }
        Ok(())
    }

    /// The repository/format/selector checks, given the database answers.
    pub fn check_references(&self, kind: Kind, l: &Lookups) -> NexusResult<()> {
        if !matches!(
            kind,
            Kind::RepositoryView | Kind::RepositoryAdmin | Kind::ContentSelector
        ) {
            return Ok(());
        }
        let format = self.format.as_deref().unwrap_or("null");
        let repository = self.repository.as_deref().unwrap_or("null");
        if format != "*" && formats::by_name(format).is_none() {
            return Err(bad(format!("Invalid format '{format}' supplied.")));
        }
        if repository != "*" {
            let Some(actual) = &l.repository_format else {
                return Err(bad(format!("Invalid repository '{repository}' supplied.")));
            };
            if !format_matches(format, actual) {
                return Err(bad(format!(
                    "Invalid format '{format}' supplied for repository '{repository}'."
                )));
            }
        }
        if kind == Kind::ContentSelector && !l.selector_exists {
            return Err(bad(format!(
                "Invalid selector '{}' supplied.",
                self.content_selector.as_deref().unwrap_or("null")
            )));
        }
        Ok(())
    }

    /// The stored form.
    pub fn to_api(&self, kind: Kind) -> ApiPrivilege {
        let actions = (kind != Kind::Wildcard).then(|| {
            self.actions
                .iter()
                .flatten()
                .map(|a| crate::compat::nexus::json::NexusEnum::as_constant(a).to_string())
                .collect()
        });
        let only = |k: &[Kind], v: &Option<String>| k.contains(&kind).then(|| s(v));
        use Kind as K;
        let repo_kinds = [K::RepositoryView, K::RepositoryAdmin, K::ContentSelector];
        ApiPrivilege {
            kind: kind.as_str().into(),
            name: s(&self.name),
            description: s(&self.description),
            read_only: false,
            domain: only(&[K::Application], &self.domain),
            pattern: only(&[K::Wildcard], &self.pattern),
            format: only(&repo_kinds, &self.format),
            repository: only(&repo_kinds, &self.repository),
            content_selector: only(&[K::ContentSelector], &self.content_selector),
            script_name: only(&[K::Script], &self.script_name),
            actions,
        }
    }

    async fn validate(&self, db: &StorePool, kind: Kind) -> NexusResult<ApiPrivilege> {
        self.check_shape(kind)?;
        let repository = self.repository.as_deref().unwrap_or("*");
        let lookups = Lookups {
            repository_format: if repository == "*" {
                None
            } else {
                repository_format(db, repository).await.map_err(db_err)?
            },
            selector_exists: match (&self.content_selector, kind) {
                (Some(sel), Kind::ContentSelector) => {
                    super::selectors::exists(db, sel).await.map_err(db_err)?
                }
                _ => false,
            },
        };
        self.check_references(kind, &lookups)?;
        Ok(self.to_api(kind))
    }
}

fn kind_of_path(t: &str) -> NexusResult<Kind> {
    Kind::parse(t).ok_or_else(|| NexusError::siesta(StatusCode::NOT_FOUND))
}

// ----------------------------------------------------------------- handlers

async fn list_privileges(State(state): State<SharedState>) -> NexusResult<Response> {
    Ok(json::pretty(&list(&state.db).await.map_err(db_err)?))
}

async fn get_privilege(
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> NexusResult<Response> {
    let p = lookup(&state.db, &name)
        .await
        .map_err(db_err)?
        .ok_or_else(|| not_found(&name))?;
    Ok(json::pretty(&p))
}

async fn create_privilege(
    State(state): State<SharedState>,
    Path(kind): Path<String>,
    NexusJson(body): NexusJson<PrivilegeRequest>,
) -> NexusResult<Response> {
    let kind = kind_of_path(&kind)?;
    let p = body.validate(&state.db, kind).await?;
    if lookup(&state.db, &p.name).await.map_err(db_err)?.is_some() {
        return Err(bad(format!(
            "Privilege '{}' already exists, use a unique name.",
            p.name
        )));
    }
    let inserted = arsenal_store::query(
        "INSERT INTO nexus_privileges (name, type, description, attrs) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (name) DO NOTHING",
    )
    .bind(&p.name)
    .bind(&p.kind)
    .bind(&p.description)
    .bind(attrs(&p))
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    if inserted.rows_affected() == 0 {
        return Err(bad(format!(
            "Privilege '{}' already exists, use a unique name.",
            p.name
        )));
    }
    // No role can name it yet (roles only keep existing privileges and a
    // delete removes the name from them), so nothing to re-project.
    Ok(StatusCode::CREATED.into_response())
}

async fn update_privilege(
    State(state): State<SharedState>,
    Path((kind, name)): Path<(String, String)>,
    NexusJson(body): NexusJson<PrivilegeRequest>,
) -> NexusResult<Response> {
    let kind = kind_of_path(&kind)?;
    let current = lookup(&state.db, &name)
        .await
        .map_err(db_err)?
        .ok_or_else(|| not_found(&name))?;
    if current.kind != kind.as_str() {
        return Err(wrong_type(&name, &current.kind, kind));
    }
    if current.read_only {
        return Err(internal(&name));
    }
    if let Some(b) = body.name.as_deref().filter(|b| *b != name) {
        return Err(NexusError::star(
            StatusCode::CONFLICT,
            format!("The privilege name '{b}' does not match the name used in the path '{name}'."),
        ));
    }
    let p = body.validate(&state.db, kind).await?;
    arsenal_store::query(
        "UPDATE nexus_privileges SET description = $2, attrs = $3, updated_at = NOW() \
         WHERE name = $1",
    )
    .bind(&name)
    .bind(&p.description)
    .bind(attrs(&p))
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    super::reproject(&state).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete_privilege(
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> NexusResult<Response> {
    let current = lookup(&state.db, &name)
        .await
        .map_err(db_err)?
        .ok_or_else(|| not_found(&name))?;
    if current.read_only {
        return Err(internal(&name));
    }
    let mut tx = state.db.begin().await.map_err(db_err)?;
    arsenal_store::query("DELETE FROM nexus_privileges WHERE name = $1")
        .bind(&name)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    // Roles lose it, like Nexus's security configuration cleaner.
    arsenal_store::query(
        "UPDATE nexus_role_config SET privileges = array_remove(privileges, $1), \
             updated_at = NOW() WHERE $1 = ANY(privileges)",
    )
    .bind(&name)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    super::reproject(&state).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entries(err: NexusError) -> Vec<(String, String)> {
        err.into_entries()
            .into_iter()
            .map(|e| (e.id, e.message))
            .collect()
    }

    fn star(msg: &str) -> Vec<(String, String)> {
        vec![("*".to_string(), format!("\"{msg}\""))]
    }

    fn req(v: Value) -> PrivilegeRequest {
        json::parse(v.to_string().as_bytes()).unwrap()
    }

    fn keys(p: &ApiPrivilege) -> Vec<String> {
        let mut k: Vec<String> = serde_json::to_value(p)
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        k.sort();
        k
    }

    #[test]
    fn builtins_have_their_rest_view() {
        let all = builtin("nx-all").unwrap();
        assert_eq!(
            (all.kind.as_str(), all.pattern.as_deref(), all.read_only),
            ("wildcard", Some("nexus:*"), true)
        );
        assert_eq!(
            keys(&all),
            ["description", "name", "pattern", "readOnly", "type"]
        );
        let users = builtin("nx-users-read").unwrap();
        assert_eq!(users.kind, "application");
        assert_eq!(users.domain.as_deref(), Some("users"));
        assert_eq!(users.actions.unwrap(), ["READ"]);
        assert_eq!(
            builtin("nx-users-create").unwrap().actions.unwrap(),
            ["ADD"]
        );
        assert_eq!(
            builtin("nx-users-update").unwrap().actions.unwrap(),
            ["EDIT"]
        );
        assert_eq!(builtin("nx-users-all").unwrap().actions.unwrap(), ["ALL"]);
        let script = builtin("nx-script-*-browse").unwrap();
        assert_eq!(script.kind, "script");
        assert_eq!(script.script_name.as_deref(), Some("*"));
        assert_eq!(script.actions.unwrap(), ["BROWSE", "READ"]);
        assert_eq!(builtin("nx-script-*-*").unwrap().actions.unwrap(), ["ALL"]);
        let view = builtin("nx-repository-view-*-*-read").unwrap();
        assert_eq!(
            (
                view.kind.as_str(),
                view.format.as_deref(),
                view.repository.as_deref()
            ),
            ("repository-view", Some("*"), Some("*"))
        );
        assert_eq!(
            keys(&view),
            [
                "actions",
                "description",
                "format",
                "name",
                "readOnly",
                "repository",
                "type"
            ]
        );
        assert!(builtin("ep-custom").is_none());
    }

    #[test]
    fn generated_privileges_per_repository() {
        let names = generated_names("raw", "my-repo");
        assert_eq!(names.len(), 11);
        assert!(names.contains(&"nx-repository-view-raw-my-repo-*".to_string()));
        assert!(!names.contains(&"nx-repository-admin-raw-my-repo-add".to_string()));
        let p = builtin("nx-repository-view-raw-my-repo-*").unwrap();
        assert_eq!(p.actions.unwrap(), ["ALL"]);
        assert_eq!(p.repository.as_deref(), Some("my-repo"));
        let a = builtin("nx-repository-admin-raw-my-repo-edit").unwrap();
        assert_eq!(
            (a.kind.as_str(), a.actions.unwrap()),
            ("repository-admin", vec!["EDIT".to_string()])
        );
    }

    #[test]
    fn builtin_listing_is_unique_and_resolvable() {
        let names = builtin_names();
        let set: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(set.len(), names.len());
        assert!(names.iter().all(|n| builtin(n).is_some()), "{names:?}");
        let types: std::collections::BTreeSet<String> =
            names.iter().map(|n| builtin(n).unwrap().kind).collect();
        assert_eq!(
            types.into_iter().collect::<Vec<_>>(),
            [
                "application",
                "repository-admin",
                "repository-view",
                "script",
                "wildcard"
            ]
        );
    }

    #[test]
    fn enum_rejection_has_two_entries() {
        let err =
            json::parse::<PrivilegeRequest>(br#"{"name":"p","actions":["CREATE"]}"#).unwrap_err();
        let e = entries(err);
        let ids: Vec<&str> = e.iter().map(|(i, _)| i.as_str()).collect();
        assert_eq!(ids, ["actions", "*"]);
        assert_eq!(e[0].1, e[1].1);
        assert!(e[0].1.starts_with(
            "Cannot deserialize value of type `org.sonatype.nexus.security.privilege.rest.PrivilegeAction` from String \"CREATE\""
        ));
    }

    #[test]
    fn action_type_checks() {
        let r = req(json!({"name":"p","actions":["BROWSE"],"domain":"users"}));
        assert_eq!(
            entries(r.check_shape(Kind::Application).unwrap_err()),
            star("Privilege of type 'application' cannot use action(s) of type 'BROWSE'.")
        );
        let r = req(json!({"name":"p","actions":["RUN"],"format":"raw","repository":"*"}));
        assert_eq!(
            entries(r.check_shape(Kind::RepositoryAdmin).unwrap_err()),
            star("Privilege of type 'repository-admin' cannot use action(s) of type 'RUN'.")
        );
        let r = req(
            json!({"name":"p","actions":["START","STOP","ASSOCIATE","DISASSOCIATE","ALL"],"domain":"tasks"}),
        );
        assert!(r.check_shape(Kind::Application).is_ok());
        let r = req(json!({"name":"p","actions":["ADD"],"format":"raw","repository":"*"}));
        assert!(r.check_shape(Kind::RepositoryAdmin).is_ok());
    }

    #[test]
    fn missing_actions_and_name_are_400() {
        let r = req(json!({"format":"raw","repository":"*"}));
        let e = r.check_shape(Kind::RepositoryView).unwrap_err();
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        assert_eq!(entries(e).len(), 2);
    }

    #[test]
    fn wildcard_pattern_must_not_be_blank() {
        for v in [
            json!({"name":"p"}),
            json!({"name":"p","pattern":""}),
            json!({"name":"p","pattern":"  "}),
        ] {
            assert_eq!(
                entries(req(v).check_shape(Kind::Wildcard).unwrap_err()),
                star("Wildcard privilege pattern must not be blank.")
            );
        }
        assert!(req(json!({"name":"p","pattern":"nexus:*"}))
            .check_shape(Kind::Wildcard)
            .is_ok());
    }

    #[test]
    fn script_privileges_never_validate() {
        let e = req(json!({"name":"p","actions":["READ"]}))
            .check_shape(Kind::Script)
            .unwrap_err();
        assert_eq!(entries(e), star("Invalid script 'null' supplied."));
        let e = req(json!({"name":"p","actions":["READ"],"scriptName":"*"}))
            .check_shape(Kind::Script)
            .unwrap_err();
        assert_eq!(entries(e), star("Invalid script '*' supplied."));
    }

    #[test]
    fn repository_references() {
        let none = Lookups {
            repository_format: None,
            selector_exists: false,
        };
        let raw = Lookups {
            repository_format: Some("raw".into()),
            selector_exists: true,
        };
        let r = req(json!({"name":"p","actions":["READ"],"format":"raw","repository":"nope"}));
        assert_eq!(
            entries(r.check_references(Kind::RepositoryView, &none).unwrap_err()),
            star("Invalid repository 'nope' supplied.")
        );
        let r = req(json!({"name":"p","actions":["READ"],"format":"ep-nofmt","repository":"*"}));
        assert_eq!(
            entries(r.check_references(Kind::RepositoryView, &none).unwrap_err()),
            star("Invalid format 'ep-nofmt' supplied.")
        );
        let r = req(json!({"name":"p","actions":["READ"],"format":"npm","repository":"r"}));
        assert_eq!(
            entries(r.check_references(Kind::RepositoryAdmin, &raw).unwrap_err()),
            star("Invalid format 'npm' supplied for repository 'r'.")
        );
        let r = req(json!({"name":"p","actions":["READ"],"format":"*","repository":"r"}));
        assert!(r.check_references(Kind::RepositoryView, &raw).is_ok());
        let r = req(
            json!({"name":"p","actions":["READ"],"format":"raw","repository":"*","contentSelector":"s"}),
        );
        assert_eq!(
            entries(
                r.check_references(Kind::ContentSelector, &none)
                    .unwrap_err()
            ),
            star("Invalid selector 's' supplied.")
        );
        assert!(r.check_references(Kind::ContentSelector, &raw).is_ok());
    }

    #[test]
    fn stored_form_keeps_only_the_type_fields() {
        let r = req(
            json!({"name":"p","actions":["READ","ADD"],"domain":"users","pattern":"x","format":"raw"}),
        );
        let p = r.to_api(Kind::Application);
        assert_eq!(
            keys(&p),
            [
                "actions",
                "description",
                "domain",
                "name",
                "readOnly",
                "type"
            ]
        );
        assert_eq!(p.description, "");
        assert_eq!(p.actions.as_deref().unwrap(), ["READ", "ADD"]);
        let w =
            req(json!({"name":"w","pattern":"nexus:*","actions":["READ"]})).to_api(Kind::Wildcard);
        assert_eq!(
            keys(&w),
            ["description", "name", "pattern", "readOnly", "type"]
        );
        let c = req(json!({"name":"c","actions":["READ"],"format":"raw","repository":"*","contentSelector":"s"}))
            .to_api(Kind::ContentSelector);
        assert_eq!(
            keys(&c),
            [
                "actions",
                "contentSelector",
                "description",
                "format",
                "name",
                "readOnly",
                "repository",
                "type"
            ]
        );
        // round trip through the stored attrs
        let row = Row {
            name: c.name.clone(),
            kind: c.kind.clone(),
            description: c.description.clone(),
            read_only: false,
            attrs: attrs(&c),
        };
        assert_eq!(row.into_api(), c);
    }

    #[test]
    fn application_permission_strings() {
        let p = |domain: &str, actions: Value| {
            req(json!({"name":"p","domain":domain,"actions":actions})).to_api(Kind::Application)
        };
        let a = p("users", json!(["READ", "ADD", "EDIT", "DELETE"]));
        assert_eq!(a.permission(), "nexus:users:read,create,update,delete");
        assert_eq!(
            a.properties(),
            [
                ("actions", "read,create,update,delete".to_string()),
                ("domain", "users".into())
            ]
        );
        assert_eq!(
            p(
                "tasks",
                json!(["START", "STOP", "ASSOCIATE", "DISASSOCIATE"])
            )
            .permission(),
            "nexus:tasks:start,stop,associate,disassociate"
        );
        assert_eq!(p("users", json!(["ALL"])).permission(), "nexus:users:*");
        assert_eq!(p("a:b", json!(["READ"])).permission(), "nexus:a:b:read");
        // users:read + READ grants nothing on the users API
        let perm =
            authz::Permission::parse(&p("users:read", json!(["READ"])).permission()).unwrap();
        assert!(!perm.implies(&authz::Permission::parse("nexus:users:read").unwrap()));
    }

    #[test]
    fn wildcard_permission_is_the_pattern() {
        let w = req(json!({"name":"w","pattern":"NEXUS:Users:read"})).to_api(Kind::Wildcard);
        assert_eq!(w.permission(), "NEXUS:Users:read");
        assert_eq!(
            w.properties(),
            [("pattern", "NEXUS:Users:read".to_string())]
        );
        let held = authz::Permission::parse(&w.permission()).unwrap();
        assert!(held.implies(&authz::Permission::parse("nexus:users:read").unwrap()));
    }

    #[test]
    fn repository_permission_strings() {
        let r = |kind, v: Value| req(v).to_api(kind);
        let v = r(
            Kind::RepositoryView,
            json!({"name":"p","format":"raw","repository":"r","actions":["BROWSE","READ","ADD","EDIT","DELETE"]}),
        );
        assert_eq!(
            v.permission(),
            "nexus:repository-view:raw:r:browse,read,add,edit,delete"
        );
        assert_eq!(
            v.properties(),
            [
                ("format", "raw".to_string()),
                ("repository", "r".into()),
                ("actions", "browse,read,add,edit,delete".into())
            ]
        );
        let all = r(
            Kind::RepositoryView,
            json!({"name":"p","format":"raw","repository":"*","actions":["ALL"]}),
        );
        assert_eq!(all.permission(), "nexus:repository-view:raw:*:*");
        let adm = r(
            Kind::RepositoryAdmin,
            json!({"name":"p","format":"raw","repository":"r","actions":["READ","EDIT","ADD"]}),
        );
        assert_eq!(
            adm.permission(),
            "nexus:repository-admin:raw:r:read,edit,add"
        );
        let sel = r(
            Kind::ContentSelector,
            json!({"name":"p","format":"raw","repository":"r","contentSelector":"s","actions":["READ","BROWSE"]}),
        );
        assert_eq!(
            sel.permission(),
            "nexus:repository-content-selector:s:*:r:read,browse"
        );
        assert_eq!(
            sel.properties(),
            [
                ("format", "raw".to_string()),
                ("contentSelector", "s".into()),
                ("repository", "r".into()),
                ("actions", "read,browse".into())
            ]
        );
        assert_eq!(
            builtin("nx-repository-view-raw-r-read")
                .unwrap()
                .permission(),
            "nexus:repository-view:raw:r:read"
        );
        assert_eq!(
            builtin("nx-repository-admin-raw-r-*").unwrap().permission(),
            "nexus:repository-admin:raw:r:*"
        );
    }

    #[test]
    fn kinds_round_trip() {
        for k in [
            Kind::Application,
            Kind::Wildcard,
            Kind::RepositoryView,
            Kind::RepositoryAdmin,
            Kind::ContentSelector,
            Kind::Script,
        ] {
            assert_eq!(Kind::parse(k.as_str()), Some(k));
        }
        assert!(Kind::parse("bogus").is_none());
        assert_eq!(
            entries(wrong_type("p", "application", Kind::Wildcard)),
            star("Privilege 'p' is of type 'application' and cannot be updated via the 'wildcard' endpoint.")
        );
        assert_eq!(entries(not_found("x")), star("Privilege 'x' not found."));
        assert_eq!(
            entries(internal("nx-all")),
            star("Privilege 'nx-all' is internal and cannot be modified or deleted.")
        );
    }
}
