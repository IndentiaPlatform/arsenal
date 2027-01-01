//! `/v1/security/anonymous` (REQ-NEXUS-SECURITY-028, 029).
//!
//! The setting is one row of `nexus_settings` (migration 600, key
//! `anonymous`); a missing row is the install default (disabled, `anonymous`,
//! `NexusAuthorizingRealm`). [`StoredAnonymous`] is the
//! [`AnonymousSource`] the authentication middleware reads on every request
//! without credentials; it caches the row briefly so the hot path does not
//! hit the database each time, and a PUT on this process replaces the cached
//! copy at once.
//!
//! The setting governs the Nexus URL space only (the native guest-access gate
//! exempts it); the native routes, `/v2` and the Artifactory layer keep the
//! fork's own guest-access policy (`PATCH /api/v1/admin/settings/system`).
//! An operator who wants anonymous access everywhere turns both on. A PUT
//! re-projects the native grants: the anonymous user's privileges become the
//! guest principal's native permissions.

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use arsenal_store::StorePool;
use async_trait::async_trait;
use axum::{
    extract::State,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::api::SharedState;
use crate::compat::nexus::auth::{AnonymousSettings, AnonymousSource};
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::NexusJson;

pub const ANONYMOUS: &str = "/service/rest/v1/security/anonymous";

/// Key of the anonymous row in `nexus_settings`.
const ANONYMOUS_KEY: &str = "anonymous";

/// How long a read of the stored setting is trusted (other replicas may PUT).
const CACHE_TTL: Duration = Duration::from_secs(2);

/// The authorizing realm Nexus names in the anonymous setting. It is not in
/// `/realms/available` but is a valid `realmName`.
pub const AUTHORIZING_REALM: &str = "NexusAuthorizingRealm";

/// `/v1/security/realms/available`: `(id, name)`, in Nexus's order.
pub const AVAILABLE_REALMS: [(&str, &str); 13] = [
    ("NexusAuthenticatingRealm", "Local Authenticating Realm"),
    ("AnsibleGalaxyToken", "Ansible Galaxy Bearer Token Realm"),
    ("ConanToken", "Conan Bearer Token Realm"),
    ("DefaultRole", "Default Role Realm"),
    ("DockerToken", "Docker Bearer Token Realm"),
    ("HuggingFaceToken", "HuggingFace Bearer Token Realm"),
    ("LdapRealm", "LDAP Realm"),
    ("NpmToken", "npm Bearer Token Realm"),
    ("NuGetApiKey", "NuGet API-Key Realm"),
    ("OciBearerToken", "OCI Bearer Token Realm"),
    ("PubToken", "Pub Bearer Token Realm"),
    ("rutauth-realm", "Rut Auth Realm"),
    ("TerraformToken", "Terraform Token Realm"),
];

/// Whether `realm` names a realm the anonymous setting may use.
pub fn realm_exists(realm: &str) -> bool {
    realm == AUTHORIZING_REALM || AVAILABLE_REALMS.iter().any(|(id, _)| *id == realm)
}

pub fn routes() -> Router<SharedState> {
    Router::new().route(ANONYMOUS, get(get_anonymous).put(put_anonymous))
}

// -------------------------------------------------------------------- model

/// The REST view and the stored document: exactly
/// `{enabled, userId, realmName}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnonymousXo {
    enabled: bool,
    user_id: String,
    realm_name: String,
}

impl From<AnonymousSettings> for AnonymousXo {
    fn from(s: AnonymousSettings) -> Self {
        Self {
            enabled: s.enabled,
            user_id: s.user_id,
            realm_name: s.realm_name,
        }
    }
}

impl From<AnonymousXo> for AnonymousSettings {
    fn from(x: AnonymousXo) -> Self {
        Self {
            enabled: x.enabled,
            user_id: x.user_id,
            realm_name: x.realm_name,
        }
    }
}

/// A PUT body. Every field may be omitted; `enabled` defaults to `false`,
/// the others to the install default. Other fields are ignored.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnonymousRequest {
    enabled: Option<bool>,
    user_id: Option<String>,
    realm_name: Option<String>,
}

impl AnonymousRequest {
    /// The settings to store. The user id is not validated (Nexus stores an
    /// unknown user as is); an unknown realm is a 400.
    fn into_settings(self) -> NexusResult<AnonymousSettings> {
        let defaults = AnonymousSettings::default();
        let realm_name = self.realm_name.unwrap_or(defaults.realm_name);
        if !realm_exists(&realm_name) {
            return Err(NexusError::validation([(
                "realmName",
                "Realm does not exist",
            )]));
        }
        Ok(AnonymousSettings {
            enabled: self.enabled.unwrap_or(false),
            user_id: self.user_id.unwrap_or(defaults.user_id),
            realm_name,
        })
    }
}

// -------------------------------------------------------------------- store

/// The process-wide cached copy: `(read at, settings)`.
static CACHE: RwLock<Option<(Instant, AnonymousSettings)>> = RwLock::new(None);

fn cached() -> Option<AnonymousSettings> {
    CACHE
        .read()
        .ok()
        .and_then(|g| g.clone())
        .filter(|(at, _)| at.elapsed() < CACHE_TTL)
        .map(|(_, s)| s)
}

fn set_cached(settings: &AnonymousSettings) {
    if let Ok(mut g) = CACHE.write() {
        *g = Some((Instant::now(), settings.clone()));
    }
}

/// The stored setting (the install default when no row exists).
pub async fn load(db: &StorePool) -> Result<AnonymousSettings, arsenal_store::Error> {
    let row: Option<serde_json::Value> =
        arsenal_store::query_scalar("SELECT value FROM nexus_settings WHERE key = $1")
            .bind(ANONYMOUS_KEY)
            .fetch_optional(db)
            .await?;
    let settings = row
        .and_then(|v| serde_json::from_value::<AnonymousXo>(v).ok())
        .map(AnonymousSettings::from)
        .unwrap_or_default();
    set_cached(&settings);
    Ok(settings)
}

async fn save(db: &StorePool, settings: &AnonymousSettings) -> Result<(), arsenal_store::Error> {
    let value = serde_json::to_value(AnonymousXo::from(settings.clone())).unwrap_or_default();
    arsenal_store::query(
        "INSERT INTO nexus_settings (key, value, updated_at) VALUES ($1, $2, NOW()) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(ANONYMOUS_KEY)
    .bind(value)
    .execute(db)
    .await?;
    set_cached(settings);
    Ok(())
}

/// The setting in force: the cached copy while fresh, else the store. A
/// failed read falls back to the last known value, then the (closed)
/// install default.
pub async fn current(db: &StorePool) -> AnonymousSettings {
    if let Some(s) = cached() {
        return s;
    }
    match load(db).await {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!(error = %err, "nexus: anonymous setting not readable");
            CACHE
                .read()
                .ok()
                .and_then(|g| g.clone())
                .map(|(_, s)| s)
                .unwrap_or_default()
        }
    }
}

/// [`AnonymousSource`] over `nexus_settings`.
pub struct StoredAnonymous {
    db: StorePool,
}

impl StoredAnonymous {
    pub fn new(db: StorePool) -> Arc<Self> {
        Arc::new(Self { db })
    }
}

#[async_trait]
impl AnonymousSource for StoredAnonymous {
    async fn current(&self) -> AnonymousSettings {
        current(&self.db).await
    }
}

// ----------------------------------------------------------------- handlers

async fn get_anonymous(State(state): State<SharedState>) -> NexusResult<Response> {
    let settings = load(&state.db).await.map_err(db_err)?;
    Ok(Json(AnonymousXo::from(settings)).into_response())
}

async fn put_anonymous(
    State(state): State<SharedState>,
    NexusJson(body): NexusJson<AnonymousRequest>,
) -> NexusResult<Response> {
    let settings = body.into_settings()?;
    // The Nexus URL space has its own anonymous switch, as on Nexus: the auth
    // middleware enforces it on every Nexus path, which the native
    // guest-access gate exempts. It is not written through to the native
    // `GuestAccessPolicy`: the two URL spaces have different defaults (a
    // fresh Nexus is closed) and one switch for both let a Nexus PUT close the
    // native and Artifactory routes.
    save(&state.db, &settings).await.map_err(db_err)?;
    super::reproject(&state).await;
    Ok(Json(AnonymousXo::from(settings)).into_response())
}

fn db_err(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn req(v: serde_json::Value) -> AnonymousRequest {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn omitted_fields_fall_back_to_the_install_default() {
        let s = req(serde_json::json!({"enabled": true}))
            .into_settings()
            .unwrap();
        assert_eq!(
            s,
            AnonymousSettings {
                enabled: true,
                ..Default::default()
            }
        );
        let s = req(serde_json::json!({})).into_settings().unwrap();
        assert_eq!(s, AnonymousSettings::default());
    }

    #[test]
    fn unknown_user_is_stored_as_given() {
        let s = req(serde_json::json!({"enabled": false, "userId": "nobody-here"}))
            .into_settings()
            .unwrap();
        assert_eq!(s.user_id, "nobody-here");
    }

    #[test]
    fn unknown_realm_is_refused() {
        let err = req(serde_json::json!({"enabled": true, "realmName": "EpNoSuchRealm"}))
            .into_settings()
            .unwrap_err();
        assert_eq!(err.status(), axum::http::StatusCode::BAD_REQUEST);
        let entries = err.into_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0],
            crate::compat::nexus::error::ValidationEntry::new("realmName", "Realm does not exist")
        );
    }

    #[test]
    fn authorizing_and_available_realms_exist() {
        assert!(realm_exists(AUTHORIZING_REALM));
        assert!(realm_exists("LdapRealm"));
        assert!(realm_exists("rutauth-realm"));
        assert!(!realm_exists("nexusauthorizingrealm"));
        assert!(!realm_exists(""));
    }

    #[test]
    fn view_has_exactly_the_three_keys() {
        let v = serde_json::to_value(AnonymousXo::from(AnonymousSettings::default())).unwrap();
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["enabled", "realmName", "userId"]);
        assert_eq!(v["realmName"], AUTHORIZING_REALM);
    }

    #[test]
    fn stored_document_round_trips() {
        let s = AnonymousSettings {
            enabled: true,
            user_id: "u".into(),
            realm_name: "LdapRealm".into(),
        };
        let v = serde_json::to_value(AnonymousXo::from(s.clone())).unwrap();
        let back: AnonymousSettings = serde_json::from_value::<AnonymousXo>(v).unwrap().into();
        assert_eq!(back, s);
    }
}
