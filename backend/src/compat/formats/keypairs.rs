//! Key pairs (`api/security/keypair`, plan F0.6).
//!
//! - `POST /artifactory/api/security/keypair` registers a named GPG or RSA
//!   key pair (`pairName`, `pairType`, `alias`, `privateKey`, `publicKey`,
//!   `passphrase`): `201`. The key material is checked before it is stored
//!   (the private key parses and signs, the public key is its own).
//! - `GET`/`DELETE .../keypair/<name>`: the pair without its private key;
//!   a pair a repository still signs with is not deleted (`400`).
//! - `GET .../keypair/public/repositories/<key>`: the public key the
//!   repository signs its metadata with, as text.
//! - `GET /artifactory/api/v2/repositories/<key>/keyPairs/primary/public`:
//!   the same, or `400` "not containing primary Key Pair" when it has none.
//!
//! A key pair is a native `signing_keys` row (review finding 4 of wave
//! `formats`): `pairName` is its name, `pairType` its `key_type`, and the key
//! material is stored in the native at-rest form ([`sign::gpg_native`],
//! [`sign::rsa_native`]). Only the Artifactory name and alias live in
//! `compat_fmt_keypair_names`. A pair therefore shows in the native key
//! admin, audit and rotation; after a native rotation its name stands for
//! the successor key.
//!
//! A repository's `primaryKeyPairRef` is mirrored onto its native
//! `repository_signing_config` ([`sync_repo`], hook H7), and the metadata
//! indexers sign with the repository's native metadata key ([`for_repo`]):
//! one key per repository, whichever API built its index.

use std::collections::HashSet;

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use pgp::SignedSecretKey;
use rsa::RsaPrivateKey;
use serde_json::{json, Map, Value};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::security::{db_err, parse_object, text_ok, ApiResult};
use crate::error::AppError;
use crate::services::encryption::CredentialEncryption;
use crate::services::signing_service::RsaDigest;

use crate::compat::later::keypairs_ext;

use super::lang::readable;
use super::sign;

/// `pairType` of a key pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairType {
    Gpg,
    Rsa,
}

impl PairType {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_uppercase().as_str() {
            "GPG" => Some(Self::Gpg),
            "RSA" => Some(Self::Rsa),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gpg => "GPG",
            Self::Rsa => "RSA",
        }
    }

    /// The `signing_keys.key_type` a pair of this type is stored as.
    pub fn key_type(self) -> &'static str {
        match self {
            Self::Gpg => "gpg",
            Self::Rsa => "rsa",
        }
    }

    /// The pair type of a native key family. A native `ed25519` row holds an
    /// RSA key (see `signing_service::validate_key_spec`).
    pub fn of_key_type(key_type: &str) -> Option<Self> {
        match key_type {
            "gpg" => Some(Self::Gpg),
            "rsa" | "ed25519" => Some(Self::Rsa),
            _ => None,
        }
    }
}

/// A validated create request.
#[derive(Debug)]
pub struct NewPair {
    pub name: String,
    pub pair_type: PairType,
    pub alias: String,
    pub private_key: Zeroizing<String>,
    pub public_key: Option<String>,
    pub passphrase: Zeroizing<String>,
}

fn str_field<'a>(body: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    body.get(field).and_then(Value::as_str)
}

/// What a create body's `pairType` asks for (REQ-LATER-MISC-007, 047).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairKind {
    /// A signing pair: a native key.
    Signing(PairType),
    /// `ECDSA`/`ED25519`: kept in [`keypairs_ext`], nothing signs with it.
    Stored(&'static str),
}

/// The `pairName` of a create body.
pub fn pair_name(body: &Map<String, Value>) -> Result<&str, String> {
    let name = str_field(body, "pairName")
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or("pairName is required")?;
    if name.contains('/') || name.len() > 255 {
        return Err(format!("Invalid key pair name '{name}'"));
    }
    Ok(name)
}

/// The kind of a create body's `pairType`, with the original's refusals.
pub fn pair_kind(body: &Map<String, Value>) -> Result<PairKind, String> {
    let t = str_field(body, "pairType")
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or("key pair type is required")?;
    if let Some(p) = PairType::parse(t) {
        return Ok(PairKind::Signing(p));
    }
    keypairs_ext::stored_type(t)
        .map(PairKind::Stored)
        .ok_or_else(|| {
            format!("Key Pair supported type is RSA/GPG/ECDSA/ED25519 only, request type is: {t}")
        })
}

/// Validate the fields of a signing pair's create body (key material is
/// checked by [`check_material`]).
pub fn parse_create(body: &Map<String, Value>) -> Result<NewPair, String> {
    let name = pair_name(body)?;
    let PairKind::Signing(pair_type) = pair_kind(body)? else {
        return Err("Not a signing key pair type".into());
    };
    let private_key = str_field(body, "privateKey")
        .filter(|k| !k.trim().is_empty())
        .ok_or("privateKey is required")?;
    Ok(NewPair {
        name: name.to_string(),
        pair_type,
        alias: str_field(body, "alias").unwrap_or_default().to_string(),
        private_key: Zeroizing::new(private_key.to_string()),
        public_key: str_field(body, "publicKey").map(str::to_string),
        passphrase: Zeroizing::new(
            str_field(body, "passphrase")
                .unwrap_or_default()
                .to_string(),
        ),
    })
}

/// Check the key material of `pair`; returns the public key to store and the
/// private key in the native at-rest form.
///
/// A submitted public key is stored exactly as sent (trailing newline
/// included): the `jfrog/artifactory` provider compares the `publicKey` it
/// reads back byte for byte with its `file(...)` value, and any difference
/// replaces the pair on every plan (REQ-TF-105, REQ-TF-123).
pub fn check_material(pair: &NewPair) -> Result<(String, sign::NativeKey), String> {
    let (public, native) = check_key_material(pair)?;
    let public = match pair.public_key.as_deref() {
        Some(given) if !given.trim().is_empty() => given.to_string(),
        _ => public,
    };
    Ok((public, native))
}

fn check_key_material(pair: &NewPair) -> Result<(String, sign::NativeKey), String> {
    match pair.pair_type {
        PairType::Gpg => Ok((
            sign::check_gpg_pair(
                &pair.private_key,
                pair.public_key.as_deref(),
                &pair.passphrase,
            )?,
            sign::gpg_native(&pair.private_key, &pair.passphrase)?,
        )),
        PairType::Rsa => Ok((
            sign::check_rsa_pair(&pair.private_key, pair.public_key.as_deref())?,
            sign::rsa_native(&pair.private_key)?,
        )),
    }
}

/// The document `GET keypair/<name>` answers: never the private key.
pub fn pair_document(name: &str, pair_type: &str, alias: &str, public_key: &str) -> Value {
    json!({
        "pairName": name,
        "pairType": pair_type,
        "alias": alias,
        "publicKey": public_key,
    })
}

fn encryption(state: &SharedState) -> CredentialEncryption {
    CredentialEncryption::from_passphrase(&state.config.jwt_secret)
}

/// `$sql` over `chain`: the native keys pair `$1` stands for, oldest first
/// (`depth`): the key it was created as, then the successors native
/// rotations made of it. A macro, so the query stays a static string.
macro_rules! with_chain {
    ($sql:literal) => {
        concat!(
            "WITH RECURSIVE chain (id, depth) AS ( \
     SELECT signing_key_id, 0 FROM compat_fmt_keypair_names WHERE pair_name = $1 \
     UNION ALL \
     SELECT k.id, c.depth + 1 FROM signing_keys k JOIN chain c ON k.rotated_from = c.id \
     WHERE c.depth < 32) ",
            $sql
        )
    };
}

/// Names of the existing key pairs, signing and stored (validation of
/// `primaryKeyPairRef`).
pub async fn names(state: &SharedState) -> Result<HashSet<String>, ArtifactoryError> {
    let names: Vec<String> =
        arsenal_store::query_scalar("SELECT pair_name FROM compat_fmt_keypair_names")
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?;
    Ok(names
        .into_iter()
        .chain(keypairs_ext::names(state).await?)
        .collect())
}

/// A public key as served in a text body: with a final newline, like the
/// PEM file it was registered from.
pub fn pem_text(public: String) -> String {
    if public.ends_with('\n') {
        public
    } else {
        public + "\n"
    }
}

/// The `409` for a taken `pairName`.
pub fn duplicate(name: &str) -> ArtifactoryError {
    ArtifactoryError::new(
        StatusCode::CONFLICT,
        format!("Key Pair {name} already exists"),
    )
}

pub fn created_text(name: &str) -> String {
    format!("Key '{name}' Created Successfully.")
}

pub fn deleted_text(name: &str) -> String {
    format!("Key '{name}' Deleted Successfully.")
}

pub fn no_such(name: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!("No such key pair '{name}'"))
}

/// Unlocked signing material of a key pair.
pub enum Signer {
    Gpg {
        key: Box<SignedSecretKey>,
        passphrase: Zeroizing<String>,
    },
    Rsa(Box<RsaPrivateKey>),
}

/// A stored key pair, decrypted for signing.
pub struct KeyPair {
    pub name: String,
    pub pair_type: PairType,
    pub public_key: String,
    pub signer: Signer,
}

impl KeyPair {
    fn gpg(&self) -> Result<(&SignedSecretKey, &str), String> {
        match &self.signer {
            Signer::Gpg { key, passphrase } => Ok((key, passphrase.as_str())),
            Signer::Rsa(_) => Err(format!("Key pair '{}' is not a GPG key pair", self.name)),
        }
    }

    /// Armored detached signature (`Release.gpg`, `repomd.xml.asc`).
    pub fn detached(&self, data: &[u8]) -> Result<String, String> {
        let (key, pw) = self.gpg()?;
        sign::gpg_detached(key, pw, data)
    }

    /// Clear-signed message (`InRelease`).
    pub fn clearsign(&self, text: &str) -> Result<String, String> {
        let (key, pw) = self.gpg()?;
        sign::gpg_clearsign(key, pw, text)
    }

    /// Raw RSA PKCS#1 v1.5 signature (APKINDEX: SHA-1, hex: SHA-512).
    pub fn rsa(&self, data: &[u8], digest: RsaDigest) -> Result<Vec<u8>, String> {
        match &self.signer {
            Signer::Rsa(key) => Ok(sign::rsa_sign(key, data, digest)),
            Signer::Gpg { .. } => Err(format!("Key pair '{}' is not an RSA key pair", self.name)),
        }
    }
}

/// A native key as the signers need it: name, `key_type`, public key,
/// encrypted private key and, for a key moved from `compat_fmt_keypairs`
/// only, its encrypted passphrase.
type KeyRow = (String, String, String, Vec<u8>, Option<Vec<u8>>);

/// Decrypt and parse a native key row.
fn unlock(state: &SharedState, row: KeyRow) -> Result<KeyPair, AppError> {
    let (name, key_type, public_key, private_enc, pass_enc) = row;
    let enc = encryption(state);
    let decrypt = |data: &[u8]| -> Result<Zeroizing<String>, AppError> {
        let plain = Zeroizing::new(
            enc.decrypt(data)
                .map_err(|e| AppError::Internal(format!("Failed to decrypt key pair: {e}")))?,
        );
        String::from_utf8(plain.to_vec())
            .map(Zeroizing::new)
            .map_err(|_| AppError::Internal("Key pair is not UTF-8".into()))
    };
    let private = decrypt(&private_enc)?;
    let pair_type = PairType::of_key_type(&key_type)
        .ok_or_else(|| AppError::Internal(format!("Unknown signing key type {key_type}")))?;
    let signer = match pair_type {
        PairType::Gpg => Signer::Gpg {
            key: Box::new(sign::import_armored(&private).map_err(AppError::Internal)?),
            passphrase: match pass_enc {
                Some(p) => decrypt(&p)?,
                None => Zeroizing::new(String::new()),
            },
        },
        PairType::Rsa => Signer::Rsa(Box::new(
            sign::rsa_private(&private).map_err(AppError::Internal)?,
        )),
    };
    Ok(KeyPair {
        name,
        pair_type,
        public_key,
        signer,
    })
}

/// The key repository `key` signs its metadata with, if any: its native
/// metadata key (`repository_signing_config` with `sign_metadata`, an active
/// key), the one the native indexers sign with too.
pub async fn for_repo(state: &SharedState, key: &str) -> Result<Option<KeyPair>, AppError> {
    let row: Option<KeyRow> = arsenal_store::query_as(
        "SELECT COALESCE(n.pair_name, k.name), k.key_type, k.public_key_pem, \
                k.private_key_enc, n.passphrase_enc \
         FROM repositories r \
         JOIN repository_signing_config c ON c.repository_id = r.id AND c.sign_metadata \
         JOIN signing_keys k ON k.id = c.signing_key_id AND k.is_active \
         LEFT JOIN compat_fmt_keypair_names n ON n.signing_key_id = k.id \
         WHERE r.key = $1",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await?;
    row.map(|row| unlock(state, row)).transpose()
}

/// The `primaryKeyPairRef` of a repository configuration, `None` when unset.
fn primary_of(config: &Map<String, Value>) -> Option<&str> {
    config
        .get("primaryKeyPairRef")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
}

/// Mirror a change of `primaryKeyPairRef` onto the repository's native
/// signing configuration (hook H7, review finding 4). Setting it points
/// `repository_signing_config` at the pair's current key, with metadata
/// signing on; clearing it turns metadata signing off. An unchanged
/// reference leaves the native configuration alone, so a key assigned
/// natively later is not overwritten by an unrelated update.
pub async fn sync_repo(
    state: &SharedState,
    repo_id: Uuid,
    before: Option<&Map<String, Value>>,
    after: &Map<String, Value>,
) -> Result<(), AppError> {
    let now = primary_of(after);
    if before.and_then(primary_of) == now {
        return Ok(());
    }
    match now {
        Some(name) => {
            arsenal_store::query(with_chain!(
                "INSERT INTO repository_signing_config \
                 (repository_id, signing_key_id, sign_metadata) \
                 SELECT $2, cur.id, true \
                 FROM (SELECT id FROM chain ORDER BY depth DESC LIMIT 1) cur \
                 ON CONFLICT (repository_id) DO UPDATE \
                 SET signing_key_id = EXCLUDED.signing_key_id, sign_metadata = true, \
                     updated_at = now()"
            ))
            .bind(name)
            .bind(repo_id)
            .execute(&state.db)
            .await?;
        }
        None => {
            arsenal_store::query(
                "UPDATE repository_signing_config \
                 SET signing_key_id = NULL, sign_metadata = false, updated_at = now() \
                 WHERE repository_id = $1",
            )
            .bind(repo_id)
            .execute(&state.db)
            .await?;
        }
    }
    Ok(())
}

/// Public key of a repository's metadata key, or the error to answer.
async fn repo_public_key(state: &SharedState, key: &str) -> ApiResult<String> {
    let row: Option<(Option<String>,)> = arsenal_store::query_as(
        "SELECT k.public_key_pem FROM repositories r \
         LEFT JOIN repository_signing_config c ON c.repository_id = r.id AND c.sign_metadata \
         LEFT JOIN signing_keys k ON k.id = c.signing_key_id AND k.is_active \
         WHERE r.key = $1",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?;
    match row {
        None => Err(ArtifactoryError::not_found(format!(
            "Repository '{key}' not found"
        ))),
        Some((None,)) => Err(ArtifactoryError::bad_request(format!(
            "Repo '{key}' Not containing primary Key Pair"
        ))),
        Some((Some(public),)) => Ok(public),
    }
}

async fn create(
    CompatAdmin(auth): CompatAdmin,
    State(state): State<SharedState>,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_object(&body)?;
    let name = pair_name(&body).map_err(ArtifactoryError::bad_request)?;
    let kind = pair_kind(&body).map_err(ArtifactoryError::bad_request)?;
    if names(&state).await?.contains(name) {
        return Err(duplicate(name));
    }
    if let PairKind::Stored(pair_type) = kind {
        if !keypairs_ext::create(&state, name, pair_type, &body, auth.user_id).await? {
            return Err(duplicate(name));
        }
        return Ok(text_ok(StatusCode::CREATED, created_text(name)));
    }
    let pair = parse_create(&body).map_err(ArtifactoryError::bad_request)?;
    let (pair, checked) = tokio::task::spawn_blocking(move || {
        let checked = check_material(&pair);
        (pair, checked)
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?;
    let (public, native) = checked.map_err(ArtifactoryError::bad_request)?;
    let id = Uuid::new_v4();
    let mut tx = state.db.begin().await.map_err(db_err)?;
    arsenal_store::query(
        "INSERT INTO signing_keys (id, repository_id, name, key_type, fingerprint, key_id, \
             public_key_pem, private_key_enc, algorithm, is_active, created_by) \
         VALUES ($1, NULL, $2, $3, $4, $5, $6, $7, $8, true, $9)",
    )
    .bind(id)
    .bind(&pair.name)
    .bind(pair.pair_type.key_type())
    .bind(&native.fingerprint)
    .bind(&native.key_id)
    .bind(&public)
    .bind(encryption(&state).encrypt(native.private.as_bytes()))
    .bind(native.algorithm)
    .bind(auth.user_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    let named = arsenal_store::query(
        "INSERT INTO compat_fmt_keypair_names (pair_name, signing_key_id, alias) \
         VALUES ($1, $2, $3) ON CONFLICT (pair_name) DO NOTHING",
    )
    .bind(&pair.name)
    .bind(id)
    .bind(&pair.alias)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    if named.rows_affected() == 0 {
        // Dropping the transaction rolls the key row back.
        return Err(duplicate(&pair.name));
    }
    arsenal_store::query(
        "INSERT INTO signing_key_audit (signing_key_id, action, performed_by, details) \
         VALUES ($1, 'created', $2, $3)",
    )
    .bind(id)
    .bind(auth.user_id)
    .bind(json!({
        "source": "artifactory-keypair-api",
        "pairName": pair.name,
        "alias": pair.alias,
    }))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(text_ok(StatusCode::CREATED, created_text(&pair.name)))
}

/// The document of pair `name` (its newest key after rotations), if any.
async fn pair_of(state: &SharedState, name: &str) -> ApiResult<Option<Value>> {
    let row: Option<(String, String, String, String)> = arsenal_store::query_as(with_chain!(
        "SELECT n.pair_name, k.key_type, n.alias, k.public_key_pem \
         FROM chain JOIN signing_keys k ON k.id = chain.id \
         JOIN compat_fmt_keypair_names n ON n.pair_name = $1 \
         ORDER BY chain.depth DESC LIMIT 1"
    ))
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .map_err(db_err)?;
    if let Some((name, key_type, alias, public)) = row {
        let pair_type = PairType::of_key_type(&key_type)
            .map(PairType::as_str)
            .unwrap_or_default();
        return Ok(Some(pair_document(&name, pair_type, &alias, &public)));
    }
    // ECDSA/ED25519 pairs live in the later-misc store (wave rest).
    Ok(keypairs_ext::get(state, name)
        .await?
        .map(|(n, t, a, p)| pair_document(&n, &t, &a, &p)))
}

async fn get_one(
    _: CompatAdmin,
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    let doc = pair_of(&state, &name)
        .await?
        .ok_or_else(|| ArtifactoryError::not_found(format!("No such key pair '{name}'")))?;
    Ok(Json(doc).into_response())
}

/// `GET /artifactory/api/security/keypair`: every pair, by name, never a
/// private key. Any authenticated user may list them (REQ-LATER-MISC-007);
/// the Terraform `keypair` resource reads the list (REQ-TF-105).
async fn list(_: CompatUser, State(state): State<SharedState>) -> ApiResult<Response> {
    let mut names: Vec<String> = names(&state).await?.into_iter().collect();
    names.sort();
    names.dedup();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        if let Some(doc) = pair_of(&state, &name).await? {
            out.push(doc);
        }
    }
    Ok(Json(Value::Array(out)).into_response())
}

/// Keys of the repositories that sign with pair `name`: their
/// `primaryKeyPairRef` names it, or their native signing configuration
/// points at a key it stands for. A repository whose delete job is still
/// running (renamed `~deleting~<job>`) signs nothing any more and does not
/// count: Terraform destroys the repositories and then the pair in one run
/// (REQ-TF-105).
async fn referencing(state: &SharedState, name: &str) -> ApiResult<Vec<String>> {
    arsenal_store::query_scalar(with_chain!(
        "SELECT r.key FROM repositories r WHERE r.id IN ( \
             SELECT repository_id FROM compat_repo_config \
             WHERE config->>'primaryKeyPairRef' = $1 \
                OR config->>'secondaryKeyPairRef' = $1 \
             UNION SELECT repository_id FROM repository_signing_config \
             WHERE signing_key_id IN (SELECT id FROM chain)) \
           AND r.key NOT LIKE '~deleting~%' \
         ORDER BY r.key"
    ))
    .bind(name)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

/// The refusal to delete a key pair repositories still sign with (review
/// finding 12): deleting it would silently stop their metadata signing.
pub fn in_use_refusal(name: &str, keys: &[String]) -> Option<ArtifactoryError> {
    (!keys.is_empty()).then(|| {
        ArtifactoryError::bad_request(format!(
            "KeyPair '{name}' is the primary key pair of repositories: {}",
            keys.join(", ")
        ))
    })
}

/// Deletes the native keys pair `name` stands for; returns how many went.
/// The pair's keys go as a native key deletion does: the name row,
/// attestations and audit rows cascade. Only repositories whose delete job
/// is still running can point at them here (`referencing` refused every
/// other one), so their signing configuration lets go of the key first
/// instead of failing the delete on its foreign key (REQ-TF-105).
async fn delete_chain(
    db: &arsenal_store::StorePool,
    name: &str,
) -> Result<u64, arsenal_store::Error> {
    let mut tx = db.begin().await?;
    arsenal_store::query(with_chain!(
        "UPDATE repository_signing_config SET signing_key_id = NULL, updated_at = NOW() \
         WHERE signing_key_id IN (SELECT id FROM chain)"
    ))
    .bind(name)
    .execute(&mut *tx)
    .await?;
    let deleted = arsenal_store::query(with_chain!(
        "DELETE FROM signing_keys WHERE id IN (SELECT id FROM chain)"
    ))
    .bind(name)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(deleted)
}

async fn delete(
    _: CompatAdmin,
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    if let Some(refused) = in_use_refusal(&name, &referencing(&state, &name).await?) {
        return Err(refused);
    }
    // Native keys first (signing config released, REQ-TF-105); an
    // ECDSA/ED25519 pair lives in the later wave's store.
    if delete_chain(&state.db, &name).await.map_err(db_err)? == 0
        && !keypairs_ext::delete(&state, &name).await?
    {
        return Err(no_such(&name));
    }
    Ok(text_ok(StatusCode::OK, deleted_text(&name)))
}

async fn repo_public(
    State(state): State<SharedState>,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Response {
    // Read on the repository before anything about it is answered: a
    // missing and a hidden repository answer alike (review finding 3).
    if let Err(refused) = readable(&headers, &key).await {
        return refused;
    }
    match repo_public_key(&state, &key).await {
        Ok(public) => text_ok(StatusCode::OK, pem_text(public)),
        // Without a primary key pair there is nothing to serve.
        Err(e) if e.status == StatusCode::BAD_REQUEST => {
            ArtifactoryError::not_found(format!("No key pair found for repo '{key}'"))
                .into_response()
        }
        Err(e) => e.into_response(),
    }
}

async fn v2_primary_public(
    State(state): State<SharedState>,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    if let Err(refused) = readable(&headers, &key).await {
        return Ok(refused);
    }
    Ok(text_ok(
        StatusCode::OK,
        pem_text(repo_public_key(&state, &key).await?),
    ))
}

/// Key pair routes, merged into [`super::rest_routes`]. Exact paths only:
/// `api/security/*` is the MVP's security area.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/security/keypair", get(list).post(create))
        // The Terraform provider creates with a trailing slash (REQ-TF-105).
        .route("/artifactory/api/security/keypair/", get(list).post(create))
        .route(
            "/artifactory/api/security/keypair/{name}",
            get(get_one).delete(delete),
        )
        .route(
            "/artifactory/api/security/keypair/public/repositories/{key}",
            get(repo_public),
        )
        .route(
            "/artifactory/api/v2/repositories/{key}/keyPairs/primary/public",
            get(v2_primary_public),
        )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs1::EncodeRsaPrivateKey;
    use rsa::pkcs8::{EncodePublicKey, LineEnding};

    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_referenced_pair_is_not_deleted() {
        assert!(in_use_refusal("k", &[]).is_none());
        let e = in_use_refusal("k", &["deb".into(), "rpm".into()]).unwrap();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.body().to_string().contains("deb, rpm"));
    }

    /// REQ-TF-105: Terraform destroys the repositories and then the pair; a
    /// repository whose delete job is still running (`~deleting~<job>`) no
    /// longer holds the pair.
    #[tokio::test]
    async fn a_repository_being_deleted_does_not_hold_its_pair() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(fx) = tdh::Fixture::setup("local", "generic").await else {
            return;
        };
        let pair = format!("kp-{}", fx.repo_id.simple());
        arsenal_store::query(
            "INSERT INTO compat_repo_config (repository_id, rclass, package_type, config) \
             VALUES ($1, 'local', 'generic', jsonb_build_object('primaryKeyPairRef', $2::text)) \
             ON CONFLICT (repository_id) DO UPDATE SET config = EXCLUDED.config",
        )
        .bind(fx.repo_id)
        .bind(&pair)
        .execute(&fx.pool)
        .await
        .unwrap();
        assert_eq!(
            referencing(&fx.state, &pair).await.unwrap(),
            vec![fx.repo_key.clone()]
        );
        arsenal_store::query("UPDATE repositories SET key = $2 WHERE id = $1")
            .bind(fx.repo_id)
            .bind(format!("~deleting~{}", fx.repo_id))
            .execute(&fx.pool)
            .await
            .unwrap();
        assert!(referencing(&fx.state, &pair).await.unwrap().is_empty());
        fx.teardown().await;
    }

    /// REQ-TF-105: the signing configuration of a repository whose delete
    /// job is still running lets go of the key, so the pair delete succeeds
    /// instead of failing on `repository_signing_config`'s foreign key.
    #[tokio::test]
    async fn deleting_a_pair_releases_signing_config_of_a_deleting_repository() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(fx) = tdh::Fixture::setup("local", "generic").await else {
            return;
        };
        let pair = format!("kp-{}", fx.repo_id.simple());
        let key_id = Uuid::new_v4();
        arsenal_store::query(
            "INSERT INTO signing_keys (id, name, key_type, public_key_pem, private_key_enc) \
             VALUES ($1, $2, 'rsa', 'pem', '\\x00')",
        )
        .bind(key_id)
        .bind(&pair)
        .execute(&fx.pool)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO compat_fmt_keypair_names (pair_name, signing_key_id, alias) \
             VALUES ($1, $2, $1)",
        )
        .bind(&pair)
        .bind(key_id)
        .execute(&fx.pool)
        .await
        .unwrap();
        arsenal_store::query(
            "INSERT INTO repository_signing_config (repository_id, signing_key_id) \
             VALUES ($1, $2)",
        )
        .bind(fx.repo_id)
        .bind(key_id)
        .execute(&fx.pool)
        .await
        .unwrap();
        arsenal_store::query("UPDATE repositories SET key = $2 WHERE id = $1")
            .bind(fx.repo_id)
            .bind(format!("~deleting~{}", fx.repo_id))
            .execute(&fx.pool)
            .await
            .unwrap();
        assert!(referencing(&fx.state, &pair).await.unwrap().is_empty());
        assert_eq!(delete_chain(&fx.pool, &pair).await.unwrap(), 1);
        let held: Option<Uuid> = arsenal_store::query_scalar(
            "SELECT signing_key_id FROM repository_signing_config WHERE repository_id = $1",
        )
        .bind(fx.repo_id)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
        assert_eq!(held, None);
        assert_eq!(delete_chain(&fx.pool, &pair).await.unwrap(), 0);
        fx.teardown().await;
    }

    #[test]
    fn pair_type_parses_case_insensitively() {
        assert_eq!(PairType::parse("gpg"), Some(PairType::Gpg));
        assert_eq!(PairType::parse("RSA"), Some(PairType::Rsa));
        assert_eq!(PairType::parse("SSH"), None);
        assert_eq!(PairType::Gpg.as_str(), "GPG");
        assert_eq!(PairType::Rsa.as_str(), "RSA");
    }

    #[test]
    fn create_body_requires_name_type_and_private_key() {
        let ok = json!({"pairName": "k", "pairType": "RSA", "privateKey": "x"});
        let p = parse_create(&obj(ok)).unwrap();
        assert_eq!(p.name, "k");
        assert_eq!(p.alias, "");
        assert!(p.public_key.is_none());
        for (body, msg) in [
            (json!({"pairType": "RSA", "privateKey": "x"}), "pairName"),
            (
                json!({"pairName": " ", "pairType": "RSA", "privateKey": "x"}),
                "pairName",
            ),
            (
                json!({"pairName": "a/b", "pairType": "RSA", "privateKey": "x"}),
                "Invalid",
            ),
            (
                json!({"pairName": "k", "pairType": "X", "privateKey": "x"}),
                "Key Pair supported type is RSA/GPG/ECDSA/ED25519 only, request type is: X",
            ),
            (json!({"pairName": "k"}), "key pair type is required"),
            (
                json!({"pairName": "k", "pairType": "ECDSA", "privateKey": "x"}),
                "Not a signing",
            ),
            (json!({"pairName": "k", "pairType": "GPG"}), "privateKey"),
        ] {
            assert!(parse_create(&obj(body)).unwrap_err().contains(msg), "{msg}");
        }
    }

    #[test]
    fn pair_kinds_and_texts_follow_the_original() {
        let kind = |t: Value| pair_kind(&obj(json!({"pairName": "k", "pairType": t})));
        assert_eq!(kind(json!("rsa")), Ok(PairKind::Signing(PairType::Rsa)));
        assert_eq!(kind(json!("ECDSA")), Ok(PairKind::Stored("ECDSA")));
        assert_eq!(kind(json!("ED25519")), Ok(PairKind::Stored("ED25519")));
        assert_eq!(
            kind(json!("EC")).unwrap_err(),
            "Key Pair supported type is RSA/GPG/ECDSA/ED25519 only, request type is: EC"
        );
        assert_eq!(kind(json!("")).unwrap_err(), "key pair type is required");
        assert_eq!(created_text("k"), "Key 'k' Created Successfully.");
        assert_eq!(deleted_text("k"), "Key 'k' Deleted Successfully.");
        assert_eq!(duplicate("k").status, StatusCode::CONFLICT);
        assert!(duplicate("k")
            .body()
            .to_string()
            .contains("Key Pair k already exists"));
        assert!(no_such("k")
            .body()
            .to_string()
            .contains("No such key pair 'k'"));
        assert_eq!(pem_text("A".into()), "A\n");
        assert_eq!(pem_text("A\n".into()), "A\n");
    }

    #[test]
    fn material_is_checked_per_type() {
        let rsa = sign::tests::rsa_key().to_pkcs1_pem(LineEnding::LF).unwrap();
        let body = json!({"pairName": "k", "pairType": "RSA", "privateKey": rsa.as_str()});
        let (pem, native) = check_material(&parse_create(&obj(body)).unwrap()).unwrap();
        assert!(pem.contains("BEGIN PUBLIC KEY"));
        assert!(native.private.contains("BEGIN PRIVATE KEY"));
        let (sec, public) = sign::tests::gpg_key(None);
        let body = json!({"pairName": "g", "pairType": "GPG", "privateKey": sec,
                          "publicKey": public, "passphrase": ""});
        assert_eq!(
            check_material(&parse_create(&obj(body)).unwrap())
                .unwrap()
                .0,
            public
        );
        let body = json!({"pairName": "g", "pairType": "GPG", "privateKey": rsa.as_str()});
        assert!(check_material(&parse_create(&obj(body)).unwrap()).is_err());
    }

    #[test]
    fn a_submitted_public_key_is_stored_verbatim() {
        // REQ-TF-105/123: the provider reads `publicKey` back and compares
        // it byte for byte with its `file(...)` value (trailing newline).
        let key = sign::tests::rsa_key();
        let private = key.to_pkcs1_pem(LineEnding::LF).unwrap();
        let public = rsa::RsaPublicKey::from(&key)
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        let given = format!("{}\n\n", public.trim_end());
        let body = json!({"pairName": "k", "pairType": "RSA",
                          "privateKey": private.as_str(), "publicKey": given});
        let (stored, _) = check_material(&parse_create(&obj(body)).unwrap()).unwrap();
        assert_eq!(stored, given);
        // a blank public key is derived from the private key
        let body = json!({"pairName": "k", "pairType": "RSA",
                          "privateKey": private.as_str(), "publicKey": "  "});
        let (stored, _) = check_material(&parse_create(&obj(body)).unwrap()).unwrap();
        assert!(stored.starts_with("-----BEGIN PUBLIC KEY-----"));
    }

    #[test]
    fn key_pairs_sign_with_their_own_kind_only() {
        let (sec, public) = sign::tests::gpg_key(None);
        let gpg = KeyPair {
            name: "g".into(),
            pair_type: PairType::Gpg,
            public_key: public.clone(),
            signer: Signer::Gpg {
                key: Box::new(sign::import_armored(&sec).unwrap()),
                passphrase: Zeroizing::new(String::new()),
            },
        };
        let sig = gpg.detached(b"x").unwrap();
        crate::services::signing_service::verify_detached(&public, b"x", &sig).unwrap();
        assert!(gpg.clearsign("x\n").unwrap().contains("SIGNED MESSAGE"));
        assert!(gpg.rsa(b"x", RsaDigest::Sha1).is_err());
        let rsa = KeyPair {
            name: "r".into(),
            pair_type: PairType::Rsa,
            public_key: String::new(),
            signer: Signer::Rsa(Box::new(sign::tests::rsa_key())),
        };
        assert_eq!(rsa.rsa(b"x", RsaDigest::Sha1).unwrap().len(), 128);
        assert!(rsa.detached(b"x").is_err());
        assert!(rsa.clearsign("x").is_err());
    }

    #[test]
    fn documents_never_carry_the_private_key() {
        let d = pair_document("k", "GPG", "a", "PUB");
        assert_eq!(d["pairType"], "GPG");
        assert_eq!(d["publicKey"], "PUB");
        assert!(d.get("privateKey").is_none());
    }

    #[test]
    fn native_key_families_map_onto_pair_types() {
        assert_eq!(PairType::Gpg.key_type(), "gpg");
        assert_eq!(PairType::Rsa.key_type(), "rsa");
        assert_eq!(PairType::of_key_type("gpg"), Some(PairType::Gpg));
        assert_eq!(PairType::of_key_type("rsa"), Some(PairType::Rsa));
        assert_eq!(PairType::of_key_type("ed25519"), Some(PairType::Rsa));
        assert_eq!(PairType::of_key_type("x509"), None);
    }

    #[test]
    fn primary_ref_is_unset_when_empty_or_absent() {
        assert_eq!(
            primary_of(&obj(json!({"primaryKeyPairRef": "kp"}))),
            Some("kp")
        );
        assert_eq!(primary_of(&obj(json!({"primaryKeyPairRef": ""}))), None);
        assert_eq!(primary_of(&obj(json!({"primaryKeyPairRef": null}))), None);
        assert_eq!(primary_of(&obj(json!({}))), None);
    }

    #[tokio::test]
    async fn routes_build() {
        let _: Router<SharedState> = routes().merge(crate::compat::security::routes());
    }
}
