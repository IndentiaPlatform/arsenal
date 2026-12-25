//! Repository-scoped OCI policy. Tag rules are evaluated in the store's
//! transaction. A pull checks its actual bytes and the current trust anchors.
use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sigstore::crypto::{CosignVerificationKey, Signature};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::{auth::CompatAdmin, error::ArtifactoryError};
use crate::storage::{StorageBackend, StorageLocation};

#[derive(Debug, Default, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RegistryPolicy {
    pub immutable_tags: Vec<String>,
    pub require_signature: bool,
    pub trusted_public_keys: Vec<String>,
}

impl RegistryPolicy {
    fn validate(&self) -> Result<(), &'static str> {
        if self.immutable_tags.len() > 64
            || self.immutable_tags.iter().any(|tag| {
                tag.is_empty()
                    || tag.len() > 128
                    || !tag
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-*?".contains(&c))
            })
        {
            return Err("Supply up to 64 OCI tag patterns of 1–128 characters using letters, numbers, '.', '_', '-', '*' and '?'");
        }
        if self.require_signature && self.trusted_public_keys.is_empty() {
            return Err("Requiring signatures needs at least one trusted public key");
        }
        if self.trusted_public_keys.len() > 8
            || self.trusted_public_keys.iter().any(|pem| {
                let key = pem.trim();
                key.len() > 8192
                    || !key.starts_with("-----BEGIN PUBLIC KEY-----")
                    || !key.ends_with("-----END PUBLIC KEY-----")
                    || key.matches("-----BEGIN ").count() != 1
                    || CosignVerificationKey::try_from_pem(key.as_bytes()).is_err()
            })
        {
            return Err("Supply at most eight valid Cosign public keys in PEM format");
        }
        Ok(())
    }
}

fn setting(id: Uuid) -> String {
    format!("registry.policy.{id}")
}

fn unavailable(e: impl std::fmt::Display) -> ArtifactoryError {
    tracing::warn!(error = %e, "OCI policy unavailable");
    ArtifactoryError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "Registry policy unavailable",
    )
}

async fn repository(state: &SharedState, key: &str) -> Result<Uuid, ArtifactoryError> {
    arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1 AND format IN ('docker','podman','buildx','oras') AND repo_type IN ('local', 'staging')")
        .bind(key).fetch_optional(&state.db).await.map_err(unavailable)?
        .ok_or_else(|| ArtifactoryError::not_found("Hosted container repository not found"))
}

async fn load(state: &SharedState, id: Uuid) -> Result<RegistryPolicy, ArtifactoryError> {
    let json: Option<Value> =
        arsenal_store::query_scalar("SELECT value FROM system_settings WHERE key = $1")
            .bind(setting(id))
            .fetch_optional(&state.db)
            .await
            .map_err(unavailable)?;
    match json {
        None => Ok(RegistryPolicy::default()),
        Some(v) => serde_json::from_value(v).map_err(unavailable),
    }
}

pub async fn get(
    State(state): State<SharedState>,
    _: CompatAdmin,
    Path(key): Path<String>,
) -> Result<Json<RegistryPolicy>, ArtifactoryError> {
    Ok(Json(load(&state, repository(&state, &key).await?).await?))
}

pub async fn put(
    State(state): State<SharedState>,
    CompatAdmin(admin): CompatAdmin,
    Path(key): Path<String>,
    Json(policy): Json<RegistryPolicy>,
) -> Result<Json<RegistryPolicy>, ArtifactoryError> {
    policy.validate().map_err(ArtifactoryError::bad_request)?;
    let id = repository(&state, &key).await?;
    arsenal_store::query(
        "INSERT INTO system_settings (key,value,updated_by)
        VALUES ($1,$2,$3) ON CONFLICT (key) DO UPDATE SET value=EXCLUDED.value,
        updated_by=EXCLUDED.updated_by, updated_at=NOW()",
    )
    .bind(setting(id))
    .bind(serde_json::to_value(&policy).map_err(unavailable)?)
    .bind(admin.user_id)
    .execute(&state.db)
    .await
    .map_err(unavailable)?;
    tracing::info!(repo = %id, actor = %admin.user_id, rules = policy.immutable_tags.len(),
        signature_required = policy.require_signature, "OCI repository policy updated");
    Ok(Json(policy))
}

const MAX_DOCUMENT: usize = 1024 * 1024;
const SIGNATURE_LAYER: &str = "application/vnd.dev.cosign.simplesigning.v1+json";

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn sha256(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

/// A signature over arbitrary bytes, a signature annotation, a stored
/// verification flag or a signature for a different digest are insufficient.
fn verify_payload(
    keys: &[CosignVerificationKey],
    subject: &str,
    body: &[u8],
    signature: &str,
) -> bool {
    if !keys.iter().any(|key| {
        key.verify_signature(Signature::Base64Encoded(signature.as_bytes()), body)
            .is_ok()
    }) {
        return false;
    }
    let Ok(payload) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    payload.pointer("/critical/type").and_then(Value::as_str)
        == Some("cosign container image signature")
        && payload
            .pointer("/critical/image/docker-manifest-digest")
            .and_then(Value::as_str)
            == Some(subject)
}

// Bound both stored evidence and the amount of work performed per pull.
// Hash the bytes again, including bytes returned from object storage.
async fn document(
    storage: &dyn StorageBackend,
    key: &str,
    expected: &str,
) -> Option<axum::body::Bytes> {
    let bytes = storage.get_range(key, 0, MAX_DOCUMENT + 1).await.ok()?;
    (bytes.len() <= MAX_DOCUMENT && digest(&bytes) == expected).then_some(bytes)
}

/// Scan eligibility depends on whether there is anything to unpack.
/// A layerless OCI or Docker image is still a published image. Require a
/// signature on it while keeping non-image payloads (including Cosign's
/// own manifests) readable without circular signing.
fn layerless_image(bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let config = value
        .pointer("/config/mediaType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    value
        .get("layers")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
        && (config.eq_ignore_ascii_case("application/vnd.oci.image.config.v1+json")
            || config.eq_ignore_ascii_case("application/vnd.docker.container.image.v1+json"))
}

pub(crate) async fn permits(
    state: &SharedState,
    id: Uuid,
    image: &str,
    subject: &str,
    manifest: &[u8],
) -> Result<bool, ArtifactoryError> {
    let policy = load(state, id).await?;
    if !policy.require_signature {
        return Ok(true);
    }
    policy.validate().map_err(unavailable)?;
    if !sha256(subject) || digest(manifest) != subject {
        return Ok(false);
    }
    use crate::api::handlers::oci_v2::{
        classify_manifest, manifest_storage_key, oci_manifest_proxy_scan_class, ManifestClass,
    };
    use crate::services::scanner_service::ProxyScanClass;
    // Do not require a signature on a signature itself or on SBOMs. A
    // platform index is a pull target and must be signed, as must its images.
    if !matches!(classify_manifest(manifest), ManifestClass::Index)
        && oci_manifest_proxy_scan_class(manifest) == ProxyScanClass::NotAnImage
        && !layerless_image(manifest)
    {
        return Ok(true);
    }

    let keys = policy
        .trusted_public_keys
        .iter()
        .map(|pem| CosignVerificationKey::try_from_pem(pem.trim().as_bytes()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(unavailable)?;
    let (backend, path): (String, String) = arsenal_store::query_as(
        "SELECT storage_backend, storage_path FROM repositories WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(unavailable)?;
    let storage = state
        .storage_for_repo(&StorageLocation { backend, path })
        .map_err(unavailable)?;
    let legacy: Option<String> = arsenal_store::query_scalar(
        "SELECT manifest_digest FROM oci_tags WHERE repository_id=$1 AND name=$2 AND tag=$3",
    )
    .bind(id)
    .bind(image)
    .bind(format!("{}.sig", subject.replace(':', "-")))
    .fetch_optional(&state.db)
    .await
    .map_err(unavailable)?;
    let refs: Vec<String> = arsenal_store::query_scalar(
        "SELECT manifest_digest FROM oci_manifest_subjects WHERE repository_id=$1 AND subject_digest=$2 ORDER BY manifest_digest LIMIT 16")
        .bind(id).bind(subject).fetch_all(&state.db).await.map_err(unavailable)?;
    let mut budget = 32;
    for candidate in legacy.into_iter().chain(refs) {
        if !sha256(&candidate) {
            continue;
        }
        let Some(raw) = document(
            storage.as_ref(),
            &manifest_storage_key(&candidate),
            &candidate,
        )
        .await
        else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        let Some(layers) = value.get("layers").and_then(Value::as_array) else {
            continue;
        };
        for layer in layers {
            if layer.get("mediaType").and_then(Value::as_str) != Some(SIGNATURE_LAYER) {
                continue;
            }
            let Some(sig) = layer
                .pointer("/annotations/dev.cosignproject.cosign~1signature")
                .and_then(Value::as_str)
            else {
                continue;
            };
            let Some(hash) = layer
                .get("digest")
                .and_then(Value::as_str)
                .filter(|s| sha256(s))
            else {
                continue;
            };
            if budget == 0 {
                return Ok(false);
            }
            budget -= 1;
            let blob: Option<String> = arsenal_store::query_scalar(
                "SELECT storage_key FROM oci_blobs WHERE repository_id=$1 AND digest=$2 AND size_bytes <= $3")
                .bind(id).bind(hash).bind(MAX_DOCUMENT as i64)
                .fetch_optional(&state.db).await.map_err(unavailable)?;
            let Some(key) = blob else { continue };
            let Some(payload) = document(storage.as_ref(), &key, hash).await else {
                continue;
            };
            if verify_payload(&keys, subject, &payload, sig) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::handlers::test_db_helpers as tdh;
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    use serde_json::json;
    use sigstore::crypto::SigningScheme;

    fn signed(subject: &str) -> (String, Vec<u8>, String) {
        let signer = SigningScheme::ECDSA_P256_SHA256_ASN1
            .create_signer()
            .unwrap();
        let pem = signer
            .to_sigstore_keypair()
            .unwrap()
            .public_key_to_pem()
            .unwrap();
        let payload = serde_json::to_vec(&json!({"critical":{
            "type":"cosign container image signature",
            "identity":{"docker-reference":"registry.example/team/app"},
            "image":{"docker-manifest-digest":subject}
        }}))
        .unwrap();
        let encoded = B64.encode(signer.sign(&payload).unwrap());
        (pem, payload, encoded)
    }

    #[test]
    fn registry_policy_requires_signatures_even_without_filesystem_layers() {
        for media in [
            "application/vnd.oci.image.config.v1+json",
            "application/vnd.docker.container.image.v1+json",
        ] {
            let mut image = json!({"config": {"mediaType":media}, "layers":[]});
            assert!(layerless_image(&serde_json::to_vec(&image).unwrap()));
            image["layers"] = json!([{"mediaType":SIGNATURE_LAYER}]);
            assert!(!layerless_image(&serde_json::to_vec(&image).unwrap()));
        }
        assert!(!layerless_image(
            br#"{"config":{"mediaType":"application/vnd.oci.empty.v1+json"},"layers":[]}"#
        ));
    }

    #[test]
    fn registry_policy_validates_patterns_and_keys() {
        let mut policy = RegistryPolicy::default();
        assert!(policy.validate().is_ok());
        policy.immutable_tags = vec!["/foo".into()];
        assert!(policy.validate().is_err());
        policy.immutable_tags = vec!["release-*".into(), "v?.0".into()];
        policy.require_signature = true;
        assert!(policy.validate().is_err());
        policy.trusted_public_keys = vec!["invalid".into()];
        assert!(policy.validate().is_err());
        policy.trusted_public_keys = vec![signed("a").0];
        assert!(policy.validate().is_ok());
    }

    #[test]
    fn signature_must_bind_the_pulled_digest_to_the_trusted_key() {
        let subject = digest(b"image");
        let (pem, body, signature) = signed(&subject);
        let keys = [CosignVerificationKey::try_from_pem(pem.as_bytes()).unwrap()];
        assert!(verify_payload(&keys, &subject, &body, &signature));
        assert!(!verify_payload(&keys, &digest(b"other"), &body, &signature));
        assert!(!verify_payload(&keys, &subject, &body, "unsigned"));
        assert!(!verify_payload(&keys, &subject, &body, &signed(&subject).2));
    }

    async fn save(fx: &tdh::Fixture, policy: RegistryPolicy) {
        let admin = || CompatAdmin(tdh::admin_auth(fx.user_id, &fx.username));
        let state = || State(fx.state.clone());
        let path = || Path(fx.repo_key.clone());
        let Json(saved) = put(state(), admin(), path(), Json(policy.clone()))
            .await
            .unwrap();
        assert_eq!(saved, policy);
        assert_eq!(get(state(), admin(), path()).await.unwrap().0, policy);
    }

    #[tokio::test]
    async fn registry_policy_blocks_retag_and_delete_and_allows_idempotent_publish() {
        use crate::api::handlers::oci_v2::upsert_tag_returning_moved_from as publish;
        let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
            return;
        };
        let policy = RegistryPolicy {
            immutable_tags: vec!["v?.*".into(), "stable".into()],
            ..Default::default()
        };
        save(&fx, policy).await;
        let repo = fx.repo_id;
        let mut conn = fx.pool.acquire().await.unwrap();
        for tag in ["v1.0", "stable", "test", "v1a0"] {
            publish(&mut conn, repo, "app", tag, &digest(b"first"), "m")
                .await
                .unwrap();
        }
        publish(&mut conn, repo, "app", "v1.0", &digest(b"first"), "m")
            .await
            .unwrap();
        for tag in ["v1.0", "stable"] {
            let err = publish(&mut conn, repo, "app", tag, &digest(b"new"), "m")
                .await
                .unwrap_err();
            assert!(err.to_string().contains("OCI tag is immutable"), "{err}");
        }
        for tag in ["test", "v1a0"] {
            publish(&mut conn, repo, "app", tag, &digest(b"second"), "m")
                .await
                .unwrap();
        }
        drop(conn);
        let removed = arsenal_store::query(
            "DELETE FROM oci_tags WHERE repository_id=$1 AND manifest_digest=$2",
        )
        .bind(repo)
        .bind(digest(b"first"))
        .execute(&fx.pool)
        .await;
        assert!(removed
            .unwrap_err()
            .to_string()
            .contains("OCI tag is immutable"));
        let count: i64 = arsenal_store::query_scalar(
            "SELECT COUNT(*) FROM oci_tags WHERE repository_id=$1 AND manifest_digest=$2",
        )
        .bind(repo)
        .bind(digest(b"first"))
        .fetch_one(&fx.pool)
        .await
        .unwrap();
        assert_eq!(count, 2);
        save(&fx, RegistryPolicy::default()).await;
        fx.teardown().await;
    }

    #[tokio::test]
    async fn registry_policy_requires_real_signature_and_rechecks_after_key_rotation() {
        use crate::api::handlers::oci_v2::{manifest_storage_key, signature_policy_block};
        let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
            return;
        };
        let image = br#"{"schemaVersion":2,"manifests":[]}"#;
        let subject = digest(image);
        let (public, payload, sig) = signed(&subject);
        let policy = RegistryPolicy {
            require_signature: true,
            trusted_public_keys: vec![public],
            ..Default::default()
        };
        let eval = || signature_policy_block(&fx.state, fx.repo_id, "app", &subject, image);
        assert!(eval().await.is_none());
        save(&fx, policy.clone()).await;
        assert_eq!(eval().await.unwrap().status(), StatusCode::FORBIDDEN);
        let hash = digest(&payload);
        let sig_doc = serde_json::to_vec(&json!({"schemaVersion":2, "layers":[{
            "mediaType":SIGNATURE_LAYER, "digest": hash, "size":payload.len(),
            "annotations":{"dev.cosignproject.cosign/signature":sig}
        }]}))
        .unwrap();
        let sig_hash = digest(&sig_doc);
        let storage = fx
            .state
            .storage_for_repo(&StorageLocation {
                backend: "filesystem".into(),
                path: fx.storage_dir.to_string_lossy().to_string(),
            })
            .unwrap();
        storage
            .put(&manifest_storage_key(&sig_hash), sig_doc.into())
            .await
            .unwrap();
        let blob_key = format!("blobs/{hash}");
        storage
            .put(&blob_key, payload.clone().into())
            .await
            .unwrap();
        arsenal_store::query("INSERT INTO oci_blobs (repository_id,digest,size_bytes,storage_key) VALUES($1,$2,$3,$4)")
            .bind(fx.repo_id).bind(&hash).bind(payload.len() as i64).bind(&blob_key).execute(&fx.pool).await.unwrap();
        arsenal_store::query(
            "INSERT INTO oci_tags(repository_id,name,tag,manifest_digest) VALUES($1,'app',$2,$3)",
        )
        .bind(fx.repo_id)
        .bind(format!("{}.sig", subject.replace(':', "-")))
        .bind(&sig_hash)
        .execute(&fx.pool)
        .await
        .unwrap();
        assert!(eval().await.is_none());
        let rotated = RegistryPolicy {
            trusted_public_keys: vec![signed(&subject).0],
            ..policy
        };
        save(&fx, rotated).await;
        assert_eq!(eval().await.unwrap().status(), StatusCode::FORBIDDEN);
        let failed = tdh::TableQueryOutage::start(&fx.pool, &["system_settings"])
            .await
            .unwrap();
        let mut state = (*fx.state).clone();
        state.db = failed.pool.clone();
        let blocked = signature_policy_block(
            &std::sync::Arc::new(state),
            fx.repo_id,
            "app",
            &subject,
            image,
        )
        .await
        .unwrap();
        assert_eq!(blocked.status(), StatusCode::SERVICE_UNAVAILABLE);
        failed.end().await;
        fx.teardown().await;
    }
}
