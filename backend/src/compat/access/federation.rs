//! Plan task 7.3 (REQ-ACCESS-050): Access federation reads.
//!
//! - `GET /access/api/v1/system/federation`: `{"targets":[...]}`, the
//!   registered federation targets (kept in `system_settings`
//!   [`TARGETS_KEY`] as `{"targets":[{name,url,...}]}`; empty until one is
//!   registered).
//! - `GET .../system/federation/<name>`: that target, or `404` "Server
//!   \"<name>\" not found".
//! - `POST .../system/federation/validate_server` (`{"url"}`): the URL must
//!   pass the outbound (anti-SSRF) URL check and answer
//!   `GET <url>/api/v1/system/ping` with a `2xx` through the SSRF-guarded
//!   client; anything else is `400`. Nothing is stored.
//!
//! Plan task 11.4 (REQ-FEDERATION-012): Access federation writes.
//!
//! - `POST .../system/federation` (`{"name","url"}`): both must be non-empty
//!   strings, else `400` "Body must contain federation new member name and
//!   url". The URL must pass the outbound URL policy and answer the ping
//!   (as `validate_server`), else `400`; a taken name is `409`. Only then is
//!   the target stored (`201`).
//! - `PATCH .../<name>` (`{"url"}`): unknown `404` "Server \"<n>\" not
//!   found. Update aborted"; a new URL is validated the same way.
//! - `DELETE .../<name>`: unknown `404` "Couldn't delete. server <n> is not
//!   found", else `204`.
//! - `PUT .../<name>/full_broadcast`: this deployment never syncs Access
//!   data to a target, so the call has no effect: `204` for a registered
//!   target, `304` for an unknown one.
//!
//! All routes are admin only. Writes take a transaction-scoped advisory
//! lock so two concurrent writes never lose one another, and each one
//! leaves a native audit row.

use std::time::Duration;

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post, put},
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::AccessError;
use crate::services::audit_service::{
    audit_fire_and_forget, AuditAction, AuditEntry, ResourceType,
};

use super::common::require_admin;

/// The `system_settings` key of the federation target list.
pub const TARGETS_KEY: &str = "compat.access.federation";

const FED: &str = "/access/api/v1/system/federation";

/// How long `validate_server` waits for the remote ping.
const PING_TIMEOUT: Duration = Duration::from_secs(5);

/// The routes of plan task 7.3.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(FED, get(list).post(create))
        .route(&format!("{FED}/validate_server"), post(validate_server))
        .route(
            &format!("{FED}/{{name}}"),
            get(get_one).patch(update).delete(remove),
        )
        .route(
            &format!("{FED}/{{name}}/full_broadcast"),
            put(full_broadcast),
        )
}

fn internal(e: impl std::fmt::Display) -> AccessError {
    AccessError::internal(e)
}

/// The stored targets (an array; a missing or malformed row is empty).
pub async fn load_targets(db: &StorePool) -> Result<Vec<Value>, AccessError> {
    let v =
        arsenal_store::query_scalar::<_, Value>("SELECT value FROM system_settings WHERE key = $1")
            .bind(TARGETS_KEY)
            .fetch_optional(db)
            .await
            .map_err(internal)?;
    Ok(targets_of(v.as_ref()))
}

/// The `targets` array of a stored document.
pub fn targets_of(doc: Option<&Value>) -> Vec<Value> {
    doc.and_then(|d| d.get("targets"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The target called `name` (case-sensitive, as names are stored).
pub fn find_target<'a>(targets: &'a [Value], name: &str) -> Option<&'a Value> {
    targets
        .iter()
        .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
}

/// The `404` of an unknown target.
pub fn not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Server \"{name}\" not found"),
    )
}

async fn list(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    Ok(Json(json!({ "targets": load_targets(&state.db).await? })))
}

async fn get_one(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(name): Path<String>,
) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    let targets = load_targets(&state.db).await?;
    find_target(&targets, &name)
        .cloned()
        .map(Json)
        .ok_or_else(|| not_found(&name))
}

/// The `url` of a `validate_server` body, checked against the outbound
/// URL policy. `400` when missing, not a string, or refused.
pub fn server_url(body: &Value) -> Result<String, AccessError> {
    let url = body
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| AccessError::new(StatusCode::BAD_REQUEST, "Body must contain url"))?;
    crate::api::validation::validate_outbound_url(url, "Federation server URL")
        .map_err(|e| AccessError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
    if crate::compat::federation::members::has_userinfo(url) {
        return Err(AccessError::new(
            StatusCode::BAD_REQUEST,
            crate::compat::federation::members::USERINFO_REFUSED,
        ));
    }
    Ok(url.to_owned())
}

/// The ping URL of an Access base URL (`<url>/api/v1/system/ping`).
pub fn ping_url(base: &str) -> Option<String> {
    crate::compat::federation::members::rebased_url(base, false, "api/v1/system/ping")
}

fn unreachable(url: &str) -> AccessError {
    AccessError::new(
        StatusCode::BAD_REQUEST,
        format!("Server {url} is unreachable"),
    )
}

async fn validate_server(
    CompatUser(user): CompatUser,
    body: axum::body::Bytes,
) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    let body: Value = serde_json::from_slice(&body)
        .map_err(|_| AccessError::new(StatusCode::BAD_REQUEST, "Malformed JSON body"))?;
    let url = server_url(&body)?;
    ensure_reachable(&url).await?;
    Ok(Json(json!({ "url": url, "valid": true })))
}

/// `GET <url>/api/v1/system/ping` must answer `2xx` through the
/// SSRF-guarded client; otherwise `400` "Server <url> is unreachable".
async fn ensure_reachable(url: &str) -> Result<(), AccessError> {
    let client = crate::services::http_client::base_client_builder()
        .timeout(PING_TIMEOUT)
        .build()
        .map_err(internal)?;
    let Some(ping) = ping_url(url) else {
        return Err(unreachable(url));
    };
    match client.get(ping).send().await {
        Ok(resp) if resp.status().is_success() => Ok(()),
        _ => Err(unreachable(url)),
    }
}

fn parse_body(body: &[u8]) -> Result<Value, AccessError> {
    serde_json::from_slice(body)
        .map_err(|_| AccessError::new(StatusCode::BAD_REQUEST, "Malformed JSON body"))
}

/// The `{name, url}` of a registration, both non-empty strings.
pub fn new_member(body: &Value) -> Result<(String, String), AccessError> {
    let field = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    match (field("name"), field("url")) {
        (Some(name), Some(url)) => Ok((name, url)),
        _ => Err(AccessError::new(
            StatusCode::BAD_REQUEST,
            "Body must contain federation new member name and url",
        )),
    }
}

/// The `404` of a `PATCH` on an unknown target.
pub fn update_not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Server \"{name}\" not found. Update aborted"),
    )
}

/// The `404` of a `DELETE` on an unknown target.
pub fn delete_not_found(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Couldn't delete. server {name} is not found"),
    )
}

/// Lock the target list for the rest of `tx` and read it.
async fn lock_targets(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
) -> Result<Vec<Value>, AccessError> {
    arsenal_store::query("SELECT registry_tx_lease(hashtext($1))")
        .bind(TARGETS_KEY)
        .execute(&mut **tx)
        .await
        .map_err(internal)?;
    let v =
        arsenal_store::query_scalar::<_, Value>("SELECT value FROM system_settings WHERE key = $1")
            .bind(TARGETS_KEY)
            .fetch_optional(&mut **tx)
            .await
            .map_err(internal)?;
    Ok(targets_of(v.as_ref()))
}

async fn store_targets(
    mut tx: arsenal_store::Transaction<'_, arsenal_store::Graph>,
    targets: Vec<Value>,
    by: uuid::Uuid,
) -> Result<(), AccessError> {
    arsenal_store::query(
        "INSERT INTO system_settings (key, value, updated_by) VALUES ($1, $2, $3) \
         ON CONFLICT (key) DO UPDATE SET value = $2, updated_by = $3, updated_at = NOW()",
    )
    .bind(TARGETS_KEY)
    .bind(json!({ "targets": targets }))
    .bind(by)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)
}

async fn audit(state: &SharedState, user: &AuthExtension, op: &str, name: &str) {
    audit_fire_and_forget(
        state.db.clone(),
        AuditEntry::for_principal(AuditAction::SettingChanged, ResourceType::Setting, user)
            .resource_name(TARGETS_KEY)
            .details(json!({ "federation_target": name, "op": op, "via": "access-api" })),
    )
    .await;
}

async fn create(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    body: axum::body::Bytes,
) -> Result<(StatusCode, Json<Value>), AccessError> {
    require_admin(&user)?;
    let (name, url) = new_member(&parse_body(&body)?)?;
    let url = server_url(&json!({ "url": url }))?;
    // Reach the server before taking the lock: nothing is stored on failure.
    ensure_reachable(&url).await?;
    let mut tx = state.db.begin().await.map_err(internal)?;
    let mut targets = lock_targets(&mut tx).await?;
    if find_target(&targets, &name).is_some() {
        return Err(AccessError::new(
            StatusCode::CONFLICT,
            format!("Server \"{name}\" already exists"),
        ));
    }
    let target = json!({ "name": name, "url": url, "active": true });
    targets.push(target.clone());
    store_targets(tx, targets, user.user_id).await?;
    audit(&state, &user, "create", &name).await;
    Ok((StatusCode::CREATED, Json(target)))
}

async fn update(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(name): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    if find_target(&load_targets(&state.db).await?, &name).is_none() {
        return Err(update_not_found(&name));
    }
    let body = parse_body(&body)?;
    let url = match body.get("url") {
        None | Some(Value::Null) => None,
        Some(_) => {
            let url = server_url(&body)?;
            ensure_reachable(&url).await?;
            Some(url)
        }
    };
    let mut tx = state.db.begin().await.map_err(internal)?;
    let mut targets = lock_targets(&mut tx).await?;
    let target = targets
        .iter_mut()
        .find(|t| t.get("name").and_then(Value::as_str) == Some(name.as_str()))
        .ok_or_else(|| update_not_found(&name))?;
    if let (Some(url), Some(map)) = (url, target.as_object_mut()) {
        map.insert("url".into(), Value::String(url));
    }
    let answer = target.clone();
    store_targets(tx, targets, user.user_id).await?;
    audit(&state, &user, "update", &name).await;
    Ok(Json(answer))
}

async fn remove(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(name): Path<String>,
) -> Result<StatusCode, AccessError> {
    require_admin(&user)?;
    let mut tx = state.db.begin().await.map_err(internal)?;
    let mut targets = lock_targets(&mut tx).await?;
    let before = targets.len();
    targets.retain(|t| t.get("name").and_then(Value::as_str) != Some(name.as_str()));
    if targets.len() == before {
        return Err(delete_not_found(&name));
    }
    store_targets(tx, targets, user.user_id).await?;
    audit(&state, &user, "delete", &name).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn full_broadcast(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(name): Path<String>,
) -> Result<StatusCode, AccessError> {
    require_admin(&user)?;
    let targets = load_targets(&state.db).await?;
    Ok(broadcast_status(find_target(&targets, &name).is_some()))
}

/// `full_broadcast` has nothing to send here: an existing target answers
/// `204` (REQ-FEDERATION-044), an unknown one `304` (REQ-FEDERATION-012).
pub fn broadcast_status(known: bool) -> StatusCode {
    if known {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_MODIFIED
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_default_to_empty() {
        assert!(targets_of(None).is_empty());
        assert!(targets_of(Some(&json!({}))).is_empty());
        assert!(targets_of(Some(&json!({"targets": "x"}))).is_empty());
        let doc = json!({"targets": [{"name": "a", "url": "https://a"}]});
        assert_eq!(targets_of(Some(&doc)).len(), 1);
    }

    #[test]
    fn find_target_matches_by_name() {
        let t = vec![json!({"name": "a"}), json!({"name": "b"})];
        assert_eq!(find_target(&t, "b"), Some(&t[1]));
        assert!(find_target(&t, "c").is_none());
        let err = not_found("c");
        assert_eq!(err.status, StatusCode::NOT_FOUND);
    }

    #[test]
    fn server_url_needs_a_url() {
        for body in [json!({}), json!({"url": ""}), json!({"url": 3})] {
            assert_eq!(
                server_url(&body).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn server_url_refuses_metadata_endpoints() {
        let body = json!({"url": "http://169.254.169.254/latest"});
        assert_eq!(
            server_url(&body).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn new_member_needs_name_and_url() {
        for body in [
            json!({}),
            json!({"name": "a"}),
            json!({"url": "https://a"}),
            json!({"name": " ", "url": "https://a"}),
            json!({"name": "a", "url": 1}),
        ] {
            let e = new_member(&body).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
            assert_eq!(
                e.entries[0].message,
                "Body must contain federation new member name and url"
            );
        }
        assert_eq!(
            new_member(&json!({"name": "a", "url": " https://a "})).unwrap(),
            ("a".to_string(), "https://a".to_string())
        );
    }

    #[test]
    fn write_refusals_name_the_server() {
        let e = update_not_found("x");
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(
            e.entries[0].message,
            "Server \"x\" not found. Update aborted"
        );
        let e = delete_not_found("x");
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(
            e.entries[0].message,
            "Couldn't delete. server x is not found"
        );
        assert!(parse_body(b"{").is_err());
        assert_eq!(broadcast_status(true), StatusCode::NO_CONTENT);
        assert_eq!(broadcast_status(false), StatusCode::NOT_MODIFIED);
    }

    #[test]
    fn ping_url_appends_the_ping_path() {
        assert_eq!(
            ping_url("https://jpd.example/access/").as_deref(),
            Some("https://jpd.example/access/api/v1/system/ping")
        );
        // Review M7: a query or fragment never carries the ping path.
        assert_eq!(
            ping_url("https://jpd.example/access?x=1#f").as_deref(),
            Some("https://jpd.example/access/api/v1/system/ping")
        );
        assert_eq!(unreachable("u").status, StatusCode::BAD_REQUEST);
    }
}
