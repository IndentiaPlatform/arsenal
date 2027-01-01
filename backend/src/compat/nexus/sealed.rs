//! Secrets the Nexus layer keeps in its own JSONB rows (`nexus_settings`,
//! `nexus_capabilities`): the SMTP, IQ and HTTP-proxy passwords and
//! password-type capability properties. They are sealed with the native
//! credential encryption (`services::encryption`, the key LDAP bind passwords
//! use) before they are written and opened when read, so a database dump or
//! read-only access shows no clear-text secret.
//!
//! A sealed value is `enc:v1:<hex>`. A value without the prefix is a row
//! written before sealing existed: it reads as-is and is sealed on its next
//! save ([`reseal_legacy`] does that eagerly at startup).

use arsenal_store::StorePool;

use crate::services::auth_config_service::encryption_key;
use crate::services::encryption::{decrypt_credentials, encrypt_credentials};

const PREFIX: &str = "enc:v1:";

/// The stored form of `plain` (empty stays empty).
pub fn seal(plain: &str) -> String {
    if plain.is_empty() || is_sealed(plain) {
        return plain.to_string();
    }
    seal_with(plain, &encryption_key())
}

/// [`seal`] under an explicit key (the caller has ruled out empty and
/// already-sealed values).
fn seal_with(plain: &str, key: &str) -> String {
    format!("{PREFIX}{}", hex::encode(encrypt_credentials(plain, key)))
}

/// The clear text of a stored value. A sealed value that does not open (a
/// changed key) reads as empty, never as the ciphertext.
pub fn open(stored: &str) -> String {
    match stored.strip_prefix(PREFIX) {
        None => stored.to_string(),
        Some(_) => open_with(stored, &encryption_key()),
    }
}

/// [`open`] of a sealed value under an explicit key.
fn open_with(stored: &str, key: &str) -> String {
    match stored.strip_prefix(PREFIX) {
        None => stored.to_string(),
        Some(hexed) => hex::decode(hexed)
            .ok()
            .and_then(|bytes| decrypt_credentials(&bytes, key).ok())
            .unwrap_or_else(|| {
                tracing::warn!("nexus: a sealed secret does not open with the current key");
                String::new()
            }),
    }
}

/// The stored lookup handle of a bearer secret `key`: the first 128 bits of
/// its SHA-256, as a UUID, so the column type stays and the secret itself is
/// never stored. A presented key is looked up by the same digest.
pub fn lookup_id(key: uuid::Uuid) -> uuid::Uuid {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(key.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Uuid::from_bytes(bytes)
}

pub fn is_sealed(v: &str) -> bool {
    v.starts_with(PREFIX)
}

pub fn seal_opt(v: Option<String>) -> Option<String> {
    v.map(|s| seal(&s))
}

pub fn open_opt(v: Option<String>) -> Option<String> {
    v.map(|s| open(&s))
}

/// Re-save the settings rows still holding a clear-text secret, so rows
/// written before sealing do not stay readable in the database.
pub async fn reseal_legacy(db: &StorePool) {
    async fn run(db: &StorePool) -> Result<(), arsenal_store::Error> {
        if let Ok(c) = super::system::email::load(db).await {
            if c.password.as_deref().is_some_and(|p| !p.is_empty()) {
                super::system::email::store(db, &c).await?;
            }
        }
        if let Ok(c) = super::system::iq::load(db).await {
            if c.password.as_deref().is_some_and(|p| !p.is_empty()) {
                super::system::iq::store(db, &c).await?;
            }
        }
        if let Ok(s) = super::system::http::load(db).await {
            let secret = [&s.http_proxy, &s.https_proxy]
                .iter()
                .any(|p| !p.auth_info.password.is_empty());
            if secret {
                super::system::http::store(db, &s).await?;
            }
        }
        super::system::capabilities::reseal(db).await?;
        super::security::realm_tokens::reseal(db).await
    }
    if let Err(e) = run(db).await {
        tracing::warn!(error = %e, "nexus: re-sealing stored secrets failed");
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "unit-test-key-at-least-32-bytes-long!!";

    // The key is passed in, never read from SSO_ENCRYPTION_KEY/JWT_SECRET,
    // so the test runs in any environment.
    #[test]
    fn seal_round_trips_and_hides_the_secret() {
        let sealed = seal_with("s3cr3t", KEY);
        assert!(is_sealed(&sealed));
        assert!(!sealed.contains("s3cr3t"));
        assert_eq!(open_with(&sealed, KEY), "s3cr3t");
        // a different key never yields the clear text nor the ciphertext
        assert_eq!(
            open_with(&sealed, "another-key-of-at-least-32-bytes-long"),
            ""
        );
        // idempotent, empty stays empty, legacy clear text reads as-is:
        // none of these touch the key
        assert_eq!(seal(&sealed), sealed);
        assert_eq!(seal(""), "");
        assert_eq!(open("legacy"), "legacy");
        assert_eq!(open_opt(seal_opt(Some(String::new()))).as_deref(), Some(""));
        assert_eq!(open_with(&format!("{PREFIX}zz"), KEY), "");
        let k = uuid::Uuid::new_v4();
        assert_eq!(lookup_id(k), lookup_id(k));
        assert_ne!(lookup_id(k), k);
    }
}
