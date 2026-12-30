//! `GET|POST /v1/capabilities`, `PUT|DELETE /v1/capabilities/{id}` and
//! `GET /v1/capabilities/types` (REQ-NEXUS-SYSTEM-015, 016, 017, 040..042).
//!
//! Capabilities live in `nexus_capabilities` (migration 671, seeded with the
//! fresh-install set). The 17 offered capability types are defined in
//! `capability_types.json`; [`TYPE_META`] adds what the types endpoint does
//! not show: the `tags`, which types allow one instance only and the runtime
//! description. Fields of form type `password` are secrets: echoed by the
//! create call, read back as [`PLACEHOLDER`] afterwards, and a PUT sending
//! the placeholder keeps the stored value.
//!
//! Privileges come from `authz::ENDPOINTS` (`nexus:capabilities:*`).

use std::sync::OnceLock;

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, put},
    Router,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult, ValidationEntry};
use crate::compat::nexus::json;
use crate::compat::nexus::repos::store;
use crate::compat::nexus::ssrf;
use crate::compat::nexus::system::capability_effects as effects;
use crate::compat::nexus::system::status;
use crate::compat::nexus::system::webhooks;

pub const CAPABILITIES: &str = "/service/rest/v1/capabilities";
pub const CAPABILITY: &str = "/service/rest/v1/capabilities/{id}";
pub const TYPES: &str = "/service/rest/v1/capabilities/types";

/// What a listed secret property reads.
pub const PLACEHOLDER: &str = "#~NXRM~PLACEHOLDER~PASSWORD~#";
/// The one type that may exist many times.
const MULTI_INSTANCE: &str = "webhook.repository";
/// A Pro type Community answers with 404 instead of 400 (DEEP-INV-NEXUS-SYSTEM-010).
const NOT_FOUND_TYPE: &str = "firewall.audit";
/// Validation id of a webhook URL.
const URL_ID: &str = "Configuration.url";
const REPOSITORY_ID: &str = "RepositoryWebhookCapabilityConfiguration.repository";
const NO_REPOSITORY: &str = "must match an existing repository";
const HEALTHCHECK_TEXT: &str = "Health Check is disabled for all supported proxy repositories";

/// `(type, tag category)` of every offered type (`None` = `"tags":null`).
const TYPE_META: [(&str, Option<&str>); 17] = [
    ("baseurl", Some("Core")),
    ("node.identity", Some("Core")),
    ("scheduling.scheduler", Some("Scheduling")),
    ("webhook.global", Some("Webhook")),
    ("rapture.settings", Some("UI")),
    ("browse.trim", Some("Repository")),
    ("StorageSettings", Some("Core")),
    ("webhook.repository", Some("Webhook")),
    ("http.forwarded", Some("HTTP")),
    ("audit", Some("Audit")),
    ("customs3regions", Some("S3")),
    ("rapture.branding", Some("UI")),
    ("defaultrole", None),
    ("LegacyUrlCapability", Some("Core")),
    ("healthcheck", Some("Health Check")),
    ("OutreachManagementCapability", None),
    ("rutauth", Some("Security")),
];

/// The `/v1/capabilities/types` catalogue.
pub fn types() -> &'static [Value] {
    static T: OnceLock<Vec<Value>> = OnceLock::new();
    T.get_or_init(|| {
        serde_json::from_str(include_str!("capability_types.json"))
            .expect("capability_types.json is a JSON array")
    })
}

/// The type descriptor of `id`, if Community offers it.
pub fn type_of(id: &str) -> Option<&'static Value> {
    types().iter().find(|t| t["id"] == id)
}

fn type_name(ty: &str) -> String {
    type_of(ty)
        .and_then(|t| t["name"].as_str())
        .unwrap_or(ty)
        .to_string()
}

fn tags(ty: &str) -> Value {
    match TYPE_META.iter().find(|(t, _)| *t == ty) {
        Some((_, Some(cat))) => json!({ "Category": cat }),
        _ => Value::Null,
    }
}

/// The ids of the form fields of `ty` whose form type is `type_`.
fn fields_of_kind(ty: &str, kind: &str) -> Vec<String> {
    type_of(ty)
        .and_then(|t| t["formFields"].as_array())
        .map(|fields| {
            fields
                .iter()
                .filter(|f| f["type"] == kind)
                .filter_map(|f| f["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// A capability as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct Capability {
    pub id: String,
    pub ty: String,
    pub enabled: bool,
    pub notes: Option<String>,
    pub properties: Map<String, Value>,
}

/// What the capability is doing: `(active, state, stateDescription)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runtime {
    Active,
    Disabled,
    /// Enabled but unable to work (the reason is the state description).
    Passive(String),
}

/// The description of an enabled `LegacyUrlCapability` (REQ-NEXUS-REPOS-136).
pub const LEGACY_URL_DESCRIPTION: &str = "NXRM2 style urls enabled";

/// Facts the description and runtime state depend on.
#[derive(Debug, Default)]
pub struct Context {
    pub node_id: String,
    /// The repositories that exist (keys).
    pub repositories: Vec<String>,
}

impl Context {
    fn has_repository(&self, name: &str) -> bool {
        self.repositories
            .iter()
            .any(|r| r.eq_ignore_ascii_case(name))
    }
}

impl Capability {
    pub fn runtime(&self, ctx: &Context) -> Runtime {
        if !self.enabled {
            return Runtime::Disabled;
        }
        if self.ty == MULTI_INSTANCE {
            let repo = self.prop("repository").unwrap_or_default();
            if !ctx.has_repository(repo) {
                return Runtime::Passive(format!("Repository '{repo}' does not exist"));
            }
        }
        Runtime::Active
    }

    fn prop(&self, key: &str) -> Option<&str> {
        self.properties.get(key).and_then(Value::as_str)
    }

    /// `(description, status)` as Nexus renders them per type.
    fn description(&self, ctx: &Context) -> (Value, Value) {
        match self.ty.as_str() {
            "webhook.global" | "webhook.repository" => {
                let names = self
                    .prop("names")
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                (json!(names), Value::Null)
            }
            "node.identity" => (
                json!(ctx.node_id),
                json!(format!(
                    "<h4>Node ID</h4>\n<div>\n    <pre>{}</pre>\n</div>\n",
                    ctx.node_id
                )),
            ),
            "scheduling.scheduler" if self.enabled => (json!("Started"), Value::Null),
            "audit" | "http.forwarded" if self.enabled => (json!("Enabled"), Value::Null),
            "healthcheck" => (json!(HEALTHCHECK_TEXT), json!(HEALTHCHECK_TEXT)),
            "defaultrole" => (json!(self.prop("role")), Value::Null),
            "LegacyUrlCapability" if self.enabled => (json!(LEGACY_URL_DESCRIPTION), Value::Null),
            _ => (Value::Null, Value::Null),
        }
    }

    /// The CapabilityDTO; secrets masked unless `reveal`.
    pub fn dto(&self, ctx: &Context, reveal: bool) -> Value {
        let (active, state, state_description) = match self.runtime(ctx) {
            Runtime::Active => (true, "active", "Active".to_string()),
            Runtime::Disabled => (false, "disabled", "Disabled".to_string()),
            Runtime::Passive(why) => (false, "passive", why),
        };
        let mut properties = self.properties.clone();
        if !reveal {
            for secret in fields_of_kind(&self.ty, "password") {
                if let Some(v) = properties.get_mut(&secret) {
                    *v = json!(PLACEHOLDER);
                }
            }
        }
        let (description, status) = self.description(ctx);
        json!({
            "id": self.id,
            "type": self.ty,
            "typeName": type_name(&self.ty),
            "notes": self.notes,
            "enabled": self.enabled,
            "active": active,
            "error": false,
            "state": state,
            "stateDescription": state_description,
            "description": description,
            "status": status,
            "properties": properties,
            "tags": tags(&self.ty),
        })
    }
}

/// The POST/PUT body.
#[derive(Debug, Default, Deserialize)]
struct CapabilityInput {
    #[serde(rename = "type")]
    ty: Option<String>,
    enabled: Option<bool>,
    notes: Option<String>,
    #[serde(default)]
    properties: Option<Map<String, Value>>,
}

/// Nexus keeps properties as a string map: scalars become their text,
/// `null` drops the key.
fn string_properties(input: Option<Map<String, Value>>) -> Map<String, Value> {
    input
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| match v {
            Value::Null => None,
            Value::String(s) => Some((k, Value::String(s))),
            other => Some((k, Value::String(other.to_string()))),
        })
        .collect()
}

/// The secret (form type `password`) properties of `ty`.
pub fn secret_fields(ty: &str) -> Vec<String> {
    fields_of_kind(ty, "password")
}

/// A PUT sending the placeholder for a secret keeps the stored value.
fn keep_masked_secrets(ty: &str, props: &mut Map<String, Value>, stored: &Map<String, Value>) {
    for secret in fields_of_kind(ty, "password") {
        if props.get(&secret).and_then(Value::as_str) == Some(PLACEHOLDER) {
            match stored.get(&secret) {
                Some(v) => {
                    props.insert(secret, v.clone());
                }
                None => {
                    props.remove(&secret);
                }
            }
        }
    }
}

/// The type of a create: offered → the type; otherwise the generic fault.
fn offered_type(ty: Option<&str>) -> NexusResult<&'static Value> {
    match ty {
        Some(NOT_FOUND_TYPE) => Err(NexusError::siesta(StatusCode::NOT_FOUND)),
        Some(t) => type_of(t).ok_or_else(|| NexusError::siesta(StatusCode::BAD_REQUEST)),
        None => Err(NexusError::siesta(StatusCode::BAD_REQUEST)),
    }
}

fn single_instance_error(ty: &str) -> NexusError {
    NexusError::server_text(format!(
        "jakarta.validation.ValidationException: Only one capability of type '{}' can be created",
        type_name(ty)
    ))
}

/// Property validation that needs the network or the database: the SSRF
/// check of a webhook URL and the repository of a repository webhook.
async fn validate_properties(
    db: &StorePool,
    ty: &str,
    props: &Map<String, Value>,
) -> NexusResult<()> {
    if !ty.starts_with("webhook.") {
        return Ok(());
    }
    let mut entries = Vec::new();
    if ty == MULTI_INSTANCE {
        let repo = props
            .get("repository")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let exists = !repo.is_empty()
            && store::existing_name_ci(db, repo)
                .await
                .map_err(db_error)?
                .is_some();
        if !exists {
            entries.push(ValidationEntry::new(REPOSITORY_ID, NO_REPOSITORY));
        }
    }
    if let Some(url) = props.get("url").and_then(Value::as_str) {
        if let Err(block) = ssrf::check_host(db, url).await {
            entries.push(ValidationEntry::new(URL_ID, block.message()));
        }
    }
    if entries.is_empty() {
        Ok(())
    } else {
        Err(NexusError::validation_entries(entries))
    }
}

// ------------------------------------------------------------------ storage

type Row = (String, String, bool, Option<String>, Value);

fn from_row((id, ty, enabled, notes, properties): Row) -> Capability {
    let mut properties = match properties {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    map_secrets(&ty, &mut properties, crate::compat::nexus::sealed::open);
    Capability {
        id,
        ty,
        enabled,
        notes,
        properties,
    }
}

/// Apply `f` to the secret (form type `password`) properties of `ty`.
fn map_secrets(ty: &str, props: &mut Map<String, Value>, f: fn(&str) -> String) {
    for secret in fields_of_kind(ty, "password") {
        if let Some(Value::String(v)) = props.get_mut(&secret) {
            *v = f(v);
        }
    }
}

/// The stored form of `props`: secrets sealed.
fn sealed_properties(ty: &str, props: &Map<String, Value>) -> Value {
    let mut props = props.clone();
    map_secrets(ty, &mut props, crate::compat::nexus::sealed::seal);
    Value::Object(props)
}

/// Seal the secrets of rows written before sealing existed.
pub(crate) async fn reseal(db: &StorePool) -> Result<(), arsenal_store::Error> {
    for cap in list(db).await? {
        arsenal_store::query("UPDATE nexus_capabilities SET properties = $2 WHERE id = $1")
            .bind(&cap.id)
            .bind(sealed_properties(&cap.ty, &cap.properties))
            .execute(db)
            .await?;
    }
    Ok(())
}

pub async fn list(db: &StorePool) -> Result<Vec<Capability>, arsenal_store::Error> {
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT id, type, enabled, notes, properties FROM nexus_capabilities \
         ORDER BY created_at, id",
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(from_row).collect())
}

async fn find(db: &StorePool, id: &str) -> Result<Option<Capability>, arsenal_store::Error> {
    let row: Option<Row> = arsenal_store::query_as(
        "SELECT id, type, enabled, notes, properties FROM nexus_capabilities WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(row.map(from_row))
}

async fn count_of_type(db: &StorePool, ty: &str) -> Result<i64, arsenal_store::Error> {
    arsenal_store::query_scalar("SELECT COUNT(*) FROM nexus_capabilities WHERE type = $1")
        .bind(ty)
        .fetch_one(db)
        .await
}

async fn context(db: &StorePool) -> Result<Context, arsenal_store::Error> {
    Ok(Context {
        node_id: status::node_id(db).await?,
        repositories: arsenal_store::query_scalar(
            "SELECT key FROM repositories WHERE NOT starts_with(key, $1)",
        )
        .bind(crate::models::repository::DELETING_PREFIX)
        .fetch_all(db)
        .await?,
    })
}

fn db_error(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

// ----------------------------------------------------------------- handlers

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(CAPABILITIES, get(list_capabilities).post(create_capability))
        .route(TYPES, get(list_types))
        .route(CAPABILITY, put(update_capability).delete(delete_capability))
}

async fn list_types() -> Response {
    json::pretty(types())
}

async fn list_capabilities(State(state): State<SharedState>) -> NexusResult<Response> {
    let caps = list(&state.db).await.map_err(db_error)?;
    let ctx = context(&state.db).await.map_err(db_error)?;
    let body: Vec<Value> = caps.iter().map(|c| c.dto(&ctx, false)).collect();
    Ok(json::pretty(&body))
}

async fn create_capability(State(state): State<SharedState>, body: Bytes) -> NexusResult<Response> {
    let input: CapabilityInput = json::parse(&body)?;
    let descriptor = offered_type(input.ty.as_deref())?;
    let ty = descriptor["id"].as_str().unwrap_or_default().to_string();
    let properties = string_properties(input.properties);
    validate_properties(&state.db, &ty, &properties).await?;
    if ty != MULTI_INSTANCE && count_of_type(&state.db, &ty).await.map_err(db_error)? > 0 {
        return Err(single_instance_error(&ty));
    }
    let cap = Capability {
        id: uuid::Uuid::new_v4().to_string(),
        ty,
        enabled: input.enabled.unwrap_or(true),
        notes: input.notes,
        properties,
    };
    arsenal_store::query(
        "INSERT INTO nexus_capabilities (id, type, enabled, notes, properties) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&cap.id)
    .bind(&cap.ty)
    .bind(cap.enabled)
    .bind(&cap.notes)
    .bind(sealed_properties(&cap.ty, &cap.properties))
    .execute(&state.db)
    .await
    .map_err(db_error)?;
    effects::after_write(&state.db, &cap.ty, cap.enabled)
        .await
        .map_err(db_error)?;
    let ctx = context(&state.db).await.map_err(db_error)?;
    let active = cap.runtime(&ctx) == Runtime::Active;
    webhooks::audit_capability(&cap, active);
    Ok(json::pretty(&cap.dto(&ctx, true)))
}

async fn update_capability(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    body: Bytes,
) -> NexusResult<Response> {
    let Some(stored) = find(&state.db, &id).await.map_err(db_error)? else {
        return Err(NexusError::siesta(StatusCode::NOT_FOUND));
    };
    let input: CapabilityInput = json::parse(&body)?;
    let mut properties = string_properties(input.properties);
    keep_masked_secrets(&stored.ty, &mut properties, &stored.properties);
    validate_properties(&state.db, &stored.ty, &properties).await?;
    let enabled = input.enabled.unwrap_or(stored.enabled);
    arsenal_store::query(
        "UPDATE nexus_capabilities SET enabled = $2, notes = $3, properties = $4, \
         updated_at = NOW() WHERE id = $1",
    )
    .bind(&id)
    .bind(enabled)
    .bind(&input.notes)
    .bind(sealed_properties(&stored.ty, &properties))
    .execute(&state.db)
    .await
    .map_err(db_error)?;
    effects::after_write(&state.db, &stored.ty, enabled)
        .await
        .map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete_capability(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> NexusResult<Response> {
    let ty: Option<String> =
        arsenal_store::query_scalar("DELETE FROM nexus_capabilities WHERE id = $1 RETURNING type")
            .bind(&id)
            .fetch_optional(&state.db)
            .await
            .map_err(db_error)?;
    let Some(ty) = ty else {
        return Err(NexusError::siesta(StatusCode::NOT_FOUND));
    };
    effects::after_write(&state.db, &ty, false)
        .await
        .map_err(db_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn cap(ty: &str, enabled: bool, props: Value) -> Capability {
        Capability {
            id: "c1".into(),
            ty: ty.into(),
            enabled,
            notes: Some("n".into()),
            properties: props.as_object().cloned().unwrap_or_default(),
        }
    }

    #[test]
    fn catalogue_is_the_oracle_set_with_metadata() {
        let ids: Vec<&str> = types().iter().filter_map(|t| t["id"].as_str()).collect();
        assert_eq!(ids.len(), 17);
        for (ty, _) in TYPE_META {
            assert!(ids.contains(&ty), "{ty} has metadata but is not offered");
        }
        for t in types() {
            let keys: Vec<&String> = t.as_object().unwrap().keys().collect();
            assert_eq!(keys.len(), 4, "{t}");
            for f in t["formFields"].as_array().unwrap() {
                assert!(f["required"].is_boolean());
            }
        }
        let wr: Vec<&str> = type_of("webhook.repository").unwrap()["formFields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap())
            .collect();
        assert_eq!(wr, ["repository", "names", "url", "secret"]);
        assert_eq!(fields_of_kind("webhook.global", "password"), ["secret"]);
    }

    #[test]
    fn webhook_dto_masks_secret_unless_revealed() {
        let c = cap(
            "webhook.global",
            true,
            json!({"names":"repository,audit","url":"https://e/h","secret":"s3"}),
        );
        let ctx = Context::default();
        let shown = c.dto(&ctx, true);
        assert_eq!(shown["properties"]["secret"], "s3");
        assert_eq!(shown["typeName"], "Webhook: Global");
        assert_eq!(shown["description"], "repository, audit");
        assert_eq!(shown["tags"], json!({"Category":"Webhook"}));
        assert_eq!(shown["state"], "active");
        assert_eq!(shown.as_object().unwrap().len(), 13);
        let listed = c.dto(&ctx, false);
        assert_eq!(listed["properties"]["secret"], PLACEHOLDER);
    }

    #[test]
    fn disabled_and_passive_states() {
        let ctx = Context {
            node_id: "n".into(),
            repositories: vec!["Maven-Releases".into()],
        };
        let d = cap("defaultrole", false, json!({"role":"r"})).dto(&ctx, false);
        assert_eq!(
            (
                &d["active"],
                &d["state"],
                &d["stateDescription"],
                &d["tags"]
            ),
            (
                &json!(false),
                &json!("disabled"),
                &json!("Disabled"),
                &Value::Null
            )
        );
        let ok = cap(
            "webhook.repository",
            true,
            json!({"repository":"maven-releases"}),
        );
        assert_eq!(ok.runtime(&ctx), Runtime::Active);
        let gone = cap("webhook.repository", true, json!({"repository":"gone"})).dto(&ctx, false);
        assert_eq!(gone["state"], "passive");
        assert_eq!(gone["active"], false);
        assert_eq!(gone["stateDescription"], "Repository 'gone' does not exist");
        let node = cap("node.identity", true, json!({})).dto(&ctx, false);
        assert_eq!(node["description"], "n");
        assert_eq!(node["tags"], json!({"Category":"Core"}));
        let legacy = cap("LegacyUrlCapability", true, json!({})).dto(&ctx, false);
        assert_eq!(legacy["description"], LEGACY_URL_DESCRIPTION);
        let legacy_off = cap("LegacyUrlCapability", false, json!({})).dto(&ctx, false);
        assert_eq!(legacy_off["description"], Value::Null);
    }

    #[test]
    fn properties_become_strings_and_masked_secrets_are_kept() {
        let mut p = string_properties(Some(
            json!({"a":true,"b":3,"c":null,"secret":PLACEHOLDER})
                .as_object()
                .cloned()
                .unwrap(),
        ));
        assert_eq!(
            Value::Object(p.clone()),
            json!({"a":"true","b":"3","secret":PLACEHOLDER})
        );
        let stored = json!({"secret":"old"}).as_object().cloned().unwrap();
        keep_masked_secrets("webhook.global", &mut p, &stored);
        assert_eq!(p["secret"], "old");
        let mut q = json!({"secret":PLACEHOLDER}).as_object().cloned().unwrap();
        keep_masked_secrets("webhook.global", &mut q, &Map::new());
        assert!(q.get("secret").is_none());
    }

    #[test]
    fn type_errors_and_single_instance_text() {
        assert_eq!(
            offered_type(Some("no.such")).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            offered_type(Some("clm")).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            offered_type(Some("firewall.audit")).unwrap_err().status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            offered_type(None).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        assert!(offered_type(Some("rutauth")).is_ok());
        assert_eq!(
            single_instance_error("node.identity").status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(type_name("node.identity"), "Node: Identity");
    }
}
