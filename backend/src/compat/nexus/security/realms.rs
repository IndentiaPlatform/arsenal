//! `/v1/security/realms/*` and `/v1/security/user-sources`
//! (REQ-NEXUS-SECURITY-030, 031).
//!
//! The active realm list is one row of `nexus_settings` (migration 600, key
//! `realms.active`): a JSON array of realm ids, stored exactly as given
//! (order kept, duplicates accepted). A missing row is the install default.
//! Realms are recorded only; [`is_active`] lets the package token realms
//! (N4.10) switch their bearer paths off while their realm is inactive.

use arsenal_store::StorePool;
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Serialize;

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::NexusJson;

use super::settings::AVAILABLE_REALMS;

pub const AVAILABLE: &str = "/service/rest/v1/security/realms/available";
pub const ACTIVE: &str = "/service/rest/v1/security/realms/active";
pub const USER_SOURCES: &str = "/service/rest/v1/security/user-sources";

/// Key of the active list in `nexus_settings`.
const ACTIVE_KEY: &str = "realms.active";

/// A fresh install's active realms.
pub const DEFAULT_ACTIVE: [&str; 1] = ["NexusAuthenticatingRealm"];

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(AVAILABLE, get(get_available))
        .route(ACTIVE, get(get_active).put(put_active))
        .route(USER_SOURCES, get(get_user_sources))
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct IdName {
    id: &'static str,
    name: &'static str,
}

fn available() -> Vec<IdName> {
    AVAILABLE_REALMS
        .iter()
        .map(|(id, name)| IdName { id, name })
        .collect()
}

/// `/user-sources`: the local source and LDAP, in this order.
fn user_sources() -> Vec<IdName> {
    vec![
        IdName {
            id: "default",
            name: "NexusAuthenticatingRealm",
        },
        IdName {
            id: "LDAP",
            name: "LdapRealm",
        },
    ]
}

/// The ids of `requested` that name no available realm, in request order
/// (each once).
fn unknown_ids(requested: &[String]) -> Vec<&str> {
    let mut unknown: Vec<&str> = Vec::new();
    for id in requested {
        let known = AVAILABLE_REALMS.iter().any(|(a, _)| a == id);
        if !known && !unknown.contains(&id.as_str()) {
            unknown.push(id);
        }
    }
    unknown
}

/// Nexus's refusal: Java's `List.toString` of the unknown ids, quoted, in
/// the `ValidationErrorXO{...}` text body.
fn unknown_error(unknown: &[&str]) -> NexusError {
    NexusError::xo_text(
        StatusCode::BAD_REQUEST,
        format!("\"Unknown realmIds: [{}]\"", unknown.join(", ")),
    )
}

/// The stored active list (the install default when no row exists).
pub async fn load_active(db: &StorePool) -> Result<Vec<String>, arsenal_store::Error> {
    let row: Option<serde_json::Value> =
        arsenal_store::query_scalar("SELECT value FROM nexus_settings WHERE key = $1")
            .bind(ACTIVE_KEY)
            .fetch_optional(db)
            .await?;
    Ok(row
        .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
        .unwrap_or_else(|| DEFAULT_ACTIVE.iter().map(|s| s.to_string()).collect()))
}

/// Whether `realm` is in the active list. A failed read counts as inactive.
pub async fn is_active(db: &StorePool, realm: &str) -> bool {
    match load_active(db).await {
        Ok(list) => list.iter().any(|r| r == realm),
        Err(err) => {
            tracing::warn!(error = %err, "nexus: active realms not readable");
            false
        }
    }
}

/// `list` with `realm` appended (when `present` and missing) or every
/// occurrence of it removed (when not `present`).
fn with_member(mut list: Vec<String>, realm: &str, present: bool) -> Vec<String> {
    if present {
        if !list.iter().any(|r| r == realm) {
            list.push(realm.to_string());
        }
    } else {
        list.retain(|r| r != realm);
    }
    list
}

/// Add `realm` to (or remove it from) the active list, as a capability that
/// owns a realm does when it activates (or goes away).
pub async fn set_member(
    db: &StorePool,
    realm: &str,
    present: bool,
) -> Result<(), arsenal_store::Error> {
    let before = load_active(db).await?;
    let after = with_member(before.clone(), realm, present);
    if after != before {
        save_active(db, &after).await?;
    }
    Ok(())
}

async fn save_active(db: &StorePool, active: &[String]) -> Result<(), arsenal_store::Error> {
    let value = serde_json::to_value(active).unwrap_or_default();
    arsenal_store::query(
        "INSERT INTO nexus_settings (key, value, updated_at) VALUES ($1, $2, NOW()) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(ACTIVE_KEY)
    .bind(value)
    .execute(db)
    .await?;
    Ok(())
}

async fn get_available() -> Response {
    Json(available()).into_response()
}

async fn get_user_sources() -> Response {
    Json(user_sources()).into_response()
}

async fn get_active(State(state): State<SharedState>) -> NexusResult<Response> {
    let active = load_active(&state.db).await.map_err(db_err)?;
    Ok(Json(active).into_response())
}

async fn put_active(
    State(state): State<SharedState>,
    NexusJson(body): NexusJson<Vec<String>>,
) -> NexusResult<Response> {
    let unknown = unknown_ids(&body);
    if !unknown.is_empty() {
        return Err(unknown_error(&unknown));
    }
    save_active(&state.db, &body).await.map_err(db_err)?;
    crate::compat::nexus::system::capability_effects::invalidate();
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn db_err(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn membership_appends_once_and_removes_all() {
        let base = ids(&["NexusAuthenticatingRealm"]);
        let on = with_member(base.clone(), "DefaultRole", true);
        assert_eq!(on, ids(&["NexusAuthenticatingRealm", "DefaultRole"]));
        assert_eq!(with_member(on.clone(), "DefaultRole", true), on);
        let dup = ids(&["DefaultRole", "NexusAuthenticatingRealm", "DefaultRole"]);
        assert_eq!(with_member(dup, "DefaultRole", false), base);
    }

    #[test]
    fn available_lists_the_thirteen_realms() {
        let a = available();
        assert_eq!(a.len(), 13);
        assert!(a.contains(&IdName {
            id: "NuGetApiKey",
            name: "NuGet API-Key Realm"
        }));
        let v = serde_json::to_value(&a).unwrap();
        let mut keys: Vec<_> = v[0].as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["id", "name"]);
    }

    #[test]
    fn user_sources_are_default_then_ldap() {
        assert_eq!(
            serde_json::to_value(user_sources()).unwrap(),
            serde_json::json!([
                {"id": "default", "name": "NexusAuthenticatingRealm"},
                {"id": "LDAP", "name": "LdapRealm"}
            ])
        );
    }

    #[test]
    fn known_ids_with_duplicates_pass() {
        let req = ids(&["NpmToken", "NexusAuthenticatingRealm", "NpmToken"]);
        assert!(unknown_ids(&req).is_empty());
    }

    #[test]
    fn unknown_ids_are_reported_once_in_order() {
        let req = ids(&["X", "NexusAuthenticatingRealm", "Y", "X"]);
        assert_eq!(unknown_ids(&req), ["X", "Y"]);
        // the authorizing realm is valid for anonymous, not as an active realm
        assert_eq!(
            unknown_ids(&ids(&["NexusAuthorizingRealm"])),
            ["NexusAuthorizingRealm"]
        );
    }

    #[test]
    fn unknown_error_is_the_xo_text() {
        let err = unknown_error(&["EpNoSuchRealm"]);
        assert_eq!(err.status(), StatusCode::BAD_REQUEST);
        let resp = err.into_response();
        let ct = resp.headers()[axum::http::header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .to_string();
        assert!(ct.starts_with("text/plain"), "{ct}");
    }

    #[test]
    fn default_active_is_the_local_realm() {
        assert_eq!(DEFAULT_ACTIVE, ["NexusAuthenticatingRealm"]);
    }
}
