//! Routing rules (N2.5, REQ-NEXUS-REPOS-024..028, 129):
//! `/service/rest/v1/routing-rules[/{name}]`, the `routingRuleName`
//! references of proxy repositories, and the check the content layer runs
//! before a proxy request leaves for the remote.
//!
//! The fork has no routing rules, so they live in `nexus_routing_rules`
//! (migration 604). A proxy references a rule by name in its
//! `nexus_repo_config` document; a rename rewrites those references in the
//! same transaction, so an assignment follows its rule as on Nexus (which
//! keys it by id). The beta routes are aliases (`beta.rs`).

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json as nexus_json;
use crate::models::repository::DELETING_PREFIX;

use super::cleanup::db_err;
use super::cleanup_select;

pub const ROUTING_RULES: &str = "/service/rest/v1/routing-rules";

/// The privilege every routing rule endpoint requires (administrators).
const PERMISSION: &str = "nexus:*";

const MODE_CLASS: &str = "org.sonatype.nexus.repository.routing.RoutingMode";
const MODES: &[&str] = &["ALLOW", "BLOCK"];

const NON_EMPTY: &str = "A non-empty value must be specified";
const NON_NULL: &str = "A non-null value must be specified";
const NAME_RULE: &str = "Only letters, digits, underscores(_), hyphens(-), and dots(.) are allowed and may not start with underscore or dot.";
const NAME_TAKEN: &str = "A rule with the same name already exists. Name must be unique.";
const NO_MATCHERS: &str = "At least one rule must be specified";

/// The body and status reason of a request a routing rule refuses.
pub const BLOCKED: &str = "Routing rules block the requested item from this repository";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(ROUTING_RULES, get(list).post(create))
        .route(
            &format!("{ROUTING_RULES}/{{name}}"),
            get(get_one).put(update).delete(delete),
        )
}

/// A stored or validated rule.
#[derive(Debug, Clone, PartialEq, Eq, arsenal_store::FromRow)]
pub struct Rule {
    pub name: String,
    pub description: String,
    pub mode: String,
    pub matchers: Vec<String>,
}

impl Rule {
    pub fn render(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "mode": self.mode,
            "matchers": self.matchers,
        })
    }

    /// Whether the rule refuses `path` (the request path below the
    /// repository, with its leading `/`). Matchers must match the whole
    /// path; BLOCK refuses a match, ALLOW refuses everything else.
    pub fn blocks(&self, path: &str) -> bool {
        let matched = self.matchers.iter().any(|m| {
            cleanup_select::compile(m)
                .map(|re| re.is_match(path))
                .unwrap_or(false)
        });
        if self.mode == "ALLOW" {
            !matched
        } else {
            matched
        }
    }
}

/// `^[A-Za-z0-9-][A-Za-z0-9_.-]*$` (Nexus's name pattern).
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() || c == '-' => chars.all(ok),
        _ => false,
    }
}

/// Validate a create/update body (`taken`: the name belongs to another
/// rule). A `mode` outside the enum is Jackson's error, reported alone;
/// the bean violations follow in field order.
pub fn parse_request(body: &Map<String, Value>, taken: bool) -> NexusResult<Rule> {
    let mode = body.get("mode").filter(|m| !m.is_null());
    if let Some(m) = mode {
        let text = m
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| m.to_string());
        if !MODES.contains(&text.as_str()) {
            return Err(NexusError::validation([(
                "mode",
                nexus_json::enum_error(MODE_CLASS, MODES, &text),
            )]));
        }
    }
    let mut v = nexus_json::Violations::new("");
    let name = body.get("name").and_then(Value::as_str).unwrap_or_default();
    if name.is_empty() {
        v.add("name", NON_EMPTY);
    } else if !valid_name(name) {
        v.add("name", NAME_RULE);
    } else if taken {
        v.add("name", NAME_TAKEN);
    }
    let description = body.get("description").and_then(Value::as_str);
    if description.is_none() {
        v.add("description", NON_NULL);
    }
    let mode = mode.and_then(Value::as_str).unwrap_or_default();
    if mode.is_empty() {
        v.add("mode", NON_EMPTY);
    }
    let matchers: Vec<String> = body
        .get("matchers")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|m| {
                    m.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| m.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    if matchers.is_empty() {
        v.add("matchers", NO_MATCHERS);
    }
    for (i, m) in matchers.iter().enumerate() {
        if let Err(e) = cleanup_select::compile(m) {
            v.add(&format!("matchers[{i}]"), format!("Invalid regex: {e}"));
        }
    }
    v.finish()?;
    Ok(Rule {
        name: name.to_string(),
        description: description.unwrap_or_default().to_string(),
        mode: mode.to_string(),
        matchers,
    })
}

fn not_found(name: &str) -> NexusError {
    NexusError::star(
        StatusCode::NOT_FOUND,
        format!("Did not find a routing rule with the name '{name}'"),
    )
}

/// The in-use refusal (the oracle keeps "repositories" for N = 1).
pub fn in_use_error(count: i64) -> NexusError {
    NexusError::star(
        StatusCode::BAD_REQUEST,
        format!("Routing rule is still in use by {count} repositories."),
    )
}

// ------------------------------------------------------------------ storage

pub async fn load(db: &StorePool, name: &str) -> Result<Option<Rule>, arsenal_store::Error> {
    arsenal_store::query_as::<_, Rule>(
        "SELECT name, description, mode, matchers FROM nexus_routing_rules WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(db)
    .await
}

async fn load_all(db: &StorePool) -> Result<Vec<Rule>, arsenal_store::Error> {
    arsenal_store::query_as::<_, Rule>(
        "SELECT name, description, mode, matchers FROM nexus_routing_rules ORDER BY name",
    )
    .fetch_all(db)
    .await
}

async fn exists(db: &StorePool, name: &str) -> Result<bool, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM nexus_routing_rules WHERE name = $1)",
    )
    .bind(name)
    .fetch_one(db)
    .await
}

/// Live repositories whose document references `name`.
async fn users(db: &StorePool, name: &str) -> Result<i64, arsenal_store::Error> {
    arsenal_store::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM nexus_repo_config c JOIN repositories r ON r.id = c.repository_id \
         WHERE c.document->>'routingRuleName' = $1 AND NOT starts_with(r.key, $2)",
    )
    .bind(name)
    .bind(DELETING_PREFIX)
    .fetch_one(db)
    .await
}

async fn insert(db: &StorePool, r: &Rule) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "INSERT INTO nexus_routing_rules (name, description, mode, matchers) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&r.name)
    .bind(&r.description)
    .bind(&r.mode)
    .bind(&r.matchers)
    .execute(db)
    .await?;
    Ok(())
}

/// Replace rule `old` by `r` (possibly renamed), moving its references.
async fn replace(db: &StorePool, old: &str, r: &Rule) -> Result<(), arsenal_store::Error> {
    let mut tx = db.begin().await?;
    arsenal_store::query(
        "UPDATE nexus_routing_rules SET name = $2, description = $3, mode = $4, \
         matchers = $5, updated_at = NOW() WHERE name = $1",
    )
    .bind(old)
    .bind(&r.name)
    .bind(&r.description)
    .bind(&r.mode)
    .bind(&r.matchers)
    .execute(&mut *tx)
    .await?;
    if old != r.name {
        arsenal_store::query(
            "UPDATE nexus_repo_config SET document = jsonb_set(document, '{routingRuleName}', \
             to_jsonb($2::text)) WHERE document->>'routingRuleName' = $1",
        )
        .bind(old)
        .bind(&r.name)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

// ------------------------------------------------------------- repositories

/// Fold the legacy `routingRule` alias into `routingRuleName` (the alias
/// reads back as `routingRuleName`).
pub fn normalize(body: &mut Map<String, Value>) {
    if let Some(legacy) = body.remove("routingRule") {
        if !body.contains_key("routingRuleName") {
            body.insert("routingRuleName".into(), legacy);
        }
    }
}

/// The rule a repository body names, if any (null clears it).
pub fn referenced(body: &Map<String, Value>) -> Option<&str> {
    body.get("routingRuleName")
        .or_else(|| body.get("routingRule"))
        .and_then(Value::as_str)
}

/// 400 "Routing rule '<n>' does not exist." for a reference to no rule.
pub async fn check_reference(db: &StorePool, body: &Map<String, Value>) -> NexusResult<()> {
    match referenced(body) {
        Some(n) if !exists(db, n).await.map_err(db_err)? => Err(NexusError::star(
            StatusCode::BAD_REQUEST,
            format!("Routing rule '{n}' does not exist."),
        )),
        _ => Ok(()),
    }
}

/// The rule assigned to the proxy `repository` (exact key), if any.
pub async fn rule_of_proxy(
    db: &StorePool,
    repository: &str,
) -> Result<Option<Rule>, arsenal_store::Error> {
    arsenal_store::query_as::<_, Rule>(
        "SELECT g.name, g.description, g.mode, g.matchers FROM nexus_routing_rules g \
         JOIN nexus_repo_config c ON c.document->>'routingRuleName' = g.name \
         JOIN repositories r ON r.id = c.repository_id \
         WHERE r.key = $1 AND c.nexus_type = 'proxy'",
    )
    .bind(repository)
    .fetch_optional(db)
    .await
}

/// The content-path check (REQ-NEXUS-REPOS-027): the 403 a proxy's rule
/// gives `path` (below the repository, leading `/`), before any remote
/// fetch. `None` lets the request through.
pub async fn gate(db: &StorePool, repository: &str, path: &str) -> Option<Response> {
    let rule = rule_of_proxy(db, repository).await.ok()??;
    rule.blocks(path).then(blocked_response)
}

/// `403 Routing rules block ...` with that text as body and status reason.
pub fn blocked_response() -> Response {
    let mut resp = NexusError::plain(StatusCode::FORBIDDEN, BLOCKED).into_response();
    resp.extensions_mut()
        .insert(hyper::ext::ReasonPhrase::from_static(BLOCKED.as_bytes()));
    resp
}

// ----------------------------------------------------------------- handlers

async fn require(authz: &Authz, user: &NexusUser, uri: &Uri) -> Result<(), Response> {
    authz
        .require(
            &NexusPrincipal::User(user.0.clone()),
            PERMISSION,
            uri.path(),
        )
        .await
}

fn respond(r: NexusResult<Response>) -> Response {
    r.unwrap_or_else(IntoResponse::into_response)
}

async fn list(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, &uri).await {
        return r;
    }
    respond(
        async {
            let all = load_all(&state.db).await.map_err(db_err)?;
            Ok(Json(all.iter().map(Rule::render).collect::<Vec<_>>()).into_response())
        }
        .await,
    )
}

async fn get_one(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, &uri).await {
        return r;
    }
    respond(
        async {
            match load(&state.db, &name).await.map_err(db_err)? {
                Some(r) => Ok(Json(r.render()).into_response()),
                None => Err(not_found(&name)),
            }
        }
        .await,
    )
}

async fn create(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Err(r) = require(&authz, &user, &uri).await {
        return r;
    }
    respond(
        async {
            let body: Map<String, Value> = nexus_json::parse(&body)?;
            let taken = match body.get("name").and_then(Value::as_str) {
                Some(n) if !n.is_empty() => exists(&state.db, n).await.map_err(db_err)?,
                _ => false,
            };
            let rule = parse_request(&body, taken)?;
            insert(&state.db, &rule).await.map_err(db_err)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

async fn update(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Err(r) = require(&authz, &user, &uri).await {
        return r;
    }
    respond(
        async {
            if load(&state.db, &name).await.map_err(db_err)?.is_none() {
                return Err(not_found(&name));
            }
            let body: Map<String, Value> = nexus_json::parse(&body)?;
            let taken = match body.get("name").and_then(Value::as_str) {
                Some(n) if !n.is_empty() && n != name => {
                    exists(&state.db, n).await.map_err(db_err)?
                }
                _ => false,
            };
            let rule = parse_request(&body, taken)?;
            replace(&state.db, &name, &rule).await.map_err(db_err)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

async fn delete(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = require(&authz, &user, &uri).await {
        return r;
    }
    respond(
        async {
            if !exists(&state.db, &name).await.map_err(db_err)? {
                return Err(not_found(&name));
            }
            let n = users(&state.db, &name).await.map_err(db_err)?;
            if n > 0 {
                return Err(in_use_error(n));
            }
            arsenal_store::query("DELETE FROM nexus_routing_rules WHERE name = $1")
                .bind(&name)
                .execute(&state.db)
                .await
                .map_err(db_err)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        .await,
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn entries(e: NexusError) -> Vec<(String, String)> {
        e.into_entries()
            .into_iter()
            .map(|e| (e.id, e.message))
            .collect()
    }

    fn rule(mode: &str, matchers: &[&str]) -> Rule {
        Rule {
            name: "r".into(),
            description: String::new(),
            mode: mode.into(),
            matchers: matchers.iter().map(|m| m.to_string()).collect(),
        }
    }

    #[test]
    fn names() {
        for ok in ["a", "A.b-c_d", "-x", "9"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", "_a", ".a", "a b", "a/b", "é"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn valid_request_parses() {
        let r = parse_request(
            &obj(json!({"name":"r","description":"","mode":"BLOCK","matchers":["^/a/.*","x"]})),
            false,
        )
        .unwrap();
        assert_eq!(r.matchers, vec!["^/a/.*", "x"]);
        assert_eq!(r.render()["description"], json!(""));
    }

    #[test]
    fn mode_enum_error_is_alone() {
        let e = parse_request(
            &obj(json!({"name":"_x","mode":"MAYBE","matchers":[]})),
            false,
        )
        .unwrap_err();
        let got = entries(e);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "mode");
        assert!(got[0].1.contains("RoutingMode` from String \"MAYBE\""));
        assert!(got[0].1.ends_with("[ALLOW, BLOCK]"));
    }

    #[test]
    fn violations_in_field_order() {
        let e = parse_request(
            &obj(json!({"name":"bad name","mode":"BLOCK","matchers":[]})),
            false,
        )
        .unwrap_err();
        assert_eq!(
            entries(e),
            vec![
                ("name".into(), NAME_RULE.into()),
                ("description".into(), NON_NULL.into()),
                ("matchers".into(), NO_MATCHERS.into()),
            ]
        );
        let e = parse_request(&obj(json!({"description":"","matchers":["x"]})), false).unwrap_err();
        assert_eq!(
            entries(e),
            vec![
                ("name".into(), NON_EMPTY.into()),
                ("mode".into(), NON_EMPTY.into()),
            ]
        );
        let e = parse_request(
            &obj(json!({"name":"r","description":null,"mode":"BLOCK","matchers":["x"]})),
            true,
        )
        .unwrap_err();
        assert_eq!(
            entries(e),
            vec![
                ("name".into(), NAME_TAKEN.into()),
                ("description".into(), NON_NULL.into()),
            ]
        );
    }

    #[test]
    fn invalid_regex_has_the_java_text() {
        let e = parse_request(
            &obj(json!({"name":"r","description":"","mode":"BLOCK","matchers":["ok","(unclosed"]})),
            false,
        )
        .unwrap_err();
        assert_eq!(
            entries(e),
            vec![(
                "matchers[1]".into(),
                "Invalid regex: Unclosed group near index 9\n(unclosed".into()
            )]
        );
    }

    #[test]
    fn enforcement_matches_the_whole_path() {
        let block = rule("BLOCK", &["^/secret/.*"]);
        assert!(block.blocks("/secret/x.txt"));
        assert!(!block.blocks("/public/x.txt"));
        assert!(!rule("BLOCK", &["secret"]).blocks("/secret/x.txt"));
        let allow = rule("ALLOW", &["^/pub/.*", "^/also/.*"]);
        assert!(allow.blocks("/secret/x.txt"));
        assert!(!allow.blocks("/pub/x.txt"));
        assert!(!allow.blocks("/also/y"));
    }

    #[test]
    fn legacy_alias_folds_into_routing_rule_name() {
        let mut b = obj(json!({"routingRule":"r"}));
        assert_eq!(referenced(&b), Some("r"));
        normalize(&mut b);
        assert_eq!(b, obj(json!({"routingRuleName":"r"})));
        let mut b = obj(json!({"routingRuleName":null,"routingRule":"r"}));
        normalize(&mut b);
        assert_eq!(b, obj(json!({"routingRuleName":null})));
        assert_eq!(referenced(&b), None);
    }

    #[test]
    fn errors_have_the_oracle_texts() {
        let e = in_use_error(1);
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        let e = not_found("x");
        assert_eq!(e.status(), StatusCode::NOT_FOUND);
        let r = blocked_response();
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert!(r.extensions().get::<hyper::ext::ReasonPhrase>().is_some());
    }
}
