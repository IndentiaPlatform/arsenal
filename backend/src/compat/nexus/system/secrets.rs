//! `PUT /v1/secrets/encryption/re-encrypt` (REQ-NEXUS-SYSTEM-028).
//!
//! Nexus re-encrypts its stored secrets with a key taken from the secrets
//! key file (`nexus.secrets.file`). The fork has no such file: its secrets
//! are protected by its own key management. So no key id ever resolves:
//! after bean validation every request is the 400 star Nexus answers for
//! a key id that is not in the file. A successful re-encryption (202 with
//! a task) cannot happen.

use axum::{http::StatusCode, response::Response, routing::put, Router};
use serde::Deserialize;

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{NexusJson, Violations};

pub const SECRETS_RE_ENCRYPT: &str = "/service/rest/v1/secrets/encryption/re-encrypt";

const PREFIX: &str = "ReEncryptionRequestApiXO.reEncrypt.arg0";

pub fn routes() -> Router<SharedState> {
    Router::new().route(SECRETS_RE_ENCRYPT, put(re_encrypt))
}

/// `ReEncryptionRequestApiXO`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReEncryptionRequest {
    secret_key_id: Option<String>,
    #[allow(dead_code)]
    notify_email: Option<String>,
}

/// The key ids of the secrets key file; the fork has none.
fn known_key(_key_id: &str) -> bool {
    false
}

fn check(input: &ReEncryptionRequest) -> NexusResult<()> {
    let key = input.secret_key_id.as_deref().unwrap_or("");
    if key.trim().is_empty() {
        let mut v = Violations::new(PREFIX);
        v.add("secretKeyId", "must not be blank");
        return v.finish();
    }
    if !known_key(key) {
        return Err(NexusError::star_raw(
            StatusCode::BAD_REQUEST,
            format!(
                "Key id '{key}' not found. Check secrets configuration, make sure the file and key id exists."
            ),
        ));
    }
    Ok(())
}

async fn re_encrypt(NexusJson(input): NexusJson<ReEncryptionRequest>) -> NexusResult<Response> {
    check(&input)?;
    // Unreachable while no key file exists (see `known_key`).
    Err(NexusError::siesta(StatusCode::BAD_REQUEST))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn req(key: Option<&str>) -> ReEncryptionRequest {
        ReEncryptionRequest {
            secret_key_id: key.map(str::to_string),
            notify_email: None,
        }
    }

    #[test]
    fn blank_key_ids_are_one_violation() {
        for k in [None, Some(""), Some("   ")] {
            let e = check(&req(k)).unwrap_err();
            assert_eq!(e.status(), StatusCode::BAD_REQUEST);
            let text = format!("{e:?}");
            assert!(text.contains(&format!("{PREFIX}.secretKeyId")), "{text}");
            assert!(text.contains("must not be blank"), "{text}");
        }
    }

    #[test]
    fn unknown_key_id_names_the_key() {
        let e = check(&req(Some("k1"))).unwrap_err();
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        let text = format!("{e:?}");
        assert!(text.contains("Key id 'k1' not found. Check secrets configuration"));
    }

    #[test]
    fn needs_nexus_admin() {
        use crate::compat::nexus::authz::ENDPOINTS;
        let row = ENDPOINTS
            .iter()
            .find(|e| e.method == "PUT" && e.pattern == SECRETS_RE_ENCRYPT)
            .expect("authz row");
        assert_eq!(row.permission, Some("nexus:*"));
    }
}
