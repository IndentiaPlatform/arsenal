//! The native side effects of a Nexus repository document (N2.1): the parts
//! of a create/update body the fork already has a home for.
//!
//! - `httpClient.authentication` secrets go into the native, encrypted
//!   upstream credential store (`services/upstream_auth.rs`) and are removed
//!   from the side document, so neither GET nor repositorySettings can ever
//!   return them (REQ-NEXUS-REPOS-019).
//! - `proxy.metadataMaxAge` (minutes, −1 = forever) becomes the native
//!   per-repository cache TTL override (`repository_config.cache_ttl_secs`),
//!   which the native proxy applies to mutable paths (indexes, metadata).
//!   `contentMaxAge` governs immutable content the native proxy caches
//!   forever already, so it stays in the document only.

use arsenal_store::StorePool;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::error::AppError;
use crate::services::cache_classifier::MAX_CACHE_TTL_SECS;
use crate::services::upstream_auth::{self, UpstreamAuthType};

use super::formats::NexusType;

/// The keys of `httpClient.authentication` that are secrets.
const SECRET_KEYS: &[&str] = &["password", "bearerToken"];

/// Remove the secrets from `doc`'s `httpClient.authentication` and return
/// the upstream credentials they describe (`None` when the document has no
/// authentication block, or one without a usable credential).
pub fn take_upstream_auth(doc: &mut Map<String, Value>) -> Option<UpstreamAuthType> {
    let auth = doc
        .get_mut("httpClient")
        .and_then(Value::as_object_mut)
        .and_then(|h| h.get_mut("authentication"))
        .and_then(Value::as_object_mut)?;
    let secret = |a: &Map<String, Value>, k: &str| {
        a.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default()
    };
    let password = secret(auth, "password");
    let token = secret(auth, "bearerToken");
    for k in SECRET_KEYS {
        auth.remove(*k);
    }
    let kind = auth.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "bearerToken" if !token.is_empty() => Some(UpstreamAuthType::Bearer { token }),
        // NTLM has no native transport; its username/password is the closest
        // credential the native proxy can send.
        "username" | "ntlm" => {
            let username = secret(auth, "username");
            (!username.is_empty()).then_some(UpstreamAuthType::Basic { username, password })
        }
        _ => None,
    }
}

/// The native auth type key of `auth` (`repository_config.upstream_auth_type`).
fn native_auth_type(auth: &UpstreamAuthType) -> &'static str {
    match auth {
        UpstreamAuthType::Basic { .. } => "basic",
        UpstreamAuthType::Bearer { .. } => "bearer",
    }
}

/// The native cache TTL (seconds) of a proxy document's
/// `proxy.metadataMaxAge` (minutes; −1 or any negative value = never
/// revalidate, 0 = revalidate as often as the native minimum allows).
pub fn metadata_ttl_secs(doc: &Map<String, Value>) -> Option<i64> {
    let minutes = doc.get("proxy")?.get("metadataMaxAge")?.as_i64()?;
    Some(if minutes < 0 {
        MAX_CACHE_TTL_SECS
    } else {
        minutes.saturating_mul(60).clamp(1, MAX_CACHE_TTL_SECS)
    })
}

async fn save_config(
    db: &StorePool,
    repository_id: Uuid,
    key: &str,
    value: &str,
) -> Result<(), AppError> {
    arsenal_store::query(
        "INSERT INTO repository_config (repository_id, key, value) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (repository_id, key) DO UPDATE SET value = $3, updated_at = NOW()",
    )
    .bind(repository_id)
    .bind(key)
    .bind(value)
    .execute(db)
    .await
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

/// What a create/update does to the native upstream credentials.
#[derive(Debug, Clone, PartialEq)]
pub enum AuthChange {
    /// Store these credentials.
    Set(UpstreamAuthType),
    /// Remove any stored credentials.
    Clear,
    /// Leave the stored credentials alone: an update re-sent the
    /// authentication block a GET returned, which never carries the secret.
    Keep,
}

/// Strip the secrets from `doc` and decide the credential change. On an
/// update (`update = true`) an authentication block of a known type that
/// carries no secret keeps the stored credentials, so re-PUTting a GET
/// document does not drop them.
pub fn auth_change(doc: &mut Map<String, Value>, update: bool) -> AuthChange {
    let resent = update && secretless_auth_block(doc);
    match take_upstream_auth(doc) {
        _ if resent => AuthChange::Keep,
        Some(a) => AuthChange::Set(a),
        None => AuthChange::Clear,
    }
}

/// `httpClient.authentication` names a known type but holds no secret.
fn secretless_auth_block(doc: &Map<String, Value>) -> bool {
    let Some(auth) = doc
        .get("httpClient")
        .and_then(|h| h.get("authentication"))
        .and_then(Value::as_object)
    else {
        return false;
    };
    let known = matches!(
        auth.get("type").and_then(Value::as_str),
        Some("username" | "ntlm" | "bearerToken")
    );
    let has_secret = SECRET_KEYS.iter().any(|k| {
        auth.get(*k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    });
    known && !has_secret
}

/// Apply the native parts of `doc` (already stripped of its secrets, whose
/// credentials change as `auth` says) to the proxy repository
/// `repository_id`. Hosted and group repositories have no upstream:
/// nothing to do.
pub async fn apply(
    state: &SharedState,
    repository_id: Uuid,
    kind: NexusType,
    doc: &Map<String, Value>,
    auth: &AuthChange,
) -> Result<(), AppError> {
    if kind != NexusType::Proxy {
        return Ok(());
    }
    match auth {
        AuthChange::Set(a) => {
            upstream_auth::save_upstream_auth(
                &state.db,
                repository_id,
                native_auth_type(a),
                &upstream_auth::build_credentials_json(a),
            )
            .await?
        }
        AuthChange::Clear => upstream_auth::remove_upstream_auth(&state.db, repository_id).await?,
        AuthChange::Keep => {}
    }
    if let Some(secs) = metadata_ttl_secs(doc) {
        save_config(
            &state.db,
            repository_id,
            "cache_ttl_secs",
            &secs.to_string(),
        )
        .await?;
    }
    // Upstream down or lost the path: the cached copy stays served (N3.3).
    for (key, value) in crate::compat::nexus::content::proxy::native_settings() {
        save_config(&state.db, repository_id, key, &value).await?;
    }
    if let Some(proxy) = state.proxy_service.as_ref() {
        proxy.invalidate_cache_ttl_override(repository_id).await;
        proxy
            .invalidate_stale_if_error_grace_override(repository_id)
            .await;
        proxy
            .invalidate_upstream_not_found_policy(repository_id)
            .await;
    }
    Ok(())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn username_auth_moves_the_password_out() {
        let mut doc = obj(json!({"httpClient": {"authentication":
            {"type": "username", "username": "u", "password": "p", "preemptive": false}}}));
        let auth = take_upstream_auth(&mut doc).unwrap();
        assert_eq!(
            auth,
            UpstreamAuthType::Basic {
                username: "u".into(),
                password: "p".into()
            }
        );
        assert_eq!(native_auth_type(&auth), "basic");
        assert_eq!(
            doc["httpClient"]["authentication"],
            json!({"type": "username", "username": "u", "preemptive": false})
        );
    }

    #[test]
    fn bearer_auth_moves_the_token_out() {
        let mut doc = obj(json!({"httpClient": {"authentication":
            {"type": "bearerToken", "bearerToken": "t"}}}));
        let auth = take_upstream_auth(&mut doc).unwrap();
        assert_eq!(auth, UpstreamAuthType::Bearer { token: "t".into() });
        assert_eq!(native_auth_type(&auth), "bearer");
        assert_eq!(
            doc["httpClient"]["authentication"],
            json!({"type": "bearerToken"})
        );
    }

    #[test]
    fn ntlm_is_sent_as_basic_and_unknown_types_carry_nothing() {
        let mut doc = obj(json!({"httpClient": {"authentication":
            {"type": "ntlm", "username": "u", "password": "p", "ntlmHost": "h"}}}));
        assert!(matches!(
            take_upstream_auth(&mut doc),
            Some(UpstreamAuthType::Basic { .. })
        ));
        assert!(doc["httpClient"]["authentication"]
            .get("password")
            .is_none());

        let mut doc = obj(json!({"httpClient": {"authentication":
            {"type": "other", "password": "p"}}}));
        assert!(take_upstream_auth(&mut doc).is_none());
        assert!(doc["httpClient"]["authentication"]
            .get("password")
            .is_none());
    }

    #[test]
    fn no_authentication_block() {
        let mut doc = obj(json!({"httpClient": {"authentication": null}}));
        assert!(take_upstream_auth(&mut doc).is_none());
        let mut doc = Map::new();
        assert!(take_upstream_auth(&mut doc).is_none());
        let mut doc = obj(json!({"httpClient": {"authentication":
            {"type": "username", "username": "", "password": "p"}}}));
        assert!(take_upstream_auth(&mut doc).is_none());
    }

    #[test]
    fn updates_keep_credentials_when_the_secret_is_not_resent() {
        let resent = || {
            obj(json!({"httpClient": {"authentication":
            {"type": "username", "username": "u", "preemptive": false}}}))
        };
        assert_eq!(auth_change(&mut resent(), true), AuthChange::Keep);
        // a create stores what it was given (basic with an empty password)
        assert!(matches!(
            auth_change(&mut resent(), false),
            AuthChange::Set(UpstreamAuthType::Basic { .. })
        ));
        let mut with_secret = obj(json!({"httpClient": {"authentication":
            {"type": "bearerToken", "bearerToken": "t"}}}));
        assert_eq!(
            auth_change(&mut with_secret, true),
            AuthChange::Set(UpstreamAuthType::Bearer { token: "t".into() })
        );
        let mut none = obj(json!({"httpClient": {"authentication": null}}));
        assert_eq!(auth_change(&mut none, true), AuthChange::Clear);
        let mut unknown = obj(json!({"httpClient": {"authentication": {"type": "x"}}}));
        assert_eq!(auth_change(&mut unknown, true), AuthChange::Clear);
    }

    #[test]
    fn metadata_max_age_maps_to_the_native_ttl() {
        let ttl = |v: Value| metadata_ttl_secs(&obj(json!({"proxy": {"metadataMaxAge": v}})));
        assert_eq!(ttl(json!(1440)), Some(86_400));
        assert_eq!(ttl(json!(-1)), Some(MAX_CACHE_TTL_SECS));
        assert_eq!(ttl(json!(0)), Some(1));
        assert_eq!(ttl(json!(i64::MAX)), Some(MAX_CACHE_TTL_SECS));
        assert_eq!(ttl(json!("x")), None);
        assert_eq!(metadata_ttl_secs(&Map::new()), None);
    }
}
