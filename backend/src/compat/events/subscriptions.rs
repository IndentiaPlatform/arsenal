//! Event subscriptions: `POST|GET /event/api/v1/subscriptions` and
//! `GET|PUT|DELETE /event/api/v1/subscriptions/<key>` (REQ-PLATFORM-006..010,
//! REQ-INTEGRATIONS-002, 004, 011; the storage side of REQ-TF-107/108), and
//! secret rotation `PUT .../subscriptions/<key>/secrets/<name>` with a
//! `text/plain` body (REQ-INTEGRATIONS-005).
//!
//! A subscription is kept as the document the client sent, normalised
//! ([`normalize`]): defaults `debug:false`, `scope:"local"`, `enabled:true`;
//! `event_types` in the order given; `criteria` with sorted keys (a
//! `serde_json::Map` is ordered, and jsonb reads back the same set of keys).
//! Handler secrets never reach the document: the predefined handler's
//! `secret` reads back `""` plus `secret_configured`, a custom handler's
//! `secrets[]` by `name` only. The values are encrypted with
//! `services::webhook_secret_crypto` into `compat_event_subscription_secrets`
//! (migration 1100). A write that omits a secret value keeps the stored one,
//! so a read-modify-write does not wipe it.
//!
//! Validation (only `400`s with the `{"errors":[{message,status}]}` envelope):
//! key shape, a catalogue domain and its types, `project_key` naming an
//! existing project and only `support_projects` types, a non-empty handler
//! list with an `http(s)` URL whose host resolves, and for an **enabled**
//! subscription the artifact-family criteria fields and the existence of
//! `selectedBuilds`.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};

use super::catalogue;
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::bearer::BearerOnly;
use crate::compat::error::ArtifactoryError;
use crate::services::webhook_secret_crypto;

type ApiResult<T> = Result<T, ArtifactoryError>;

/// The subscription routes.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/event/api/v1/subscriptions", get(list).post(create))
        .route(
            "/event/api/v1/subscriptions/{key}",
            get(get_one).put(replace).delete(remove),
        )
        .route(
            "/event/api/v1/subscriptions/{key}/secrets/{name}",
            axum::routing::put(rotate_secret),
        )
}

// ------------------------------------------------------------ pure model ----

/// The six artifact-family criteria fields (REQ-INTEGRATIONS-002).
pub const ARTIFACT_CRITERIA: [&str; 6] = [
    "anyRemote",
    "repoKeys",
    "anyFederated",
    "includePatterns",
    "excludePatterns",
    "anyLocal",
];

/// How long resolving a handler host may take at create time.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);

/// One handler secret, as it is stored: the handler's position, the secret
/// name (`""` for the predefined handler's `secret`) and the value, absent
/// when the write did not send one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretInput {
    pub handler_index: i32,
    pub name: String,
    pub value: Option<String>,
}

/// A validated subscription, ready to store.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub key: String,
    pub domain: String,
    pub event_types: Vec<String>,
    pub enabled: bool,
    pub project_key: Option<String>,
    /// The stored document, secrets removed. `secret_configured` of a
    /// predefined handler is set by [`set_secret_flags`] once the stored
    /// secrets are known.
    pub document: Value,
    pub secrets: Vec<SecretInput>,
    /// Handler URLs, to resolve before storing.
    pub urls: Vec<String>,
    /// `selectedBuilds` to check (enabled build subscriptions only).
    pub builds: Vec<String>,
}

fn invalid(message: impl std::fmt::Display) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!("invalid input: {message}"))
}

/// Subscription not found (`404`), the text of REQ-INTEGRATIONS-005.
pub fn not_found(key: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("subscription with key '{key}' was not found"))
}

/// `^[A-Za-z][A-Za-z0-9_-]+$` (REQ-PLATFORM-010).
pub fn valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && key.len() >= 2
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_artifact_family(domain: &str) -> bool {
    matches!(domain, "artifact" | "artifact_property" | "docker")
}

/// Whether release_bundle_v2 `criteria` select anything: `anyReleaseBundle:
/// true` or a non-empty `selectedReleaseBundles` object mapping each bundle
/// name to its list of repository keys (REQ-LIFECYCLE-056). A malformed map
/// is refused whether or not the subscription is enabled.
pub fn release_bundle_criteria(criteria: &Map<String, Value>) -> ApiResult<bool> {
    let any = criteria
        .get("anyReleaseBundle")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let selected = match criteria.get("selectedReleaseBundles") {
        // An empty list selects nothing, like an empty object: the event
        // service accepts it next to `anyReleaseBundle` (REQ-INTEGRATIONS-004).
        None | Some(Value::Null) => false,
        Some(Value::Array(a)) if a.is_empty() => false,
        Some(Value::Object(m)) => {
            if m.values().any(|v| !v.is_array()) {
                return Err(invalid(
                    "selectedReleaseBundles values must be lists of repository keys",
                ));
            }
            !m.is_empty()
        }
        Some(_) => return Err(invalid("selectedReleaseBundles must be an object")),
    };
    Ok(any || selected)
}

/// The criteria check of an enabled artifact-family subscription: the first
/// field (in key order) outside [`ARTIFACT_CRITERIA`] is named.
pub fn check_artifact_criteria(criteria: &Map<String, Value>) -> ApiResult<()> {
    match criteria
        .keys()
        .find(|k| !ARTIFACT_CRITERIA.contains(&k.as_str()))
    {
        None => Ok(()),
        Some(field) => Err(invalid(format!(
            "Misleading criteria structure. Reason: unrecognized field \"{field}\". \
             Only the fields from the following list are allowed: {}",
            ARTIFACT_CRITERIA.join(", ")
        ))),
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The shape every event type must have (REQ-PLATFORM-048).
pub const EVENT_TYPE_PATTERN: &str = "^[a-z][a-z_0-9]+$";

/// Whether `t` matches [`EVENT_TYPE_PATTERN`].
pub fn well_formed_event_type(t: &str) -> bool {
    let mut chars = t.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && t.len() >= 2
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The event types: strings, at least one, each well-formed (checked for
/// all before any is looked up, REQ-PLATFORM-048), each in the domain, each
/// project-capable when the subscription has a project.
fn check_event_types(
    domain: &str,
    types: Option<&Value>,
    with_project: bool,
) -> ApiResult<Vec<String>> {
    let raw = types
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("event_filter.event_types must be a list"))?;
    if raw.is_empty() {
        return Err(invalid("event_filter.event_types must not be empty"));
    }
    let names = raw
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<&str>>>()
        .ok_or_else(|| invalid("event_filter.event_types must be strings"))?;
    if let Some(n) = names.iter().position(|t| !well_formed_event_type(t)) {
        return Err(invalid(format!(
            "event type #{} must match: {EVENT_TYPE_PATTERN}",
            n + 1
        )));
    }
    let mut out = Vec::with_capacity(raw.len());
    for t in names {
        let ty = catalogue::event_type(domain, t)
            .ok_or_else(|| invalid(format!("event type \"{t}\" isn't supported by the domain")))?;
        if with_project && !ty.support_projects {
            return Err(invalid(format!(
                "event type \"{t}\" isn't supported for projects"
            )));
        }
        out.push(t.to_string());
    }
    Ok(out)
}

/// A handler as stored, its secrets split off. `index` is its position.
fn normalize_handler(
    index: i32,
    handler: &Value,
    secrets: &mut Vec<SecretInput>,
) -> ApiResult<(Value, String)> {
    let mut h = handler
        .as_object()
        .cloned()
        .ok_or_else(|| invalid("handlers must be objects"))?;
    let url = h
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| invalid("handler url must not be blank"))?
        .to_string();
    let handler_type = h
        .get("handler_type")
        .and_then(Value::as_str)
        .unwrap_or("webhook")
        .to_string();
    match handler_type.as_str() {
        "webhook" => {
            let value = h
                .remove("secret")
                .and_then(|v| v.as_str().map(str::to_string))
                .filter(|s| !s.is_empty());
            secrets.push(SecretInput {
                handler_index: index,
                name: String::new(),
                value,
            });
            h.insert("secret".into(), json!(""));
            // `use_secret_for_signing` only when sent: the Terraform provider
            // omits it and reads a default back as drift (REQ-TF-107).
        }
        "custom-webhook" => {
            let mut names = BTreeSet::new();
            let mut listed = Vec::new();
            for s in h
                .remove("secrets")
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default()
            {
                let name = s
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.is_empty())
                    .ok_or_else(|| invalid("handler secret name must not be blank"))?;
                if !names.insert(name.to_string()) {
                    return Err(invalid(format!("duplicate secret name \"{name}\"")));
                }
                let value = s
                    .get("value")
                    .and_then(Value::as_str)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string);
                secrets.push(SecretInput {
                    handler_index: index,
                    name: name.to_string(),
                    value,
                });
                listed.push(json!({ "name": name }));
            }
            h.insert("secrets".into(), Value::Array(listed));
        }
        other => {
            return Err(invalid(format!(
                "handler type \"{other}\" is not supported"
            )))
        }
    }
    h.insert("handler_type".into(), json!(handler_type));
    h.insert("url".into(), json!(url));
    Ok((Value::Object(h), url))
}

/// Validate and normalise a subscription body. `path_key` is the key of a
/// `PUT` (it wins over the body's).
pub fn normalize(body: &Value, path_key: Option<&str>) -> ApiResult<Draft> {
    let mut doc = body
        .as_object()
        .cloned()
        .ok_or_else(|| invalid("the subscription must be a JSON object"))?;
    let key = match path_key {
        Some(k) => k.to_string(),
        None => doc
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    };
    if !valid_key(&key) {
        return Err(invalid(format!(
            "key \"{key}\" must start with a letter and contain only letters, digits, '_' and '-'"
        )));
    }
    let enabled = match doc.get("enabled") {
        None | Some(Value::Null) => true,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| invalid("enabled must be a boolean"))?,
    };
    let project_key = doc
        .get("project_key")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
        .map(str::to_string);

    let filter = doc
        .get("event_filter")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| invalid("event_filter is required"))?;
    let domain = filter
        .get("domain")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if catalogue::domain(&domain).is_none() {
        return Err(invalid(format!("domain with id '{domain}' was not found")));
    }
    let event_types = check_event_types(&domain, filter.get("event_types"), project_key.is_some())?;
    let criteria = match filter.get("criteria") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err(invalid("event_filter.criteria must be an object")),
    };
    let mut builds = Vec::new();
    if enabled && is_artifact_family(&domain) {
        check_artifact_criteria(&criteria)?;
    }
    if enabled && domain == "build" {
        builds = strings(criteria.get("selectedBuilds"));
    }
    if domain == "release_bundle_v2" && !release_bundle_criteria(&criteria)? && enabled {
        return Err(invalid("bundles criteria cannot be empty"));
    }

    let handlers = doc
        .get("handlers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if handlers.is_empty() {
        return Err(invalid("handlers must not be empty"));
    }
    let mut secrets = Vec::new();
    let mut urls = Vec::new();
    let mut stored = Vec::with_capacity(handlers.len());
    for (i, h) in handlers.iter().enumerate() {
        let (h, url) = normalize_handler(i as i32, h, &mut secrets)?;
        stored.push(h);
        urls.push(url);
    }

    doc.insert("key".into(), json!(key));
    doc.insert("enabled".into(), json!(enabled));
    doc.entry("debug").or_insert(json!(false));
    doc.entry("scope").or_insert(json!("local"));
    match &project_key {
        Some(p) => doc.insert("project_key".into(), json!(p)),
        None => doc.remove("project_key"),
    };
    let mut filter = filter;
    filter.insert("domain".into(), json!(domain));
    filter.insert("event_types".into(), json!(event_types));
    filter.insert("criteria".into(), Value::Object(criteria));
    doc.insert("event_filter".into(), Value::Object(filter));
    doc.insert("handlers".into(), Value::Array(stored));

    Ok(Draft {
        key,
        domain,
        event_types,
        enabled,
        project_key,
        document: Value::Object(doc),
        secrets,
        urls,
        builds,
    })
}

/// Fill in the values a write omitted from the stored ones (same handler
/// and name). Secrets the write no longer lists are dropped.
pub fn merge_secrets(
    new: &[SecretInput],
    stored: &HashMap<(i32, String), Vec<u8>>,
) -> Vec<(i32, String, SecretValue)> {
    new.iter()
        .filter_map(|s| {
            let v = match &s.value {
                Some(v) => SecretValue::Plain(v.clone()),
                None => {
                    SecretValue::Encrypted(stored.get(&(s.handler_index, s.name.clone()))?.clone())
                }
            };
            Some((s.handler_index, s.name.clone(), v))
        })
        .collect()
}

/// A secret to write: a new plaintext value or a kept ciphertext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretValue {
    Plain(String),
    Encrypted(Vec<u8>),
}

/// Set `secret_configured` on every predefined handler of `document`.
pub fn set_secret_flags(document: &mut Value, configured: &BTreeSet<i32>) {
    let Some(handlers) = document.get_mut("handlers").and_then(Value::as_array_mut) else {
        return;
    };
    for (i, h) in handlers.iter_mut().enumerate() {
        if h.get("handler_type").and_then(Value::as_str) == Some("webhook") {
            h["secret_configured"] = json!(configured.contains(&(i as i32)));
        }
    }
}

/// `http`/`https` with a host.
pub fn parse_handler_url(url: &str) -> ApiResult<(String, u16)> {
    let bad = || invalid(format!("handler url \"{url}\" is not a valid http(s) URL"));
    let parsed = url::Url::parse(url).map_err(|_| bad())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(bad());
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(bad)?;
    let port = parsed.port_or_known_default().ok_or_else(bad)?;
    Ok((host.trim_matches(['[', ']']).to_string(), port))
}

/// The handler host must resolve (REQ-PLATFORM-010). Where the address may
/// be reached is the delivery's SSRF guard's decision, not this check's.
async fn check_resolvable(url: &str) -> ApiResult<()> {
    let (host, port) = parse_handler_url(url)?;
    let lookup = tokio::time::timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host((host, port))).await;
    let resolved = match lookup {
        Ok(Ok(mut addrs)) => addrs.next().is_some(),
        _ => false,
    };
    match resolved {
        true => Ok(()),
        false => Err(invalid(format!(
            "handler url \"{url}\" does not resolve to an address"
        ))),
    }
}

/// `Content-Type: text/plain` (any parameters) is the only body a secret
/// rotation takes (REQ-INTEGRATIONS-005).
pub fn is_text_plain(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("text/plain"))
}

/// The handlers of `document` that declare a secret called `name` (custom
/// handlers' `secrets[].name`; the predefined handler's unnamed `secret`
/// cannot be rotated by name).
pub fn handlers_declaring(document: &Value, name: &str) -> Vec<i32> {
    if name.is_empty() {
        return Vec::new();
    }
    document
        .get("handlers")
        .and_then(Value::as_array)
        .map(|hs| {
            hs.iter()
                .enumerate()
                .filter(|(_, h)| {
                    h.get("secrets")
                        .and_then(Value::as_array)
                        .is_some_and(|ss| {
                            ss.iter()
                                .any(|s| s.get("name").and_then(Value::as_str) == Some(name))
                        })
                })
                .map(|(i, _)| i as i32)
                .collect()
        })
        .unwrap_or_default()
}

/// The `415` of a rotation with another content type.
fn requires_text_plain() -> ArtifactoryError {
    ArtifactoryError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Requires text/plain")
}

// ------------------------------------------------------------- database ----

fn db_error(e: arsenal_store::Error) -> ArtifactoryError {
    tracing::error!(error = %e, "compat event subscription query failed");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

fn crypto_error(e: webhook_secret_crypto::WebhookSecretError) -> ArtifactoryError {
    tracing::error!(error = %e, "compat event subscription secret encryption failed");
    ArtifactoryError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Webhook secret encryption is not configured",
    )
}

/// The database-backed checks: project and builds exist, URLs resolve.
async fn check_references(state: &SharedState, d: &Draft) -> ApiResult<()> {
    if let Some(p) = &d.project_key {
        let found: Option<i32> =
            arsenal_store::query_scalar("SELECT 1 FROM projects WHERE key = $1")
                .bind(p)
                .fetch_optional(&state.db)
                .await
                .map_err(db_error)?;
        if found.is_none() {
            // The event service's text (REQ-LIFECYCLE-051), not Access's.
            return Err(invalid(format!("project {p} does not exist")));
        }
    }
    if !d.builds.is_empty() {
        let known: Vec<String> = arsenal_store::query_scalar(
            "SELECT DISTINCT name FROM compat_build_info WHERE name = ANY($1) \
             UNION SELECT DISTINCT name FROM builds WHERE name = ANY($1)",
        )
        .bind(&d.builds)
        .fetch_all(&state.db)
        .await
        .map_err(db_error)?;
        let missing: Vec<&str> = d
            .builds
            .iter()
            .filter(|b| !known.contains(b))
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            return Err(invalid(format!(
                "The following builds do not exist: {}",
                missing.join(", ")
            )));
        }
    }
    let own = super::deliver::own_listener(&state.config.bind_address);
    let external = crate::api::extractors::trusted_external_url();
    for u in &d.urls {
        // A URL on the backend itself is delivered over its own listener;
        // any other gets the outbound SSRF check the delivery applies, when
        // it is saved (review 2026-12-06, finding 13).
        let on_self = own.is_some_and(|own| {
            url::Url::parse(u)
                .is_ok_and(|p| super::deliver::self_route(&p, own, external).is_some())
        });
        if !on_self {
            crate::api::validation::validate_outbound_webhook_url(u, "url")
                .map_err(|e| invalid(format!("handler url \"{u}\" is not allowed: {e}")))?;
        }
        check_resolvable(u).await?;
    }
    Ok(())
}

async fn stored_secrets(
    tx: &mut arsenal_store::StoreConnection,
    key: &str,
) -> ApiResult<HashMap<(i32, String), Vec<u8>>> {
    let rows: Vec<(i32, String, Vec<u8>)> = arsenal_store::query_as(
        "SELECT handler_index, name, secret_encrypted FROM compat_event_subscription_secrets \
          WHERE subscription_key = $1",
    )
    .bind(key)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_error)?;
    Ok(rows.into_iter().map(|(i, n, v)| ((i, n), v)).collect())
}

/// Replace the subscription's secrets; returns the handlers whose
/// predefined `secret` is configured.
async fn write_secrets(
    tx: &mut arsenal_store::StoreConnection,
    key: &str,
    secrets: Vec<(i32, String, SecretValue)>,
) -> ApiResult<BTreeSet<i32>> {
    arsenal_store::query(
        "DELETE FROM compat_event_subscription_secrets WHERE subscription_key = $1",
    )
    .bind(key)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    let mut predefined = BTreeSet::new();
    for (index, name, value) in secrets {
        let cipher = match value {
            SecretValue::Plain(p) => {
                webhook_secret_crypto::encrypt_secret(&p).map_err(crypto_error)?
            }
            SecretValue::Encrypted(c) => c,
        };
        arsenal_store::query(
            "INSERT INTO compat_event_subscription_secrets \
               (subscription_key, handler_index, name, secret_encrypted) VALUES ($1, $2, $3, $4)",
        )
        .bind(key)
        .bind(index)
        .bind(&name)
        .bind(cipher)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
        if name.is_empty() {
            predefined.insert(index);
        }
    }
    Ok(predefined)
}

/// Store `d` (insert, or update when `replace`); returns the document as
/// read back, or `None` when the key is taken (insert) or missing (update).
async fn store(
    state: &SharedState,
    mut d: Draft,
    replace: bool,
    by: Option<uuid::Uuid>,
) -> ApiResult<Option<Value>> {
    let mut tx = state.db.begin().await.map_err(db_error)?;
    let stored = if replace {
        let exists: Option<i32> = arsenal_store::query_scalar(
            "SELECT 1 FROM compat_event_subscriptions WHERE key = $1 FOR UPDATE",
        )
        .bind(&d.key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_error)?;
        if exists.is_none() {
            return Ok(None);
        }
        stored_secrets(&mut tx, &d.key).await?
    } else {
        let inserted: Option<i32> = arsenal_store::query_scalar(
            "INSERT INTO compat_event_subscriptions \
               (key, domain, event_types, enabled, project_key, document, created_by) \
             VALUES ($1, $2, $3, $4, $5, '{}'::jsonb, $6) ON CONFLICT (key) DO NOTHING RETURNING 1",
        )
        .bind(&d.key)
        .bind(&d.domain)
        .bind(&d.event_types)
        .bind(d.enabled)
        .bind(&d.project_key)
        .bind(by)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_error)?;
        if inserted.is_none() {
            return Ok(None);
        }
        HashMap::new()
    };
    let configured = write_secrets(&mut tx, &d.key, merge_secrets(&d.secrets, &stored)).await?;
    set_secret_flags(&mut d.document, &configured);
    arsenal_store::query(
        "UPDATE compat_event_subscriptions SET domain = $2, event_types = $3, enabled = $4, \
                project_key = $5, document = $6, updated_at = NOW() WHERE key = $1",
    )
    .bind(&d.key)
    .bind(&d.domain)
    .bind(&d.event_types)
    .bind(d.enabled)
    .bind(&d.project_key)
    .bind(&d.document)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    Ok(Some(d.document))
}

async fn load(state: &SharedState, key: &str) -> ApiResult<Value> {
    arsenal_store::query_scalar("SELECT document FROM compat_event_subscriptions WHERE key = $1")
        .bind(key)
        .fetch_optional(&state.db)
        .await
        .map_err(db_error)?
        .ok_or_else(|| not_found(key))
}

// ------------------------------------------------------------- handlers ----

/// The admin audit row of a subscription write (review m16, A4).
async fn audit(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    op: &str,
    key: &str,
) {
    crate::compat::platform::audit_admin_write(
        state,
        user,
        "compat.platform.event_subscriptions",
        json!({ "op": op, "subscription": key }),
    )
    .await;
}

fn parse_body(body: &[u8]) -> ApiResult<Value> {
    serde_json::from_slice(body).map_err(|e| invalid(format!("malformed JSON: {e}")))
}

async fn list(
    _: BearerOnly,
    _: CompatAdmin,
    State(state): State<SharedState>,
) -> ApiResult<Json<Value>> {
    // An admin listing is never narrowed, `?project_key=` included
    // (REQ-INTEGRATIONS-004).
    let docs: Vec<Value> = arsenal_store::query_scalar(
        "SELECT document FROM compat_event_subscriptions ORDER BY created_at, key",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_error)?;
    Ok(Json(Value::Array(docs)))
}

async fn create(
    _: BearerOnly,
    CompatAdmin(user): CompatAdmin,
    State(state): State<SharedState>,
    body: axum::body::Bytes,
) -> ApiResult<Response> {
    let d = normalize(&parse_body(&body)?, None)?;
    check_references(&state, &d).await?;
    let key = d.key.clone();
    match store(&state, d, false, Some(user.user_id)).await? {
        Some(doc) => {
            audit(&state, &user, "create", &key).await;
            Ok((StatusCode::CREATED, Json(doc)).into_response())
        }
        None => Err(ArtifactoryError::new(
            StatusCode::CONFLICT,
            format!("subscription with key '{key}' already exists"),
        )),
    }
}

async fn get_one(
    _: BearerOnly,
    _: CompatAdmin,
    State(state): State<SharedState>,
    Path(key): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(load(&state, &key).await?))
}

async fn replace(
    _: BearerOnly,
    CompatAdmin(user): CompatAdmin,
    State(state): State<SharedState>,
    Path(key): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<StatusCode> {
    let d = normalize(&parse_body(&body)?, Some(&key))?;
    check_references(&state, &d).await?;
    match store(&state, d, true, Some(user.user_id)).await? {
        Some(_) => {
            audit(&state, &user, "replace", &key).await;
            Ok(StatusCode::NO_CONTENT)
        }
        None => Err(not_found(&key)),
    }
}

async fn remove(
    _: BearerOnly,
    CompatAdmin(user): CompatAdmin,
    State(state): State<SharedState>,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let done = arsenal_store::query("DELETE FROM compat_event_subscriptions WHERE key = $1")
        .bind(&key)
        .execute(&state.db)
        .await
        .map_err(db_error)?;
    if done.rows_affected() == 0 {
        return Err(not_found(&key));
    }
    audit(&state, &user, "delete", &key).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Replace the value of secret `name` of subscription `key` in every
/// handler that declares it. `Ok(false)`: the subscription does not exist.
async fn rotate(state: &SharedState, key: &str, name: &str, value: &str) -> ApiResult<bool> {
    let mut tx = state.db.begin().await.map_err(db_error)?;
    let document: Option<Value> = arsenal_store::query_scalar(
        "SELECT document FROM compat_event_subscriptions WHERE key = $1 FOR UPDATE",
    )
    .bind(key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?;
    let Some(document) = document else {
        return Ok(false);
    };
    let handlers = handlers_declaring(&document, name);
    if handlers.is_empty() {
        return Err(invalid("unknown secret"));
    }
    let cipher = webhook_secret_crypto::encrypt_secret(value).map_err(crypto_error)?;
    for index in handlers {
        arsenal_store::query(
            "INSERT INTO compat_event_subscription_secrets \
               (subscription_key, handler_index, name, secret_encrypted) VALUES ($1, $2, $3, $4) \
             ON CONFLICT (subscription_key, handler_index, name) \
             DO UPDATE SET secret_encrypted = EXCLUDED.secret_encrypted, updated_at = NOW()",
        )
        .bind(key)
        .bind(index)
        .bind(name)
        .bind(&cipher)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    }
    arsenal_store::query("UPDATE compat_event_subscriptions SET updated_at = NOW() WHERE key = $1")
        .bind(key)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    Ok(true)
}

/// `PUT /event/api/v1/subscriptions/<key>/secrets/<name>` with the new
/// value as a `text/plain` body (REQ-INTEGRATIONS-005).
async fn rotate_secret(
    _: BearerOnly,
    CompatAdmin(user): CompatAdmin,
    State(state): State<SharedState>,
    Path((key, name)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult<StatusCode> {
    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    if !is_text_plain(content_type) {
        return Err(requires_text_plain());
    }
    let value =
        std::str::from_utf8(&body).map_err(|_| invalid("secret value is not UTF-8 text"))?;
    match rotate(&state, &key, &name, value).await? {
        true => {
            audit(&state, &user, &format!("rotate_secret:{name}"), &key).await;
            Ok(StatusCode::NO_CONTENT)
        }
        false => Err(not_found(&key)),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn predefined(key: &str, enabled: bool, criteria: Value) -> Value {
        json!({
            "key": key, "enabled": enabled,
            "event_filter": {"domain": "artifact", "event_types": ["moved", "deployed"], "criteria": criteria},
            "handlers": [{"handler_type": "webhook", "url": "https://example.com/h",
                          "secret": "s3cr3t", "use_secret_for_signing": true,
                          "custom_http_headers": [{"name": "X-Ep", "value": "v1"}]}]
        })
    }

    fn message(e: ArtifactoryError) -> (u16, String) {
        (e.status.as_u16(), e.messages[0].clone())
    }

    fn with_filter(key: &str, enabled: bool, domain: &str, types: Value, criteria: Value) -> Value {
        let mut v = predefined(key, enabled, criteria);
        v["event_filter"]["domain"] = json!(domain);
        v["event_filter"]["event_types"] = types;
        v
    }

    #[test]
    fn malformed_event_types_are_refused_before_lookup() {
        // REQ-PLATFORM-048: a well-formed unknown type is "isn't supported",
        // a type not matching the pattern "#<n> must match" whatever comes
        // before it.
        let f = json!({"anyLocal": true});
        let unknown = with_filter(
            "kd",
            true,
            "docker",
            json!(["pushed", "ep_bogus"]),
            f.clone(),
        );
        assert!(message(normalize(&unknown, None).unwrap_err())
            .1
            .contains("isn't supported by the domain"));
        let bad = with_filter(
            "kd",
            true,
            "docker",
            json!(["ep_bogus", "Ep-Bad"]),
            f.clone(),
        );
        assert_eq!(
            message(normalize(&bad, None).unwrap_err()),
            (
                400,
                format!("invalid input: event type #2 must match: {EVENT_TYPE_PATTERN}")
            )
        );
        let ok = with_filter("kd", true, "docker", json!(["pushed", "deleted"]), f);
        assert_eq!(
            normalize(&ok, None).unwrap().event_types,
            ["pushed", "deleted"]
        );
        assert!(well_formed_event_type("a1_b"));
        for t in ["a", "A1", "1a", "a-b", "aB", ""] {
            assert!(!well_formed_event_type(t), "{t}");
        }
    }

    #[test]
    fn release_bundle_v2_criteria_must_select_bundles_when_enabled() {
        // REQ-LIFECYCLE-056.
        let t = json!(["release_bundle_v2_completed"]);
        let sub = |enabled, c: Value| with_filter("kr", enabled, "release_bundle_v2", t.clone(), c);
        assert_eq!(
            message(normalize(&sub(true, json!({})), None).unwrap_err()),
            (
                400,
                "invalid input: bundles criteria cannot be empty".into()
            )
        );
        assert!(normalize(&sub(false, json!({})), None).is_ok());
        let none = json!({"anyReleaseBundle": false, "selectedReleaseBundles": {}});
        assert!(normalize(&sub(true, none), None).is_err());
        assert!(normalize(&sub(true, json!({"anyReleaseBundle": true})), None).is_ok());
        // REQ-INTEGRATIONS-004: an empty list selects nothing, beside `any`.
        let any_empty_list = json!({"anyReleaseBundle": true, "selectedReleaseBundles": []});
        assert!(normalize(&sub(true, any_empty_list), None).is_ok());
        let empty_list = json!({"anyReleaseBundle": false, "selectedReleaseBundles": []});
        assert!(normalize(&sub(true, empty_list), None).is_err());
        let map = json!({"selectedReleaseBundles": {"rb": ["release-bundles-v2"]}});
        let d = normalize(&sub(true, map), None).unwrap();
        assert_eq!(
            d.document["event_filter"]["criteria"]["selectedReleaseBundles"]["rb"],
            json!(["release-bundles-v2"])
        );
        // A malformed map is refused even on a disabled subscription.
        for bad in [
            json!({"selectedReleaseBundles": ["rb"]}),
            json!({"selectedReleaseBundles": {"rb": "release-bundles-v2"}}),
        ] {
            assert_eq!(normalize(&sub(false, bad), None).unwrap_err().status, 400);
        }
    }

    #[test]
    fn keys_follow_the_pattern() {
        assert!(valid_key("ab"));
        assert!(valid_key("a_b-C9"));
        assert!(!valid_key("a"));
        assert!(!valid_key("1ab"));
        assert!(!valid_key("a.b"));
        assert!(!valid_key(""));
    }

    #[test]
    fn defaults_order_and_sorted_criteria() {
        let d = normalize(
            &predefined(
                "k1",
                true,
                json!({"repoKeys": [], "anyLocal": true, "excludePatterns": []}),
            ),
            None,
        )
        .unwrap();
        assert_eq!(d.event_types, ["moved", "deployed"]);
        assert_eq!(d.document["debug"], false);
        assert_eq!(d.document["scope"], "local");
        assert_eq!(
            d.document["event_filter"]["event_types"],
            json!(["moved", "deployed"])
        );
        let keys: Vec<_> = d.document["event_filter"]["criteria"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(keys, ["anyLocal", "excludePatterns", "repoKeys"]);
        assert!(d.document.get("project_key").is_none());
        assert!(d.enabled);
    }

    #[test]
    fn predefined_secret_is_masked() {
        let mut d = normalize(&predefined("k1", false, json!({})), None).unwrap();
        let h = &d.document["handlers"][0];
        assert_eq!(h["secret"], "");
        assert_eq!(h["use_secret_for_signing"], true);
        let mut bare = predefined("kb", false, json!({}));
        bare["handlers"][0]
            .as_object_mut()
            .unwrap()
            .remove("use_secret_for_signing");
        let b = normalize(&bare, None).unwrap();
        assert!(b.document["handlers"][0]
            .get("use_secret_for_signing")
            .is_none());
        assert_eq!(h["custom_http_headers"][0]["value"], "v1");
        assert_eq!(
            d.secrets,
            [SecretInput {
                handler_index: 0,
                name: String::new(),
                value: Some("s3cr3t".into())
            }]
        );
        assert!(!d.document.to_string().contains("s3cr3t"));
        set_secret_flags(&mut d.document, &BTreeSet::from([0]));
        assert_eq!(d.document["handlers"][0]["secret_configured"], true);
        set_secret_flags(&mut d.document, &BTreeSet::new());
        assert_eq!(d.document["handlers"][0]["secret_configured"], false);
    }

    #[test]
    fn custom_secrets_read_back_by_name() {
        let body = json!({
            "key": "kc", "enabled": true,
            "event_filter": {"domain": "artifact", "event_types": ["deployed"], "criteria": {"anyLocal": true}},
            "handlers": [{"handler_type": "custom-webhook", "url": "https://example.com/h", "method": "PUT",
                          "payload": "{{ json .data }}",
                          "secrets": [{"name": "tok", "value": "hidden"}, {"name": "b"}],
                          "http_headers": [{"name": "Authorization", "value": "Bearer {{.secrets.tok}}"}]}]
        });
        let d = normalize(&body, None).unwrap();
        let h = &d.document["handlers"][0];
        assert_eq!(h["secrets"], json!([{"name": "tok"}, {"name": "b"}]));
        assert_eq!(h["payload"], "{{ json .data }}");
        assert_eq!(h["method"], "PUT");
        assert!(!d.document.to_string().contains("hidden"));
        assert_eq!(d.secrets[0].value.as_deref(), Some("hidden"));
        assert_eq!(d.secrets[1].value, None);
        let mut dup = body.clone();
        dup["handlers"][0]["secrets"] = json!([{"name": "a"}, {"name": "a"}]);
        assert_eq!(normalize(&dup, None).unwrap_err().status, 400);
    }

    #[test]
    fn enabled_criteria_are_camel_case_only() {
        let snake = json!({"any_local": true, "repo_keys": []});
        // disabled: stored as given
        let d = normalize(&predefined("kk", false, snake.clone()), None).unwrap();
        assert_eq!(d.document["event_filter"]["criteria"], snake);
        // enabled: the first unknown field is named, the six allowed listed
        let (status, msg) = message(normalize(&predefined("kk", true, snake), None).unwrap_err());
        assert_eq!(status, 400);
        assert!(msg.starts_with(
            "invalid input: Misleading criteria structure. Reason: unrecognized field \"any_local\". \
             Only the fields from the following list are allowed: "
        ));
        let mut listed: Vec<_> = msg.rsplit(": ").next().unwrap().split(", ").collect();
        listed.sort_unstable();
        assert_eq!(
            listed,
            [
                "anyFederated",
                "anyLocal",
                "anyRemote",
                "excludePatterns",
                "includePatterns",
                "repoKeys"
            ]
        );
    }

    #[test]
    fn domains_and_types_are_checked() {
        let mut b = predefined("kk", false, json!({}));
        b["event_filter"]["domain"] = json!("artifact_property");
        assert_eq!(
            message(normalize(&b, None).unwrap_err()),
            (
                400,
                "invalid input: event type \"moved\" isn't supported by the domain".into()
            )
        );
        b["event_filter"]["domain"] = json!("nosuch");
        assert_eq!(
            message(normalize(&b, None).unwrap_err()).1,
            "invalid input: domain with id 'nosuch' was not found"
        );
        let mut empty = predefined("kk", false, json!({}));
        empty["event_filter"]["event_types"] = json!([]);
        assert!(normalize(&empty, None).is_err());
    }

    #[test]
    fn project_scope_needs_project_capable_types() {
        let user = json!({
            "key": "ku", "enabled": false, "project_key": "p1",
            "event_filter": {"domain": "user", "event_types": ["locked"], "criteria": {}},
            "handlers": [{"handler_type": "webhook", "url": "https://example.com/h"}]
        });
        assert_eq!(
            message(normalize(&user, None).unwrap_err()).1,
            "invalid input: event type \"locked\" isn't supported for projects"
        );
        let mut art = predefined("ka", false, json!({}));
        art["project_key"] = json!("p1");
        let d = normalize(&art, None).unwrap();
        assert_eq!(d.project_key.as_deref(), Some("p1"));
        assert_eq!(d.document["project_key"], "p1");
        let mut no_project = user.clone();
        no_project.as_object_mut().unwrap().remove("project_key");
        let d = normalize(&no_project, None).unwrap();
        assert_eq!(d.document["event_filter"]["criteria"], json!({}));
        assert_eq!(d.document["handlers"][0]["secret"], "");
    }

    #[test]
    fn handlers_key_and_shape_are_required() {
        let mut b = predefined("kk", false, json!({}));
        b["handlers"] = json!([]);
        assert!(normalize(&b, None).is_err());
        b["handlers"] = json!([{"handler_type": "webhook", "url": " "}]);
        assert!(normalize(&b, None).is_err());
        b["handlers"] = json!([{"handler_type": "carrier-pigeon", "url": "https://x"}]);
        assert!(normalize(&b, None).is_err());
        assert!(normalize(&predefined("1bad", false, json!({})), None).is_err());
        assert!(normalize(&json!([]), None).is_err());
        let mut bad = predefined("kk", false, json!({}));
        bad["event_filter"]["criteria"] = json!([]);
        assert!(normalize(&bad, None).is_err());
        bad["event_filter"] = json!(null);
        assert!(normalize(&bad, None).is_err());
        let mut en = predefined("kk", false, json!({}));
        en["enabled"] = json!("yes");
        assert!(normalize(&en, None).is_err());
    }

    #[test]
    fn the_path_key_wins_on_put() {
        let d = normalize(&predefined("body", false, json!({})), Some("path")).unwrap();
        assert_eq!(d.key, "path");
        assert_eq!(d.document["key"], "path");
    }

    #[test]
    fn enabled_build_subscriptions_check_selected_builds() {
        let b = |enabled| {
            json!({
                "key": "kb", "enabled": enabled,
                "event_filter": {"domain": "build", "event_types": ["uploaded"],
                                 "criteria": {"anyBuild": false, "selectedBuilds": ["b1"]}},
                "handlers": [{"handler_type": "webhook", "url": "https://example.com/h"}]
            })
        };
        assert_eq!(normalize(&b(true), None).unwrap().builds, ["b1"]);
        assert!(normalize(&b(false), None).unwrap().builds.is_empty());
    }

    #[test]
    fn omitted_secret_values_keep_the_stored_ones() {
        let stored = HashMap::from([((0, "tok".to_string()), vec![1u8, 2])]);
        let new = vec![
            SecretInput {
                handler_index: 0,
                name: "tok".into(),
                value: None,
            },
            SecretInput {
                handler_index: 0,
                name: "fresh".into(),
                value: Some("v".into()),
            },
            SecretInput {
                handler_index: 0,
                name: "unset".into(),
                value: None,
            },
        ];
        assert_eq!(
            merge_secrets(&new, &stored),
            [
                (0, "tok".into(), SecretValue::Encrypted(vec![1, 2])),
                (0, "fresh".into(), SecretValue::Plain("v".into())),
            ]
        );
    }

    #[test]
    fn handler_urls_must_be_http() {
        assert_eq!(
            parse_handler_url("https://example.com/x").unwrap(),
            ("example.com".into(), 443)
        );
        assert_eq!(
            parse_handler_url("http://127.0.0.1:8680/a").unwrap(),
            ("127.0.0.1".into(), 8680)
        );
        assert_eq!(parse_handler_url("http://[::1]/a").unwrap().0, "::1");
        assert!(parse_handler_url("ftp://example.com").is_err());
        assert!(parse_handler_url("not a url").is_err());
    }

    #[tokio::test]
    async fn literal_addresses_resolve_and_invalid_hosts_do_not() {
        assert!(check_resolvable("http://127.0.0.1:1/x").await.is_ok());
        assert!(check_resolvable("https://ep-no-such-host.invalid/hook")
            .await
            .is_err());
    }

    #[test]
    fn not_found_text() {
        assert_eq!(
            message(not_found("k")),
            (404, "subscription with key 'k' was not found".into())
        );
    }

    /// Create, conflict, read-back, update keeping an omitted secret, delete.
    #[tokio::test]
    async fn store_round_trip() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let state = crate::api::handlers::test_db_helpers::build_state(
            db.clone(),
            dir.path().to_str().unwrap(),
        );
        let key = format!("sub_{}", uuid::Uuid::new_v4().simple());
        let body = json!({
            "key": key, "enabled": false, "description": "one",
            "event_filter": {"domain": "artifact", "event_types": ["deployed"], "criteria": {"anyLocal": true}},
            "handlers": [{"handler_type": "custom-webhook", "url": "https://example.com/h",
                          "secrets": [{"name": "tok"}]}]
        });
        let doc = store(&state, normalize(&body, None).unwrap(), false, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(doc["handlers"][0]["secrets"], json!([{"name": "tok"}]));
        assert!(store(&state, normalize(&body, None).unwrap(), false, None)
            .await
            .unwrap()
            .is_none());
        // a stored secret survives an update that omits its value
        arsenal_store::query(
            "INSERT INTO compat_event_subscription_secrets (subscription_key, handler_index, name, secret_encrypted) \
             VALUES ($1, 0, 'tok', '\\x0102')",
        )
        .bind(&key)
        .execute(&db)
        .await
        .unwrap();
        let mut changed = body.clone();
        changed["description"] = json!("two");
        changed["enabled"] = json!(true);
        assert!(
            store(&state, normalize(&changed, Some(&key)).unwrap(), true, None)
                .await
                .unwrap()
                .is_some()
        );
        let read = load(&state, &key).await.unwrap();
        assert_eq!(read["description"], "two");
        assert_eq!(read["enabled"], true);
        let kept: Vec<u8> = arsenal_store::query_scalar(
            "SELECT secret_encrypted FROM compat_event_subscription_secrets WHERE subscription_key = $1",
        )
        .bind(&key)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(kept, [1, 2]);
        let enabled: bool = arsenal_store::query_scalar(
            "SELECT enabled FROM compat_event_subscriptions WHERE key = $1",
        )
        .bind(&key)
        .fetch_one(&db)
        .await
        .unwrap();
        assert!(enabled);
        // update of an unknown key
        assert!(store(
            &state,
            normalize(&body, Some("nosuch_sub_x")).unwrap(),
            true,
            None
        )
        .await
        .unwrap()
        .is_none());
        arsenal_store::query("DELETE FROM compat_event_subscriptions WHERE key = $1")
            .bind(&key)
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(load(&state, &key).await.unwrap_err().status, 404);
    }

    #[test]
    fn rotation_takes_text_plain_only() {
        assert!(is_text_plain(Some("text/plain")));
        assert!(is_text_plain(Some("Text/Plain; charset=utf-8")));
        assert!(!is_text_plain(Some("application/json")));
        assert!(!is_text_plain(Some("text/plainx")));
        assert!(!is_text_plain(None));
        assert_eq!(
            message(requires_text_plain()),
            (415, "Requires text/plain".into())
        );
    }

    #[test]
    fn rotation_finds_the_declaring_handlers() {
        let doc = json!({"handlers": [
            {"handler_type": "webhook", "url": "https://a", "secret": ""},
            {"handler_type": "custom-webhook", "url": "https://b", "secrets": [{"name": "tok"}, {"name": "x"}]},
            {"handler_type": "custom-webhook", "url": "https://c", "secrets": [{"name": "tok"}]}
        ]});
        assert_eq!(handlers_declaring(&doc, "tok"), vec![1, 2]);
        assert_eq!(handlers_declaring(&doc, "x"), vec![1]);
        assert!(handlers_declaring(&doc, "nosuch").is_empty());
        assert!(handlers_declaring(&doc, "").is_empty());
        assert_eq!(
            message(invalid("unknown secret")),
            (400, "invalid input: unknown secret".into())
        );
    }

    /// Rotate a declared secret, refuse an unknown name, miss an unknown key.
    #[tokio::test]
    async fn rotate_round_trip() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        if webhook_secret_crypto::encrypt_secret("probe").is_err() {
            return; // no AK_WEBHOOK_SECRET_KEY in this environment
        }
        let dir = tempfile::tempdir().unwrap();
        let state = crate::api::handlers::test_db_helpers::build_state(
            db.clone(),
            dir.path().to_str().unwrap(),
        );
        let key = format!("rot_{}", uuid::Uuid::new_v4().simple());
        let body = json!({
            "key": key, "enabled": false,
            "event_filter": {"domain": "artifact", "event_types": ["deployed"], "criteria": {"anyLocal": true}},
            "handlers": [{"handler_type": "custom-webhook", "url": "https://example.com/h",
                          "secrets": [{"name": "tok"}]}]
        });
        store(&state, normalize(&body, None).unwrap(), false, None)
            .await
            .unwrap()
            .unwrap();
        assert!(rotate(&state, &key, "tok", "second").await.unwrap());
        let cipher: Vec<u8> = arsenal_store::query_scalar(
            "SELECT secret_encrypted FROM compat_event_subscription_secrets \
              WHERE subscription_key = $1 AND handler_index = 0 AND name = 'tok'",
        )
        .bind(&key)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(
            webhook_secret_crypto::decrypt_secret(&cipher).unwrap(),
            "second"
        );
        let e = rotate(&state, &key, "nosuch", "x").await.unwrap_err();
        assert_eq!(message(e), (400, "invalid input: unknown secret".into()));
        assert!(!rotate(&state, "nosuch_rot_x", "tok", "x").await.unwrap());
        assert!(!load(&state, &key)
            .await
            .unwrap()
            .to_string()
            .contains("second"));
        arsenal_store::query("DELETE FROM compat_event_subscriptions WHERE key = $1")
            .bind(&key)
            .execute(&db)
            .await
            .unwrap();
    }
}
