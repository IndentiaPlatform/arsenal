//! Refresh of compat access tokens (plan task 4.6, REQ-ACCESS-036).
//!
//! A refreshable token minted by [`crate::compat::access_tokens::mint`] hands
//! out an opaque refresh secret ([`PREFIX`] + 64 hex digits), never the native
//! refresh JWT: the JWT would rotate through the native `/api/v1/auth/refresh`
//! with the session TTL and no regard for the chain's cap. Only the secret's
//! SHA-256 is stored (`compat_access_tokens.refresh_hash`).
//!
//! `grant_type=refresh_token` with that secret:
//! 1. consumes it atomically (single-use: a second use finds no row);
//! 2. revokes the old token (its family and its reference API token);
//! 3. mints a new pair in a new family, so the answer carries a new
//!    `token_id`, with the stored ceiling (action scopes and repository
//!    allow-list), the original lifetime, and never past `cap_at`;
//! 4. records the new token as a copy of the old row with a fresh secret.
//!
//! The cap: a token minted for oneself from a token (API token, access JWT)
//! is capped at that credential's expiry, or, when it has none, at the
//! longest lifetime a single mint could get. A refresh chain therefore never
//! outlives what one non-refreshable token from the same credential could.
//! A password caller and an unscoped admin minting for another user are
//! uncapped, like a native session. A credential change of the subject
//! (password, deactivation) after the token was issued refuses the refresh,
//! as the native rotation does.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::access_tokens::{effective_ttl, MAX_TTL_SECS};
use crate::compat::error::ArtifactoryError;
use crate::error::AppError;
use crate::services::auth_service::{AuthService, TokenPair};

/// Prefix of an opaque compat refresh secret.
pub const PREFIX: &str = "akrt_";

const INVALID: &str = "Invalid refresh token";

/// Whether `token` is spelled as a compat refresh secret.
pub fn is_opaque(token: &str) -> bool {
    token
        .strip_prefix(PREFIX)
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The stored form of a refresh secret.
pub fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

/// A fresh refresh secret and its hash.
pub fn new_secret() -> (String, String) {
    let secret = format!(
        "{PREFIX}{:032x}{:032x}",
        rand::random::<u128>(),
        rand::random::<u128>()
    );
    let h = hash(&secret);
    (secret, h)
}

/// The cap of a refresh chain (see the module docs): `None` = uncapped.
pub fn chain_cap(
    for_self: bool,
    password_equivalent: bool,
    credential_exp: Option<DateTime<Utc>>,
    policy_max_secs: Option<i64>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    if !for_self || password_equivalent {
        return None;
    }
    Some(credential_exp.unwrap_or_else(|| {
        let max = policy_max_secs.map_or(MAX_TTL_SECS, |p| p.min(MAX_TTL_SECS));
        now + Duration::seconds(max)
    }))
}

/// Lifetime of a refreshed token: the original lifetime, bounded like a
/// mint, and never past `cap`; `None` once the cap is reached.
pub fn refresh_ttl(
    lifetime_secs: Option<i64>,
    cap: Option<DateTime<Utc>>,
    policy_max_secs: Option<i64>,
    now: DateTime<Utc>,
) -> Option<i64> {
    if cap.is_some_and(|c| (c - now).num_seconds() < 1) {
        return None;
    }
    Some(effective_ttl(lifetime_secs, policy_max_secs, cap, now))
}

/// The consumed row of a refresh.
#[derive(arsenal_store::FromRow)]
struct Consumed {
    token_id: Uuid,
    user_id: Uuid,
    scope: String,
    reference_token_id: Option<Uuid>,
    cap_at: Option<DateTime<Utc>>,
    ceiling_scopes: Option<Vec<String>>,
    ceiling_repos: Option<Vec<Uuid>>,
    issued_at: DateTime<Utc>,
    lifetime: Option<i64>,
}

/// A refreshed token.
pub struct Refreshed {
    pub pair: TokenPair,
    pub token_id: Uuid,
    pub scope: String,
    pub expires_in: i64,
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    AppError::Database(e.to_string()).into()
}

/// Refresh with an opaque secret (see the module docs). Every refusal is
/// `400 Invalid refresh token`; the caller maps the status for its API.
pub async fn refresh(
    state: &SharedState,
    secret: &str,
    policy_max_secs: Option<i64>,
) -> Result<Refreshed, ArtifactoryError> {
    let invalid = || ArtifactoryError::bad_request(INVALID);
    if !is_opaque(secret) {
        return Err(invalid());
    }
    // 1. Consume: exactly one caller gets the row back.
    let old: Consumed = arsenal_store::query_as(
        "UPDATE compat_access_tokens SET refresh_hash = NULL \
         WHERE refresh_hash = $1 AND revoked_at IS NULL AND refreshable \
         AND issued_at > now() - make_interval(days => $2) \
         RETURNING token_id, user_id, scope, reference_token_id, cap_at, \
         ceiling_scopes, ceiling_repos, issued_at, \
         EXTRACT(EPOCH FROM (expires_at - issued_at))::bigint AS lifetime",
    )
    .bind(hash(secret))
    .bind(state.config.jwt_refresh_token_expiry_days.clamp(1, 3650) as i32)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?
    .ok_or_else(invalid)?;
    let auth = AuthService::new(state.db.clone(), Arc::new(state.config.clone()));
    // 2. The old token goes, whatever happens next (fail closed).
    if let Some(reference) = old.reference_token_id {
        match auth.revoke_api_token(reference, old.user_id).await {
            Ok(()) | Err(AppError::NotFound(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    auth.revoke_refresh_token_family(old.token_id).await?;
    // A credential change (or deactivation) since issue refuses, as natively.
    if crate::services::auth_service::is_token_invalidated_replica_safe(
        &state.db,
        old.user_id,
        old.issued_at.timestamp_millis(),
    )
    .await?
    {
        return Err(invalid());
    }
    let user = auth
        .load_active_user(old.user_id)
        .await
        .map_err(|_| invalid())?;
    // 3. The new pair, in a new family.
    let now = Utc::now();
    let ttl = refresh_ttl(old.lifetime, old.cap_at, policy_max_secs, now).ok_or_else(invalid)?;
    let mut pair = auth.generate_tokens_with_scope_ttl(
        &user,
        old.ceiling_scopes.clone(),
        old.ceiling_repos.clone(),
        Duration::seconds(ttl),
    )?;
    let token_id = auth
        .validate_access_token(&pair.access_token)?
        .family_id
        .ok_or_else(|| ArtifactoryError::from(AppError::Internal("token without family".into())))?;
    // 4. The new row: a copy of the old one with a fresh secret, no reference.
    let (fresh, fresh_hash) = new_secret();
    arsenal_store::query(
        "INSERT INTO compat_access_tokens (token_id, user_id, scope, groups, description, \
         audience, refreshable, issued_at, expires_at, force_revocable, refresh_hash, cap_at, \
         ceiling_scopes, ceiling_repos) \
         SELECT $1, user_id, scope, groups, description, audience, true, $2, $3, \
         force_revocable, $4, cap_at, ceiling_scopes, ceiling_repos \
         FROM compat_access_tokens WHERE token_id = $5",
    )
    .bind(token_id)
    .bind(now)
    .bind(now + Duration::seconds(ttl))
    .bind(&fresh_hash)
    .bind(old.token_id)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    pair.refresh_token = fresh;
    Ok(Refreshed {
        pair,
        token_id,
        scope: old.scope,
        expires_in: ttl,
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_opaque_and_stored_only_as_its_hash() {
        let (s, h) = new_secret();
        assert!(is_opaque(&s));
        assert_eq!(s.len(), PREFIX.len() + 64);
        assert_eq!(h, hash(&s));
        assert_ne!(h, s);
        assert_ne!(new_secret().0, s, "secrets are random");
        // A JWT, junk or a wrong length is not a compat secret.
        assert!(!is_opaque("eyJhbGciOiJIUzI1NiJ9.e30.x"));
        assert!(!is_opaque("akrt_xyz"));
        assert!(!is_opaque(&format!("{PREFIX}{}", "g".repeat(64))));
        assert!(!is_opaque(&format!("{PREFIX}{}", "a".repeat(63))));
    }

    #[test]
    fn only_a_token_derived_self_mint_is_capped() {
        let now = Utc::now();
        let exp = now + Duration::seconds(600);
        // Token caller for itself: its credential's expiry.
        assert_eq!(chain_cap(true, false, Some(exp), None, now), Some(exp));
        // No expiry on the credential: the longest single mint.
        assert_eq!(
            chain_cap(true, false, None, None, now),
            Some(now + Duration::seconds(MAX_TTL_SECS))
        );
        assert_eq!(
            chain_cap(true, false, None, Some(86_400), now),
            Some(now + Duration::seconds(86_400))
        );
        // Password caller, or an admin minting for another user: uncapped.
        assert_eq!(chain_cap(true, true, Some(exp), None, now), None);
        assert_eq!(chain_cap(false, false, Some(exp), None, now), None);
    }

    #[test]
    fn a_refresh_keeps_the_lifetime_and_never_passes_the_cap() {
        let now = Utc::now();
        assert_eq!(refresh_ttl(Some(600), None, None, now), Some(600));
        assert_eq!(
            refresh_ttl(Some(600), Some(now + Duration::seconds(100)), None, now),
            Some(100)
        );
        assert_eq!(refresh_ttl(Some(600), Some(now), None, now), None);
        assert_eq!(
            refresh_ttl(Some(600), Some(now - Duration::seconds(5)), None, now),
            None
        );
        assert_eq!(refresh_ttl(None, None, Some(60), now), Some(60));
        assert_eq!(
            refresh_ttl(Some(10 * MAX_TTL_SECS), None, None, now),
            Some(MAX_TTL_SECS)
        );
    }
}
