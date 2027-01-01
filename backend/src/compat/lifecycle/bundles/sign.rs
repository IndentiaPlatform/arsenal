//! Signing of release bundle versions (task 2.3; REQ-LIFECYCLE-015).
//!
//! Every version is signed at creation. The signed document is an in-toto
//! Statement v1 (`predicateType` [`PREDICATE_TYPE`], one subject per file with
//! its sha256 and a `uri` ending in its path, the version manifest as the
//! predicate) wrapped in a DSSE envelope whose signature covers the DSSE
//! pre-authentication encoding. The key is the repository-less
//! `signing_service` key [`DEFAULT_KEY`], created on first use.
//!
//! The envelope is the version's stored manifest
//! (`<n>/<v>/release-bundle.json.evd`), its sha256 is the
//! `release_bundle_sha256`, and it is recorded as the version's creation
//! evidence (selector [`EVIDENCE_SELECTOR`]). `GET $RB/signatures/<n>/<v>`
//! answers it.

use arsenal_store::StorePool;
use base64::Engine as _;
use serde_json::{json, Value};

use super::create::ManifestEntry;
use crate::error::{AppError, Result};
use crate::models::signing_key::SigningKey;
use crate::services::signing_service::{CreateKeyRequest, SigningService};

/// Name (and DSSE `keyid`) of the key used when none is given.
pub const DEFAULT_KEY: &str = "default-lifecycle-key";
/// `predicateType` of a release bundle statement.
pub const PREDICATE_TYPE: &str = "https://jfrog.com/evidence/release-bundle/v1";
/// in-toto Statement v1 `_type`.
pub const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";
/// DSSE `payloadType` of an in-toto statement.
pub const PAYLOAD_TYPE: &str = "application/vnd.in-toto+json";
/// `compat_lc_evidence.selector` of the creation evidence.
pub const EVIDENCE_SELECTOR: &str = "release-bundle";

/// DSSE v1 pre-authentication encoding of `payload` with `payload_type`.
pub fn pae(payload_type: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "DSSEv1 {} {} {} ",
        payload_type.len(),
        payload_type,
        payload.len()
    )
    .into_bytes();
    out.extend_from_slice(payload);
    out
}

/// The in-toto statement over `files` with `predicate`.
pub fn statement(files: &[ManifestEntry], predicate: &Value) -> Value {
    let subject: Vec<Value> = files
        .iter()
        .map(|f| {
            json!({
                "name": f.path,
                "uri": format!("{}/{}", f.repository_key, f.path),
                "digest": {"sha256": f.sha256},
            })
        })
        .collect();
    json!({
        "_type": STATEMENT_TYPE,
        "subject": subject,
        "predicateType": PREDICATE_TYPE,
        "predicate": predicate,
    })
}

/// A DSSE envelope over `payload`, signed by `sign`.
pub fn envelope(
    payload: &[u8],
    keyid: &str,
    sign: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
) -> Result<Value> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let sig = sign(&pae(PAYLOAD_TYPE, payload))?;
    Ok(json!({
        "payload": b64.encode(payload),
        "payloadType": PAYLOAD_TYPE,
        "signatures": [{"keyid": keyid, "sig": b64.encode(sig)}],
    }))
}

const KEY_QUERY: &str = "SELECT * FROM signing_keys WHERE repository_id IS NULL AND name = $1 \
                         AND is_active = true ORDER BY created_at, id LIMIT 1";

async fn find_key(db: &StorePool, name: &str) -> Result<Option<SigningKey>> {
    arsenal_store::query_as::<_, SigningKey>(KEY_QUERY)
        .bind(name)
        .fetch_optional(db)
        .await
        .map_err(|e| AppError::Database(e.to_string()))
}

/// The active repository-less key `name`, created (RSA 2048) on first use.
/// Of two keys created by a concurrent first use, both callers settle on the
/// older one.
pub async fn ensure_key(svc: &SigningService, db: &StorePool, name: &str) -> Result<SigningKey> {
    if let Some(key) = find_key(db, name).await? {
        return Ok(key);
    }
    svc.create_key(CreateKeyRequest {
        repository_id: None,
        name: name.to_string(),
        key_type: "rsa".into(),
        algorithm: "rsa2048".into(),
        uid_name: Some("Release Lifecycle".into()),
        uid_email: None,
        created_by: None,
    })
    .await?;
    find_key(db, name)
        .await?
        .ok_or_else(|| AppError::Internal(format!("Signing key {name} vanished")))
}

/// Sign the statement over `files` with the default key; answers the DSSE
/// envelope.
pub async fn sign_version(
    db: &StorePool,
    secret: &str,
    files: &[ManifestEntry],
    predicate: &Value,
) -> Result<Value> {
    sign_statement(db, secret, &statement(files, predicate)).await
}

/// Sign any in-toto `statement` with the default key; answers the DSSE
/// envelope (also used for system evidence, task 5.2).
pub async fn sign_statement(db: &StorePool, secret: &str, statement: &Value) -> Result<Value> {
    let svc = SigningService::new(db.clone(), secret);
    let key = ensure_key(&svc, db, DEFAULT_KEY).await?;
    let payload = serde_json::to_vec(statement).map_err(|e| AppError::Internal(e.to_string()))?;
    envelope(&payload, DEFAULT_KEY, |pae| svc.sign_with_key(&key, pae))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::lifecycle::bundles::store::{NewFile, SourceFile};
    use uuid::Uuid;

    fn file(repo: &str, path: &str, sha: &str) -> ManifestEntry {
        ManifestEntry::from(&new_file(repo, path, sha))
    }

    fn new_file(repo: &str, path: &str, sha: &str) -> NewFile {
        NewFile {
            source: SourceFile {
                repository_id: Uuid::nil(),
                repository_key: repo.into(),
                repo_type: "local".into(),
                visibility: "private".into(),
                storage: crate::storage::StorageLocation {
                    backend: "filesystem".into(),
                    path: "/tmp".into(),
                },
                package_type: "generic".into(),
                artifact_id: Uuid::nil(),
                path: path.into(),
                name: path.into(),
                version: None,
                sha256: sha.into(),
                sha1: None,
                md5: None,
                size: 1,
                content_type: "text/plain".into(),
                storage_key: path.into(),
            },
            bundle_path: format!("rb/1/artifacts/generic/{path}"),
            bundle_storage_key: "k".into(),
            build_refs: serde_json::json!([]),
        }
    }

    #[test]
    fn pae_follows_dsse_v1() {
        // Example from the DSSE protocol spec.
        assert_eq!(
            pae("http://example.com/HelloWorld", b"hello world"),
            b"DSSEv1 29 http://example.com/HelloWorld 11 hello world".to_vec()
        );
        assert_eq!(pae("", b""), b"DSSEv1 0  0 ".to_vec());
    }

    #[test]
    fn statement_has_one_subject_per_file() {
        let s = statement(
            &[file("r", "a/s.txt", "aa"), file("q", "b.bin", "bb")],
            &json!({"x": 1}),
        );
        assert_eq!(s["_type"], STATEMENT_TYPE);
        assert_eq!(s["predicateType"], PREDICATE_TYPE);
        assert_eq!(s["predicate"]["x"], 1);
        assert_eq!(s["subject"][0]["digest"]["sha256"], "aa");
        assert_eq!(s["subject"][0]["uri"], "r/a/s.txt");
        assert_eq!(s["subject"][1]["name"], "b.bin");
    }

    #[test]
    fn envelope_signs_the_pae() {
        let b64 = base64::engine::general_purpose::STANDARD;
        let env = envelope(b"{}", DEFAULT_KEY, |data| {
            assert_eq!(data, pae(PAYLOAD_TYPE, b"{}").as_slice());
            Ok(b"sig".to_vec())
        })
        .unwrap();
        assert_eq!(env["payloadType"], PAYLOAD_TYPE);
        assert_eq!(env["payload"], b64.encode("{}"));
        assert_eq!(env["signatures"][0]["keyid"], DEFAULT_KEY);
        assert_eq!(env["signatures"][0]["sig"], b64.encode("sig"));
        let err = envelope(b"{}", "k", |_| Err(AppError::Internal("no".into())));
        assert!(err.is_err());
    }

    #[tokio::test]
    async fn default_key_is_created_once_and_signs() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let secret = "lc-sign-test-secret-at-least-32-bytes";
        let name = format!("lc-test-{}", Uuid::new_v4().simple());
        let svc = SigningService::new(db.clone(), secret);
        let a = ensure_key(&svc, &db, &name).await.unwrap();
        let b = ensure_key(&svc, &db, &name).await.unwrap();
        assert_eq!(a.id, b.id);
        let env = envelope(b"{}", &name, |d| svc.sign_with_key(&a, d)).unwrap();
        assert!(!env["signatures"][0]["sig"].as_str().unwrap().is_empty());
        arsenal_store::query("DELETE FROM signing_keys WHERE id = $1")
            .bind(a.id)
            .execute(&db)
            .await
            .ok();
    }
}
