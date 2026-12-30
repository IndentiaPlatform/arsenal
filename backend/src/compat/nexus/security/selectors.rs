//! `/v1/security/content-selectors` (REQ-NEXUS-SECURITY-021, 022, 051, 052)
//! and the evaluation of `repository-content-selector` privileges
//! (REQ-NEXUS-SECURITY-024).
//!
//! Selectors are rows of `nexus_content_selectors` (migration 643). A
//! content-selector privilege grants
//! `nexus:repository-content-selector:<selector>:*:<repo>:<actions>`; it
//! allows an action on an asset when the caller holds that permission for the
//! repository **and** the selector's expression matches the asset's format
//! and path. Expressions are read fresh on every check, so a change applies
//! on the next request.

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::csel::Csel;
use crate::api::SharedState;
use crate::compat::nexus::authz::PermissionSet;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{self, NexusJson, Violations};
use crate::compat::nexus::repos::validate::{valid_name, NAME_TEMPLATE};

pub const SELECTORS: &str = "/service/rest/v1/security/content-selectors";
pub const SELECTOR: &str = "/service/rest/v1/security/content-selectors/{name}";

const CREATE_PREFIX: &str = "ContentSelectorApiCreateRequest.createContentSelector.arg0";
const UPDATE_PREFIX: &str = "ContentSelectorApiUpdateRequest.updateContentSelector.arg1";
const EXPRESSION_ID: &str = "HelperBean.expression";
const DUPLICATE: &str = "A selector with the same name already exists. Name must be unique.";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(SELECTORS, get(list).post(create))
        .route(SELECTOR, get(get_one).put(update).delete(delete))
}

// -------------------------------------------------------------------- model

/// The REST view: exactly `{name, type, description, expression}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, arsenal_store::FromRow)]
pub struct ApiSelector {
    pub name: String,
    #[serde(rename = "type")]
    #[store(skip)]
    pub kind: SelectorType,
    pub description: Option<String>,
    pub expression: String,
}

/// Always `csel`: the REST API creates no JEXL selector (REQ-052).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub enum SelectorType {
    #[default]
    #[serde(rename = "csel")]
    Csel,
}

/// The create/update body. A `type` is accepted and ignored (REQ-052).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectorRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub expression: Option<String>,
    #[serde(rename = "type")]
    pub _type: Option<Value>,
}

fn blank(s: Option<&str>) -> bool {
    s.is_none_or(|s| s.trim().is_empty())
}

impl SelectorRequest {
    /// Bean validation, then the CSEL check; the parsed expression.
    pub fn validate(&self, create: bool) -> NexusResult<Csel> {
        let mut v = Violations::new(if create { CREATE_PREFIX } else { UPDATE_PREFIX });
        if create {
            match self.name.as_deref() {
                n if blank(n) => {
                    v.add("name", "must not be blank");
                }
                Some(n) if !valid_name(n) => {
                    v.add("name", NAME_TEMPLATE);
                }
                _ => {}
            }
        }
        if blank(self.expression.as_deref()) {
            v.add("expression", "must not be blank");
        }
        v.finish()?;
        Csel::parse(self.expression.as_deref().unwrap_or_default())
            .map_err(|m| NexusError::validation([(EXPRESSION_ID, m)]))
    }
}

fn not_found(name: &str) -> NexusError {
    NexusError::star(
        StatusCode::NOT_FOUND,
        format!("No selector found for {name}"),
    )
}

fn db_err(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

// ------------------------------------------------------------------ storage

pub async fn load_all(db: &StorePool) -> Result<Vec<ApiSelector>, arsenal_store::Error> {
    arsenal_store::query_as::<_, ApiSelector>(
        "SELECT name, description, expression FROM nexus_content_selectors ORDER BY name",
    )
    .fetch_all(db)
    .await
}

async fn load_one(db: &StorePool, name: &str) -> Result<Option<ApiSelector>, arsenal_store::Error> {
    arsenal_store::query_as::<_, ApiSelector>(
        "SELECT name, description, expression FROM nexus_content_selectors WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(db)
    .await
}

/// Whether a selector named `name` exists.
pub async fn exists(db: &StorePool, name: &str) -> Result<bool, arsenal_store::Error> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM nexus_content_selectors WHERE name = $1)",
    )
    .bind(name)
    .fetch_one(db)
    .await
}

async fn in_use(db: &StorePool, name: &str) -> Result<bool, arsenal_store::Error> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM nexus_privileges \
          WHERE type = 'repository-content-selector' AND attrs->>'contentSelector' = $1)",
    )
    .bind(name)
    .fetch_one(db)
    .await
}

// ----------------------------------------------------------------- handlers

async fn list(State(state): State<SharedState>) -> NexusResult<Response> {
    Ok(json::pretty(&load_all(&state.db).await.map_err(db_err)?))
}

async fn get_one(
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> NexusResult<Response> {
    match load_one(&state.db, &name).await.map_err(db_err)? {
        Some(s) => Ok(json::pretty(&s)),
        None => Err(not_found(&name)),
    }
}

async fn create(
    State(state): State<SharedState>,
    NexusJson(body): NexusJson<SelectorRequest>,
) -> NexusResult<Response> {
    body.validate(true)?;
    let duplicate = || NexusError::validation([("name", DUPLICATE)]);
    let name = body.name.clone().unwrap_or_default();
    let done = arsenal_store::query(
        "INSERT INTO nexus_content_selectors (name, description, expression) VALUES ($1, $2, $3) \
         ON CONFLICT (name) DO NOTHING",
    )
    .bind(&name)
    .bind(&body.description)
    .bind(body.expression.as_deref().unwrap_or_default())
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    if done.rows_affected() == 0 {
        return Err(duplicate());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn update(
    State(state): State<SharedState>,
    Path(name): Path<String>,
    NexusJson(body): NexusJson<SelectorRequest>,
) -> NexusResult<Response> {
    body.validate(false)?;
    let done = arsenal_store::query(
        "UPDATE nexus_content_selectors SET description = $2, expression = $3, updated_at = NOW() \
         WHERE name = $1",
    )
    .bind(&name)
    .bind(&body.description)
    .bind(body.expression.as_deref().unwrap_or_default())
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    if done.rows_affected() == 0 {
        return Err(not_found(&name));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete(
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> NexusResult<Response> {
    if !exists(&state.db, &name).await.map_err(db_err)? {
        return Err(not_found(&name));
    }
    if in_use(&state.db, &name).await.map_err(db_err)? {
        return Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            format!("Content selector {name} is in use and cannot be deleted"),
        ));
    }
    arsenal_store::query("DELETE FROM nexus_content_selectors WHERE name = $1")
        .bind(&name)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// --------------------------------------------------------------- evaluation

/// The permission a content-selector privilege must grant for `action` on
/// `repo` through `selector`.
pub fn permission(selector: &str, format: &str, repo: &str, action: &str) -> String {
    format!("nexus:repository-content-selector:{selector}:{format}:{repo}:{action}")
}

/// The selectors of `all` through which `perms` grants any of `actions` on
/// the repository `repo` of `format` (unparseable expressions skipped).
pub fn granted_of(
    all: &[ApiSelector],
    perms: &PermissionSet,
    format: &str,
    repo: &str,
    actions: &[&str],
) -> Vec<Csel> {
    all.iter()
        .filter(|s| {
            actions
                .iter()
                .any(|a| perms.permits_str(&permission(&s.name, format, repo, a)))
        })
        .filter_map(|s| Csel::parse(&s.expression).ok())
        .collect()
}

/// [`granted_of`] over the stored selectors. A database error grants
/// nothing.
pub async fn granted(
    db: &StorePool,
    perms: &PermissionSet,
    format: &str,
    repo: &str,
    actions: &[&str],
) -> Vec<Csel> {
    match load_all(db).await {
        Ok(all) => granted_of(&all, perms, format, repo, actions),
        Err(e) => {
            tracing::warn!(error = %e, "nexus: content selectors not readable");
            Vec::new()
        }
    }
}

/// Whether a content-selector privilege allows `action` on the asset at
/// `path` (leading `/`) of `repo` (the dispatcher's fallback when the
/// repository-view privilege is missing).
pub async fn permits_path(
    db: &StorePool,
    perms: &PermissionSet,
    format: &str,
    repo: &str,
    action: &str,
    path: &str,
) -> bool {
    granted(db, perms, format, repo, &[action])
        .await
        .iter()
        .any(|c| c.matches(format, path))
}

/// Which assets of a listing the caller sees: all of them (a repository-view
/// privilege), or those some granted selector matches.
#[derive(Debug, Clone, Default)]
pub struct PathFilter(Option<Vec<Csel>>);

impl PathFilter {
    pub fn all() -> Self {
        Self(None)
    }

    pub fn selected(selectors: Vec<Csel>) -> Self {
        Self(Some(selectors))
    }

    pub fn keeps(&self, format: &str, path: &str) -> bool {
        match &self.0 {
            None => true,
            Some(sels) => sels.iter().any(|c| c.matches(format, path)),
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::nexus::authz::Permission;
    use serde_json::json;

    fn req(v: Value) -> SelectorRequest {
        serde_json::from_value(v).unwrap()
    }

    fn entries(e: NexusError) -> Vec<(String, String)> {
        e.into_entries()
            .into_iter()
            .map(|e| (e.id, e.message))
            .collect()
    }

    #[test]
    fn create_validation() {
        let blank_expr = |v: Value| entries(req(v).validate(true).unwrap_err());
        assert_eq!(
            blank_expr(json!({"name": "s"})),
            vec![(
                format!("{CREATE_PREFIX}.expression"),
                "must not be blank".to_string()
            )]
        );
        assert_eq!(
            blank_expr(json!({"name": "s", "expression": "   "})),
            vec![(
                format!("{CREATE_PREFIX}.expression"),
                "must not be blank".to_string()
            )]
        );
        assert_eq!(
            blank_expr(json!({"name": "ep bad name", "expression": "format == \"raw\""})),
            vec![(format!("{CREATE_PREFIX}.name"), NAME_TEMPLATE.to_string())]
        );
        assert_eq!(
            blank_expr(json!({"name": "s", "expression": "bad =="})),
            vec![(
                EXPRESSION_ID.to_string(),
                "Invalid CSEL: parsing error in '' at line 1 column 6".to_string()
            )]
        );
        // a type is ignored
        assert!(
            req(json!({"name": "s", "type": "jexl", "expression": "format == \"raw\""}))
                .validate(true)
                .is_ok()
        );
        // an update has no name
        assert!(req(json!({"expression": "format == \"raw\""}))
            .validate(false)
            .is_ok());
    }

    #[test]
    fn rendering_is_exactly_four_keys() {
        let s = ApiSelector {
            name: "s".into(),
            kind: SelectorType::Csel,
            description: None,
            expression: "format == \"raw\"".into(),
        };
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            json!({"name":"s","type":"csel","description":null,"expression":"format == \"raw\""})
        );
    }

    #[test]
    fn granted_selectors_filter_paths() {
        let all = vec![
            ApiSelector {
                name: "ep".into(),
                kind: SelectorType::Csel,
                description: None,
                expression: "format == \"raw\" and path =^ \"/ep/\"".into(),
            },
            ApiSelector {
                name: "other".into(),
                kind: SelectorType::Csel,
                description: None,
                expression: "path =^ \"/other/\"".into(),
            },
        ];
        let mut perms = PermissionSet::default();
        perms.push(
            Permission::parse("nexus:repository-content-selector:ep:*:r:read,browse").unwrap(),
        );
        let sels = granted_of(&all, &perms, "raw", "r", &["read"]);
        assert_eq!(sels.len(), 1);
        let filter = PathFilter::selected(sels);
        assert!(filter.keeps("raw", "/ep/a.txt"));
        assert!(!filter.keeps("raw", "/other/b.txt"));
        assert!(PathFilter::all().keeps("raw", "/other/b.txt"));
        assert!(granted_of(&all, &perms, "raw", "r", &["edit"]).is_empty());
        assert!(granted_of(&all, &perms, "raw", "other-repo", &["read"]).is_empty());
    }
}
