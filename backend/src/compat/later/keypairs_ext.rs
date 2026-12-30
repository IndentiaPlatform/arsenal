//! Key pairs beyond the signing ones (REQ-LATER-MISC-007, 008, 047; plan
//! task 3.6, hook H10 in `compat/formats/keypairs.rs`).
//!
//! - `ECDSA` and `ED25519` pairs: the original accepts them on `POST
//!   api/security/keypair`; the native key store (`signing_keys`) holds only
//!   GPG/RSA material, so these live in `compat_lt_keypairs`. They are
//!   listed, read and deleted with the signing pairs and can be named by a
//!   repository's key pair references; nothing signs with them.
//! - `POST|DELETE /artifactory/api/v2/repositories/<r>/keyPairs/primary`:
//!   sets (a `text/plain` body naming a registered pair) or clears the
//!   repository's `primaryKeyPairRef`, mirrored onto the native signing
//!   configuration like a repository update.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    routing::post,
    Router,
};
use base64::Engine;
use serde_json::{Map, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::keypairs;
use crate::compat::security::{db_err, text_ok, ApiResult};
use crate::services::encryption::CredentialEncryption;

/// The pair types stored here.
pub const STORED_TYPES: [&str; 2] = ["ECDSA", "ED25519"];

/// The stored type `t` names (case-insensitive), if any.
pub fn stored_type(t: &str) -> Option<&'static str> {
    STORED_TYPES.into_iter().find(|s| s.eq_ignore_ascii_case(t))
}

/// Whether `pem` is one PEM block whose label ends with `label_suffix`
/// (`PRIVATE KEY`, `PUBLIC KEY`) and whose body is base64.
pub fn is_pem(pem: &str, label_suffix: &str) -> bool {
    let mut lines = pem.trim().lines().map(str::trim);
    let Some(first) = lines.next() else {
        return false;
    };
    let Some(label) = first
        .strip_prefix("-----BEGIN ")
        .and_then(|l| l.strip_suffix("-----"))
    else {
        return false;
    };
    if !label.ends_with(label_suffix) {
        return false;
    }
    let end = format!("-----END {label}-----");
    let mut body = String::new();
    for line in lines.by_ref() {
        if line == end {
            let decoded = base64::engine::general_purpose::STANDARD.decode(body.as_bytes());
            return matches!(decoded, Ok(d) if !d.is_empty());
        }
        // `EC PRIVATE KEY` from `openssl ecparam` may carry headers.
        if line.contains(':') {
            continue;
        }
        body.push_str(line);
    }
    false
}

/// The checked material of a stored pair: `(private, public)`.
pub fn check_material(body: &Map<String, Value>) -> Result<(String, String), String> {
    let s = |f: &str| {
        body.get(f)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let private = s("privateKey").ok_or("privateKey is required")?;
    if !is_pem(private, "PRIVATE KEY") {
        return Err("Invalid private key: a PEM private key is expected".into());
    }
    let public = s("publicKey").ok_or("publicKey is required")?;
    if !is_pem(public, "PUBLIC KEY") {
        return Err("Invalid public key: a PEM public key is expected".into());
    }
    Ok((private.to_string(), public.to_string()))
}

/// A stored pair as `(pairName, pairType, alias, publicKey)`.
pub type StoredRow = (String, String, String, String);

pub async fn exists(state: &SharedState, name: &str) -> ApiResult<bool> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_lt_keypairs WHERE pair_name = $1)",
    )
    .bind(name)
    .fetch_one(&state.db)
    .await
    .map_err(db_err)
}

/// Store pair `name` of type `pair_type`; `false` when the name is taken.
pub async fn create(
    state: &SharedState,
    name: &str,
    pair_type: &str,
    body: &Map<String, Value>,
    created_by: uuid::Uuid,
) -> ApiResult<bool> {
    let (private, public) = check_material(body).map_err(ArtifactoryError::bad_request)?;
    let alias = body
        .get("alias")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let enc = CredentialEncryption::from_passphrase(&state.config.jwt_secret);
    let done = arsenal_store::query(
        "INSERT INTO compat_lt_keypairs \
             (pair_name, pair_type, alias, public_key, private_key_enc, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (pair_name) DO NOTHING",
    )
    .bind(name)
    .bind(pair_type)
    .bind(alias)
    .bind(&public)
    .bind(enc.encrypt(private.as_bytes()))
    .bind(created_by)
    .execute(&state.db)
    .await
    .map_err(db_err)?;
    Ok(done.rows_affected() == 1)
}

pub async fn get(state: &SharedState, name: &str) -> ApiResult<Option<StoredRow>> {
    arsenal_store::query_as(
        "SELECT pair_name, pair_type, alias, public_key FROM compat_lt_keypairs \
         WHERE pair_name = $1",
    )
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)
}

pub async fn list(state: &SharedState) -> ApiResult<Vec<StoredRow>> {
    arsenal_store::query_as(
        "SELECT pair_name, pair_type, alias, public_key FROM compat_lt_keypairs \
         ORDER BY pair_name",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

pub async fn names(state: &SharedState) -> ApiResult<Vec<String>> {
    arsenal_store::query_scalar("SELECT pair_name FROM compat_lt_keypairs")
        .fetch_all(&state.db)
        .await
        .map_err(db_err)
}

/// Delete stored pair `name`; whether it existed.
pub async fn delete(state: &SharedState, name: &str) -> ApiResult<bool> {
    let done = arsenal_store::query("DELETE FROM compat_lt_keypairs WHERE pair_name = $1")
        .bind(name)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    Ok(done.rows_affected() == 1)
}

/// Whether a request body is JSON (the v2 primary route takes `text/plain`
/// only and answers JSON with `415`).
pub fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("json"))
}

/// The pair name of a v2 primary body.
pub fn pair_of_body(body: &[u8]) -> String {
    String::from_utf8_lossy(body).trim().to_string()
}

pub fn set_message(pair: &str, repo: &str) -> String {
    format!("Key Pair '{pair}' of repo '{repo}' was set as primary.")
}

pub fn deleted_message(repo: &str) -> String {
    format!("Primary Key Pair of repo '{repo}' deleted successfully.")
}

/// The configuration after setting (`Some`) or clearing (`None`) the primary
/// reference. Clearing it clears the secondary too: a secondary needs a
/// primary (REQ-LATER-MISC-047).
pub fn with_primary(config: &Map<String, Value>, pair: Option<&str>) -> Map<String, Value> {
    let mut after = config.clone();
    match pair {
        Some(p) => {
            after.insert("primaryKeyPairRef".into(), Value::String(p.into()));
        }
        None => {
            after.remove("primaryKeyPairRef");
            after.remove("secondaryKeyPairRef");
        }
    }
    after
}

/// The repository's id and Artifactory configuration (`None`: no compat row).
async fn repo_config(
    state: &SharedState,
    key: &str,
) -> ApiResult<(uuid::Uuid, Option<Map<String, Value>>)> {
    let row: Option<(uuid::Uuid, Option<Value>)> = arsenal_store::query_as(
        "SELECT r.id, c.config FROM repositories r \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id WHERE r.key = $1",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?;
    let (id, config) =
        row.ok_or_else(|| ArtifactoryError::not_found(format!("Repository '{key}' not found")))?;
    let config = match config {
        Some(Value::Object(m)) => Some(m),
        Some(_) => Some(Map::new()),
        None => None,
    };
    Ok((id, config))
}

/// Write the new primary reference of repository `key` and mirror it.
async fn store_primary(state: &SharedState, key: &str, pair: Option<&str>) -> ApiResult<()> {
    let (id, config) = repo_config(state, key).await?;
    let before = config.clone().unwrap_or_default();
    let after = with_primary(&before, pair);
    if config.is_some() {
        arsenal_store::query(
            "UPDATE compat_repo_config SET config = $2, updated_at = now() \
             WHERE repository_id = $1",
        )
        .bind(id)
        .bind(Value::Object(after.clone()))
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    }
    keypairs::sync_repo(state, id, Some(&before), &after).await?;
    Ok(())
}

async fn set_primary(
    _: CompatAdmin,
    State(state): State<SharedState>,
    Path(key): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    if is_json(&headers) {
        return Err(ArtifactoryError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Unsupported Media Type",
        ));
    }
    let pair = pair_of_body(&body);
    // The repository first: an unknown one answers 404 whatever the body.
    repo_config(&state, &key).await?;
    if pair.is_empty() || !keypairs::names(&state).await?.contains(&pair) {
        return Err(ArtifactoryError::bad_request("Key Pair does not exist"));
    }
    store_primary(&state, &key, Some(&pair)).await?;
    Ok(text_ok(StatusCode::OK, set_message(&pair, &key)))
}

async fn delete_primary(
    _: CompatAdmin,
    State(state): State<SharedState>,
    Path(key): Path<String>,
) -> ApiResult<Response> {
    store_primary(&state, &key, None).await?;
    Ok(text_ok(StatusCode::OK, deleted_message(&key)))
}

/// Routes behind the compat auth layer.
pub fn routes() -> Router<SharedState> {
    Router::new().route(
        "/artifactory/api/v2/repositories/{key}/keyPairs/primary",
        post(set_primary).delete(delete_primary),
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const EC_KEY: &str = "-----BEGIN EC PRIVATE KEY-----\n\
        MHcCAQEEIBb1n0v2lOq7Q2kJ8Qm0Z2b9mRk5rj1dUo2bKk5aZ1JkoAoGCCqGSM49\n\
        AwEHoUQDQgAE\n-----END EC PRIVATE KEY-----\n";
    const PUB: &str =
        "-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcD\n-----END PUBLIC KEY-----";

    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn stored_types_are_ecdsa_and_ed25519() {
        assert_eq!(stored_type("ECDSA"), Some("ECDSA"));
        assert_eq!(stored_type("ed25519"), Some("ED25519"));
        assert_eq!(stored_type("EC"), None);
        assert_eq!(stored_type("RSA"), None);
    }

    #[test]
    fn pem_blocks_are_recognised() {
        assert!(is_pem(EC_KEY, "PRIVATE KEY"));
        assert!(is_pem(PUB, "PUBLIC KEY"));
        assert!(!is_pem(PUB, "PRIVATE KEY"));
        assert!(!is_pem("garbage", "PUBLIC KEY"));
        assert!(!is_pem(
            "-----BEGIN PUBLIC KEY-----\n!!\n-----END PUBLIC KEY-----",
            "PUBLIC KEY"
        ));
        assert!(!is_pem("-----BEGIN PUBLIC KEY-----\nQUJD\n", "PUBLIC KEY"));
        let with_header = "-----BEGIN EC PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nQUJD\n-----END EC PRIVATE KEY-----";
        assert!(is_pem(with_header, "PRIVATE KEY"));
    }

    #[test]
    fn material_needs_both_keys() {
        assert!(check_material(&obj(json!({"privateKey": EC_KEY, "publicKey": PUB}))).is_ok());
        assert!(check_material(&obj(json!({"publicKey": PUB})))
            .unwrap_err()
            .contains("privateKey"));
        assert!(check_material(&obj(json!({"privateKey": EC_KEY})))
            .unwrap_err()
            .contains("publicKey"));
        assert!(check_material(&obj(json!({"privateKey": PUB, "publicKey": PUB}))).is_err());
    }

    #[test]
    fn v2_primary_texts_and_bodies() {
        assert_eq!(
            set_message("k", "r"),
            "Key Pair 'k' of repo 'r' was set as primary."
        );
        assert_eq!(
            deleted_message("r"),
            "Primary Key Pair of repo 'r' deleted successfully."
        );
        assert_eq!(pair_of_body(b" k\n"), "k");
        let mut h = HeaderMap::new();
        assert!(!is_json(&h));
        h.insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
        assert!(!is_json(&h));
        h.insert(
            header::CONTENT_TYPE,
            "application/json; charset=utf-8".parse().unwrap(),
        );
        assert!(is_json(&h));
    }

    #[test]
    fn clearing_the_primary_clears_the_secondary() {
        let c = obj(json!({"primaryKeyPairRef": "a", "secondaryKeyPairRef": "b", "x": 1}));
        let set = with_primary(&c, Some("z"));
        assert_eq!(set["primaryKeyPairRef"], "z");
        assert_eq!(set["secondaryKeyPairRef"], "b");
        let cleared = with_primary(&c, None);
        assert!(!cleared.contains_key("primaryKeyPairRef"));
        assert!(!cleared.contains_key("secondaryKeyPairRef"));
        assert_eq!(cleared["x"], 1);
    }

    #[tokio::test]
    async fn routes_build_next_to_the_formats_routes() {
        let _: Router<SharedState> = routes().merge(keypairs::routes());
    }
}
