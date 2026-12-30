//! `POST /service/rest/internal/ui/security/access-check` and
//! `GET /service/rest/internal/ui/api/permissions`.
//!
//! Lists the REST endpoints in Arsenal's Nexus-compatible URL space together
//! with the permissions enforced for each route, built directly from
//! [`authz::ENDPOINTS`]. `access-check` resolves whether a user or role holds
//! a privilege chain that implies the endpoint's required permission using
//! [`authz::SecurityCatalog`].

use std::collections::{HashSet, VecDeque};
use std::sync::OnceLock;

use axum::{
    extract::State,
    http::StatusCode,
    response::Response,
    routing::{get, post},
    Extension, Router,
};
use serde::{Deserialize, Serialize};

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::authz::{self, Authz, Permission, SecurityCatalog};
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{self, NexusJson, Violations};
use crate::compat::nexus::security::users::{self, ListQuery};
use crate::compat::nexus::system::capability_effects;

pub const ACCESS_CHECK: &str = "/service/rest/internal/ui/security/access-check";
pub const API_PERMISSIONS: &str = "/service/rest/internal/ui/api/permissions";

const PREFIX: &str = "ApiAccessCheckXo.checkAccess.arg0";
const NOT_FOUND: &str = "User or role not found or access denied";
const EXCLUSIVE: &str = "userId and roleId are mutually exclusive - specify only one";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(ACCESS_CHECK, post(access_check))
        .route(API_PERMISSIONS, get(api_permissions))
}

// ---------------------------------------------------------------- catalogue

/// One `{permission, logical}` of a catalogue row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogPermission {
    pub permission: String,
    pub logical: String,
}

/// One catalogue row, fields in Nexus's order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEndpoint {
    pub http_method: String,
    pub path_pattern: String,
    pub permissions: Vec<CatalogPermission>,
    pub description: Option<String>,
    pub tag: Option<String>,
    pub authenticated: bool,
}

/// Arsenal's Nexus-compatible endpoint permission catalogue, built from
/// [`authz::ENDPOINTS`].
pub fn catalog() -> &'static [CatalogEndpoint] {
    static C: OnceLock<Vec<CatalogEndpoint>> = OnceLock::new();
    C.get_or_init(|| {
        authz::ENDPOINTS
            .iter()
            .map(|ep| CatalogEndpoint {
                http_method: ep.method.to_owned(),
                path_pattern: ep.pattern.to_owned(),
                permissions: ep
                    .permission
                    .map(|p| {
                        vec![CatalogPermission {
                            permission: p.to_owned(),
                            logical: "AND".to_owned(),
                        }]
                    })
                    .unwrap_or_default(),
                description: Some(ep.description.to_owned()),
                tag: Some(ep.tag.to_owned()),
                authenticated: ep.permission.is_some(),
            })
            .collect()
    })
}

/// `endpoint` without query string and trailing slash.
fn normalize(endpoint: &str) -> &str {
    let path = endpoint.split(['?', '#']).next().unwrap_or_default();
    match path.trim_end_matches('/') {
        "" => path,
        p => p,
    }
}

/// The catalogue row for `method endpoint`: an exact pattern first (a
/// caller may pass the pattern itself), else the matching pattern with the
/// most literal segments. Methods compare case-insensitively.
pub fn lookup<'a>(
    rows: &'a [CatalogEndpoint],
    method: &str,
    endpoint: &str,
) -> Option<&'a CatalogEndpoint> {
    let path = normalize(endpoint);
    let same_method = || {
        rows.iter()
            .filter(move |e| e.http_method.eq_ignore_ascii_case(method))
    };
    same_method().find(|e| e.path_pattern == path).or_else(|| {
        same_method()
            .filter(|e| authz::pattern_matches(&e.path_pattern, path))
            .max_by_key(|e| {
                e.path_pattern
                    .split('/')
                    .filter(|s| !s.starts_with('{'))
                    .count()
            })
    })
}

/// `relatedEndpoints`: every row of the same method that declares
/// `permission`, the checked one included, in catalogue order.
pub fn related(rows: &[CatalogEndpoint], method: &str, permission: &str) -> Vec<RelatedEndpoint> {
    rows.iter()
        .filter(|e| e.http_method.eq_ignore_ascii_case(method))
        .filter(|e| e.permissions.iter().any(|p| p.permission == permission))
        .map(|e| RelatedEndpoint {
            method: e.http_method.clone(),
            endpoint: e.path_pattern.clone(),
            description: e.description.clone(),
            permission: permission.to_string(),
        })
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PermissionsListing {
    endpoints: &'static [CatalogEndpoint],
    total_endpoints: usize,
    unmapped_endpoints: usize,
    generated_at: String,
    error: Option<String>,
}

async fn api_permissions() -> Response {
    let endpoints = catalog();
    json::pretty(&PermissionsListing {
        endpoints,
        total_endpoints: endpoints.len(),
        unmapped_endpoints: 0,
        generated_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        error: None,
    })
}

// ------------------------------------------------------------- access check

/// `ApiAccessCheckXo`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessCheckRequest {
    pub endpoint: Option<String>,
    pub method: Option<String>,
    pub user_id: Option<String>,
    pub role_id: Option<String>,
}

/// Who is checked: a user (the caller or `userId`) or a bare role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Caller,
    User(String),
    Role(String),
}

fn present(v: &Option<String>) -> Option<&str> {
    v.as_deref().filter(|s| !s.is_empty())
}

/// Bean validation, then the mutual exclusion of `userId` / `roleId`.
pub fn validate(input: &AccessCheckRequest) -> NexusResult<Target> {
    let mut v = Violations::new(PREFIX);
    v.not_empty("endpoint", input.endpoint.as_deref());
    v.not_empty("method", input.method.as_deref());
    v.finish()?;
    match (present(&input.user_id), present(&input.role_id)) {
        (Some(_), Some(_)) => Err(NexusError::star(StatusCode::BAD_REQUEST, EXCLUSIVE)),
        (Some(u), None) => Ok(Target::User(u.to_string())),
        (None, Some(r)) => Ok(Target::Role(r.to_string())),
        (None, None) => Ok(Target::Caller),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IdName {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Chain {
    pub user: Option<IdName>,
    pub role: IdName,
    pub privilege: IdName,
    pub permission: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelatedEndpoint {
    pub method: String,
    pub endpoint: String,
    pub description: Option<String>,
    pub permission: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessCheck {
    pub has_access: bool,
    pub required_permission: Option<String>,
    pub chains: Vec<Chain>,
    pub related_endpoints: Vec<RelatedEndpoint>,
}

impl AccessCheck {
    /// The answer for an endpoint the catalogue does not protect.
    pub fn unprotected() -> Self {
        Self {
            has_access: true,
            required_permission: None,
            chains: Vec::new(),
            related_endpoints: Vec::new(),
        }
    }
}

/// One chain per role reachable from `roles` (nested roles expanded,
/// cycle-safe, in discovery order) and per privilege of that role whose
/// permission implies `required`.
pub async fn chains(
    catalog: &dyn SecurityCatalog,
    user: Option<&IdName>,
    roles: Vec<String>,
    required: &Permission,
    role_name: impl Fn(&str) -> Option<String>,
) -> Vec<Chain> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut queue: VecDeque<String> = roles.into();
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(def) = catalog.role(&id).await else {
            continue;
        };
        for name in &def.privileges {
            let Some(held) = catalog.privilege(name).await.and_then(|p| p.permission()) else {
                continue;
            };
            if held.implies(required) {
                out.push(Chain {
                    user: user.cloned(),
                    role: IdName {
                        id: id.clone(),
                        name: role_name(&id).unwrap_or_else(|| id.clone()),
                    },
                    privilege: IdName {
                        id: name.clone(),
                        name: name.clone(),
                    },
                    permission: held.to_string(),
                });
            }
        }
        queue.extend(def.roles);
    }
    out
}

/// The checked user and its direct roles; `None` for an unknown user.
async fn user_subject(
    state: &SharedState,
    authz: &Authz,
    user_id: &str,
    fallback: Option<&NexusPrincipal>,
) -> NexusResult<Option<(IdName, Vec<String>)>> {
    let natives = users::load(&state.db, Some(user_id))
        .await
        .map_err(|e| NexusError::server_text(e.to_string()))?;
    let query = ListQuery {
        user_id: Some(user_id.to_string()),
        source: None,
    };
    let found = users::select(natives, &query)
        .into_iter()
        .find(|u| u.user_id == user_id);
    if let Some(u) = found {
        let name = format!("{} {}", u.first_name, u.last_name)
            .trim()
            .to_string();
        let mut roles = u.roles;
        if u.user_id != users::ANONYMOUS_ID {
            let fx = capability_effects::current(&state.db).await;
            roles = capability_effects::with_default_role(roles, &fx);
        }
        return Ok(Some((
            IdName {
                id: u.user_id,
                name,
            },
            roles,
        )));
    }
    // A caller outside every Nexus user source (SSO, CI identities): its
    // own roles under its user name.
    match fallback.and_then(authz::Subject::of) {
        Some(subject) => Ok(Some((
            IdName {
                id: user_id.to_string(),
                name: user_id.to_string(),
            },
            authz.catalog.subject_roles(&subject).await,
        ))),
        None => Ok(None),
    }
}

/// The display name of a stored Nexus role.
async fn role_names(state: &SharedState) -> Vec<(String, String)> {
    arsenal_store::query_as(
        "SELECT r.name, c.name FROM roles r JOIN nexus_role_config c ON c.role_id = r.id",
    )
    .fetch_all(&state.db)
    .await
    .unwrap_or_default()
}

fn caller_id(principal: &NexusPrincipal) -> Option<String> {
    match principal {
        NexusPrincipal::Unauthenticated => None,
        NexusPrincipal::Anonymous { user_id } => Some(user_id.clone()),
        NexusPrincipal::User(ext) => Some(ext.username.clone()),
    }
}

async fn check(
    state: &SharedState,
    authz: &Authz,
    principal: &NexusPrincipal,
    input: AccessCheckRequest,
) -> NexusResult<AccessCheck> {
    let target = validate(&input)?;
    let not_found = || NexusError::star(StatusCode::BAD_REQUEST, NOT_FOUND);
    let (user, roles) = match &target {
        Target::Caller => {
            let id = caller_id(principal).ok_or_else(not_found)?;
            let (u, r) = user_subject(state, authz, &id, Some(principal))
                .await?
                .ok_or_else(not_found)?;
            (Some(u), r)
        }
        Target::User(id) => {
            let fallback =
                (caller_id(principal).as_deref() == Some(id.as_str())).then_some(principal);
            let (u, r) = user_subject(state, authz, id, fallback)
                .await?
                .ok_or_else(not_found)?;
            (Some(u), r)
        }
        Target::Role(id) => {
            if authz.catalog.role(id).await.is_none() {
                return Err(not_found());
            }
            (None, vec![id.clone()])
        }
    };

    let method = input.method.unwrap_or_default();
    let endpoint = input.endpoint.unwrap_or_default();
    let rows = catalog();
    let Some(row) = lookup(rows, &method, &endpoint) else {
        return Ok(AccessCheck::unprotected());
    };
    let Some(first) = row.permissions.first() else {
        return Ok(AccessCheck::unprotected());
    };
    let required = first.permission.clone();
    let related_endpoints = related(rows, &row.http_method, &required);
    let chains = match Permission::parse(&required) {
        Some(wanted) => {
            let names = role_names(state).await;
            chains(
                authz.catalog.as_ref(),
                user.as_ref(),
                roles,
                &wanted,
                |id| names.iter().find(|(r, _)| r == id).map(|(_, n)| n.clone()),
            )
            .await
        }
        None => Vec::new(),
    };
    Ok(AccessCheck {
        has_access: !chains.is_empty(),
        required_permission: Some(required),
        chains,
        related_endpoints,
    })
}

async fn access_check(
    State(state): State<SharedState>,
    Extension(authz): Extension<Authz>,
    principal: Option<Extension<NexusPrincipal>>,
    NexusJson(input): NexusJson<AccessCheckRequest>,
) -> NexusResult<Response> {
    let principal = principal
        .map(|Extension(p)| p)
        .unwrap_or(NexusPrincipal::Unauthenticated);
    let answer = check(&state, &authz, &principal, input).await?;
    Ok(json::pretty(&answer))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::nexus::authz::{builtin_privilege, builtin_role, Privilege, RoleDef};
    use async_trait::async_trait;
    use serde_json::json;

    fn req(v: serde_json::Value) -> AccessCheckRequest {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn catalogue_is_built_from_authz_endpoints() {
        let rows = catalog();
        assert_eq!(rows.len(), authz::ENDPOINTS.len());
        let tasks = lookup(rows, "GET", "/service/rest/v1/tasks").unwrap();
        assert_eq!(tasks.http_method, "GET");
        assert_eq!(tasks.path_pattern, "/service/rest/v1/tasks");
        assert_eq!(tasks.permissions[0].permission, "nexus:tasks:read");
        assert!(tasks.authenticated);
        let status = lookup(rows, "get", "/service/rest/v1/status").unwrap();
        assert!(status.permissions.is_empty());
        assert!(!status.authenticated);
        // the two endpoints of this module are catalogued
        for (m, p) in [("POST", ACCESS_CHECK), ("GET", API_PERMISSIONS)] {
            let row = lookup(rows, m, p).unwrap();
            assert_eq!(row.permissions[0].permission, "nexus:settings:read");
            let ours = authz::endpoint_for(&m.parse().unwrap(), p).unwrap();
            assert_eq!(ours.permission, Some("nexus:settings:read"));
            assert_eq!(Some(ours.description), row.description.as_deref());
        }
    }

    #[test]
    fn lookup_normalizes_and_prefers_literal_segments() {
        let rows = catalog();
        let r = lookup(rows, "GET", "/service/rest/v1/repositories/?x=1").unwrap();
        assert_eq!(r.path_pattern, "/service/rest/v1/repositories");
        let r = lookup(rows, "DELETE", "/service/rest/v1/repositories/foo").unwrap();
        assert_eq!(
            r.permissions[0].permission,
            "nexus:repository-admin:*:*:delete"
        );
        let r = lookup(rows, "PUT", "/service/rest/v1/security/users/bob").unwrap();
        assert_eq!(r.path_pattern, "/service/rest/v1/security/users/{userId}");
        assert!(lookup(rows, "GET", "/service/rest/v1/nonexistent").is_none());
        assert!(lookup(rows, "HEAD", "/service/rest/v1/repositories").is_none());
        assert!(lookup(rows, "GET", "/v1/repositories").is_none());
    }

    #[test]
    fn related_endpoints_share_method_and_permission() {
        let rel = related(catalog(), "GET", "nexus:repository-admin:*:*:read");
        assert!(rel
            .iter()
            .all(|e| e.method == "GET" && e.permission == "nexus:repository-admin:*:*:read"));
        assert!(rel.contains(&RelatedEndpoint {
            method: "GET".into(),
            endpoint: "/service/rest/v1/repositories".into(),
            description: Some("List all repositories".into()),
            permission: "nexus:repository-admin:*:*:read".into(),
        }));
        let users = related(catalog(), "GET", "nexus:users:read");
        assert!(users
            .iter()
            .any(|e| e.endpoint == "/service/rest/v1/security/users"
                && e.description.as_deref() == Some("Retrieve a list of users")));
    }

    #[test]
    fn validation_and_exclusion() {
        let e = validate(&req(json!({"method":"GET"}))).unwrap_err();
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        let ids: Vec<String> = e.into_entries().into_iter().map(|x| x.id).collect();
        assert_eq!(ids, [format!("{PREFIX}.endpoint")]);
        let e = validate(&req(json!({"endpoint":"","method":""}))).unwrap_err();
        assert_eq!(e.into_entries().len(), 2);
        let e = validate(&req(
            json!({"endpoint":"/x","method":"GET","userId":"a","roleId":"b"}),
        ))
        .unwrap_err();
        assert!(format!("{e:?}").contains("mutually exclusive"));
        assert_eq!(
            validate(&req(json!({"endpoint":"/x","method":"GET","userId":"a"}))).unwrap(),
            Target::User("a".into())
        );
        assert_eq!(
            validate(&req(
                json!({"endpoint":"/x","method":"GET","roleId":"r","userId":""})
            ))
            .unwrap(),
            Target::Role("r".into())
        );
        assert_eq!(
            validate(&req(json!({"endpoint":"  ","method":"GET"}))).unwrap(),
            Target::Caller
        );
    }

    struct Builtins;

    #[async_trait]
    impl SecurityCatalog for Builtins {
        async fn subject_roles(&self, _: &authz::Subject) -> Vec<String> {
            Vec::new()
        }
        async fn role(&self, id: &str) -> Option<RoleDef> {
            if id == "loop" {
                return Some(RoleDef {
                    privileges: vec![],
                    roles: vec!["loop".into(), "nx-admin".into()],
                });
            }
            builtin_role(id)
        }
        async fn privilege(&self, name: &str) -> Option<Privilege> {
            builtin_privilege(name)
        }
    }

    #[tokio::test]
    async fn chains_go_through_role_and_privilege() {
        let admin = IdName {
            id: "admin".into(),
            name: "Administrator User".into(),
        };
        let wanted = Permission::parse("nexus:repository-admin:*:*:read").unwrap();
        let c = chains(
            &Builtins,
            Some(&admin),
            vec!["nx-admin".into()],
            &wanted,
            |_| None,
        )
        .await;
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            json!([{"user":{"id":"admin","name":"Administrator User"},
                    "role":{"id":"nx-admin","name":"nx-admin"},
                    "privilege":{"id":"nx-all","name":"nx-all"},
                    "permission":"nexus:*"}])
        );
        // a role cycle terminates; nested roles contribute their chains
        let c = chains(&Builtins, None, vec!["loop".into()], &wanted, |_| None).await;
        assert_eq!(c.len(), 1);
        assert!(serde_json::to_value(&c[0]).unwrap()["user"].is_null());
        // the anonymous role holds no user permissions
        let users = Permission::parse("nexus:users:read").unwrap();
        let c = chains(&Builtins, None, vec!["nx-anonymous".into()], &users, |_| {
            None
        })
        .await;
        assert!(c.is_empty());
    }

    #[test]
    fn unprotected_answer_shape() {
        assert_eq!(
            serde_json::to_value(AccessCheck::unprotected()).unwrap(),
            json!({"hasAccess":true,"requiredPermission":null,"chains":[],"relatedEndpoints":[]})
        );
    }
}
