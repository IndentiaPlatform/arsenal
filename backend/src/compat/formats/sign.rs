//! Signing generated metadata with a repository's key pair (plan F0.6).
//!
//! Pure helpers over imported key material (no database): parsing the keys a
//! `POST api/security/keypair` body carries, OpenPGP detached and clear-text
//! signatures (Debian `Release.gpg` / `InRelease`, `repomd.xml.asc`, opkg
//! `Packages.sig`) and raw RSA PKCS#1 v1.5 signatures (APKINDEX, hex).
//!
//! The OpenPGP signature configuration and armoring are the ones
//! `services::signing_service` uses for its own keys, so both paths emit the
//! same packets. Imported keys may be passphrase protected, which the
//! service's own keys never are: [`gpg_native`] removes the passphrase before
//! a key is stored as a native `signing_keys` row. The passphrase handed to
//! the signers here is empty for every stored key except one moved from the
//! retired `compat_fmt_keypairs` table (migration 707).

use pgp::composed::cleartext::CleartextSignedMessage;
use pgp::composed::{Deserializable, SignedPublicKey, StandaloneSignature};
use pgp::packet::SignatureType;
use pgp::types::{PublicKeyTrait, PublicParams};
use pgp::{ArmorOptions, SignedSecretKey};
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::pkcs1v15::SigningKey as RsaSigningKey;
use rsa::pkcs8::{
    DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, LineEnding,
};
use rsa::signature::{SignatureEncoding, Signer};
use rsa::traits::PublicKeyParts;
use rsa::{RsaPrivateKey, RsaPublicKey};
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use zeroize::Zeroizing;

use crate::services::signing_service::{
    armor_many, compute_fingerprint, derive_key_id, openpgp_signature_config, RsaDigest,
};

/// Why imported key material was refused or could not sign.
pub type SignResult<T> = Result<T, String>;

/// Parse an ASCII-armored OpenPGP secret key (`gpg --armor
/// --export-secret-keys`).
pub fn import_armored(armored: &str) -> SignResult<SignedSecretKey> {
    SignedSecretKey::from_string(armored.trim())
        .map(|(k, _)| k)
        .map_err(|e| format!("Invalid GPG private key: {e}"))
}

/// Parse an ASCII-armored OpenPGP public key.
pub fn import_armored_public(armored: &str) -> SignResult<SignedPublicKey> {
    SignedPublicKey::from_string(armored.trim())
        .map(|(k, _)| k)
        .map_err(|e| format!("Invalid GPG public key: {e}"))
}

/// The armored public half of an OpenPGP secret key.
pub fn armored_public_of(secret: &SignedSecretKey) -> SignResult<String> {
    SignedPublicKey::from(secret.clone())
        .to_armored_string(ArmorOptions::default())
        .map_err(|e| format!("Failed to armor GPG public key: {e}"))
}

/// Check an imported GPG key pair: the private key parses, the passphrase
/// unlocks it (a probe signature) and the public key, when given, is the
/// private key's. Returns the armored public key to store.
pub fn check_gpg_pair(private: &str, public: Option<&str>, passphrase: &str) -> SignResult<String> {
    let secret = import_armored(private)?;
    gpg_detached(&secret, passphrase, b"probe")
        .map_err(|_| "Unable to sign with the GPG private key: wrong passphrase?".to_string())?;
    match public.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            let pubkey = import_armored_public(p)?;
            if pubkey.fingerprint() != secret.fingerprint() {
                return Err("The GPG public key does not match the private key".into());
            }
            Ok(p.to_string())
        }
        None => armored_public_of(&secret),
    }
}

/// An ASCII-armored detached signature over `data` (binary signature type),
/// as in `Release.gpg`, `repomd.xml.asc`, `Packages.sig`.
pub fn gpg_detached(secret: &SignedSecretKey, passphrase: &str, data: &[u8]) -> SignResult<String> {
    let pw = passphrase.to_string();
    let signature = openpgp_signature_config(secret, SignatureType::Binary, None)
        .map_err(|e| e.to_string())?
        .sign(secret, move || pw, data)
        .map_err(|e| format!("Failed to sign: {e}"))?;
    armor_many(
        &[StandaloneSignature::new(signature)],
        pgp::armor::BlockType::Signature,
    )
    .map_err(|e| e.to_string())
}

/// An OpenPGP clear-signed message over `text`, as in `InRelease`.
pub fn gpg_clearsign(secret: &SignedSecretKey, passphrase: &str, text: &str) -> SignResult<String> {
    let config =
        openpgp_signature_config(secret, SignatureType::Text, None).map_err(|e| e.to_string())?;
    let pw = passphrase.to_string();
    CleartextSignedMessage::new_many(text, |normalized| {
        Ok(vec![config.sign(secret, move || pw, normalized)?])
    })
    .and_then(|msg| msg.to_armored_string(ArmorOptions::default()))
    .map_err(|e| format!("Failed to clear-sign: {e}"))
}

/// Parse an RSA private key in PKCS#1 (`BEGIN RSA PRIVATE KEY`, `openssl
/// genrsa -traditional`) or PKCS#8 (`BEGIN PRIVATE KEY`, OpenSSL 3 default).
pub fn rsa_private(pem: &str) -> SignResult<RsaPrivateKey> {
    let pem = pem.trim();
    RsaPrivateKey::from_pkcs8_pem(pem)
        .or_else(|_| RsaPrivateKey::from_pkcs1_pem(pem))
        .map_err(|e| format!("Invalid RSA private key: {e}"))
}

/// Parse an RSA public key in SPKI (`BEGIN PUBLIC KEY`) or PKCS#1 (`BEGIN
/// RSA PUBLIC KEY`) form.
pub fn rsa_public(pem: &str) -> SignResult<RsaPublicKey> {
    let pem = pem.trim();
    RsaPublicKey::from_public_key_pem(pem)
        .or_else(|_| RsaPublicKey::from_pkcs1_pem(pem))
        .map_err(|e| format!("Invalid RSA public key: {e}"))
}

/// Check an imported RSA key pair; returns the PEM public key to store (the
/// given one, or the SPKI PEM derived from the private key).
pub fn check_rsa_pair(private: &str, public: Option<&str>) -> SignResult<String> {
    let key = rsa_private(private)?;
    let derived = RsaPublicKey::from(&key);
    match public.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            if rsa_public(p)? != derived {
                return Err("The RSA public key does not match the private key".into());
            }
            Ok(p.to_string())
        }
        None => derived
            .to_public_key_pem(LineEnding::LF)
            .map_err(|e| format!("Failed to encode RSA public key: {e}")),
    }
}

/// RSA PKCS#1 v1.5 signature over `data` with `digest`: SHA-1 for APKINDEX
/// (the digest `apk` verifies, see `RsaDigest`), SHA-512 for hex.
pub fn rsa_sign(key: &RsaPrivateKey, data: &[u8], digest: RsaDigest) -> Vec<u8> {
    let key = key.clone();
    match digest {
        RsaDigest::Sha1 => RsaSigningKey::<Sha1>::new(key).sign(data).to_vec(),
        RsaDigest::Sha256 => RsaSigningKey::<Sha256>::new(key).sign(data).to_vec(),
        RsaDigest::Sha512 => RsaSigningKey::<Sha512>::new(key).sign(data).to_vec(),
    }
}

/// Imported key material in the at-rest form of a native `signing_keys` row
/// (review finding 4 of wave `formats`): what [`super::keypairs`] stores.
pub struct NativeKey {
    /// An armored OpenPGP secret key whose primary key is unlocked, or an RSA
    /// private key as PKCS#8 PEM: the forms `signing_service` reads.
    pub private: Zeroizing<String>,
    /// `signing_keys.algorithm`: the size or curve a native rotation reuses.
    pub algorithm: &'static str,
    pub fingerprint: String,
    pub key_id: String,
}

/// `signing_keys.algorithm` of an RSA modulus of `bits`. Native keys come in
/// two sizes; a native rotation of an imported key generates the nearest.
fn rsa_algorithm(bits: usize) -> &'static str {
    if bits <= 2048 {
        "rsa2048"
    } else {
        "rsa4096"
    }
}

/// An imported GPG key in the native form. The passphrase is removed from the
/// primary key: native keys carry none, and the native signer unlocks with an
/// empty one. At rest the key is encrypted with `CredentialEncryption` like
/// every native key, under the same secret the passphrase was encrypted
/// with, so dropping it loses no protection. Secret subkeys stay as imported:
/// both signing paths sign metadata with the primary key.
pub fn gpg_native(private: &str, passphrase: &str) -> SignResult<NativeKey> {
    let mut secret = import_armored(private)?;
    let pw = passphrase.to_string();
    secret
        .primary_key
        .remove_password(move || pw)
        .map_err(|_| "Unable to unlock the GPG private key: wrong passphrase?".to_string())?;
    let armored = secret
        .to_armored_string(ArmorOptions::default())
        .map_err(|e| format!("Failed to armor GPG private key: {e}"))?;
    let public = SignedPublicKey::from(secret.clone());
    let algorithm = match public.public_params() {
        PublicParams::RSA { n, .. } => rsa_algorithm(n.as_bytes().len() * 8),
        PublicParams::EdDSALegacy { .. } | PublicParams::Ed25519 { .. } => "ed25519",
        _ => "rsa4096",
    };
    Ok(NativeKey {
        private: Zeroizing::new(armored),
        algorithm,
        fingerprint: hex::encode(public.fingerprint().as_bytes()),
        key_id: hex::encode(public.key_id().as_ref()),
    })
}

/// An imported RSA key in the native form: PKCS#8 PEM (a PKCS#1 key is
/// re-encoded) with the fingerprint and key id native RSA keys get.
pub fn rsa_native(private: &str) -> SignResult<NativeKey> {
    let key = rsa_private(private)?;
    let pem = key
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|e| format!("Failed to encode RSA private key: {e}"))?;
    let der = RsaPublicKey::from(&key)
        .to_public_key_der()
        .map_err(|e| format!("Failed to encode RSA public key: {e}"))?;
    let fingerprint = compute_fingerprint(der.as_ref());
    Ok(NativeKey {
        private: Zeroizing::new(pem.to_string()),
        algorithm: rsa_algorithm(key.size() * 8),
        key_id: derive_key_id(&fingerprint),
        fingerprint,
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::services::signing_service::verify_detached;
    use pgp::composed::key::{KeyType, SecretKeyParamsBuilder};
    use pgp::types::KeyVersion;
    use rsa::pkcs1::EncodeRsaPrivateKey;
    use rsa::pkcs1v15::{Signature, VerifyingKey};
    use rsa::pkcs8::EncodePrivateKey;
    use rsa::signature::Verifier;

    /// A fresh OpenPGP signing key as (armored secret, armored public).
    pub(crate) fn gpg_key(passphrase: Option<&str>) -> (String, String) {
        let mut params = SecretKeyParamsBuilder::default();
        params
            .version(KeyVersion::V4)
            .key_type(KeyType::EdDSALegacy)
            .can_certify(true)
            .can_sign(true)
            .primary_user_id("ep <ep@example.org>".into())
            .passphrase(passphrase.map(str::to_string));
        let mut rng = rand08::rngs::OsRng;
        let pw = passphrase.unwrap_or_default().to_string();
        let secret = params
            .build()
            .unwrap()
            .generate(rng)
            .unwrap()
            .sign(&mut rng, move || pw)
            .unwrap();
        let public = armored_public_of(&secret).unwrap();
        (
            secret.to_armored_string(ArmorOptions::default()).unwrap(),
            public,
        )
    }

    pub(crate) fn rsa_key() -> RsaPrivateKey {
        RsaPrivateKey::new(&mut rand08::rngs::OsRng, 1024).unwrap()
    }

    #[test]
    fn gpg_detached_signature_verifies_with_the_public_key() {
        let (sec, public) = gpg_key(None);
        let key = import_armored(&sec).unwrap();
        let sig = gpg_detached(&key, "", b"Release body\n").unwrap();
        assert!(sig.contains("BEGIN PGP SIGNATURE"));
        verify_detached(&public, b"Release body\n", &sig).unwrap();
        assert!(verify_detached(&public, b"tampered\n", &sig).is_err());
    }

    #[test]
    fn gpg_clearsign_wraps_and_verifies() {
        let (sec, public) = gpg_key(None);
        let key = import_armored(&sec).unwrap();
        let text = "Origin: x\nSuite: focal\n";
        let signed = gpg_clearsign(&key, "", text).unwrap();
        assert!(signed.starts_with("-----BEGIN PGP SIGNED MESSAGE-----"));
        let (msg, _) = CleartextSignedMessage::from_string(&signed).unwrap();
        assert_eq!(msg.signed_text(), text.replace('\n', "\r\n"));
        msg.verify(&import_armored_public(&public).unwrap())
            .unwrap();
    }

    #[test]
    fn passphrase_protected_keys_need_the_passphrase() {
        let (sec, public) = gpg_key(Some("s3cret"));
        assert!(check_gpg_pair(&sec, Some(&public), "wrong").is_err());
        assert_eq!(
            check_gpg_pair(&sec, Some(&public), "s3cret").unwrap(),
            public.trim()
        );
        let key = import_armored(&sec).unwrap();
        let sig = gpg_detached(&key, "s3cret", b"data").unwrap();
        verify_detached(&public, b"data", &sig).unwrap();
    }

    #[test]
    fn gpg_pair_checks_public_half_and_derives_it() {
        let (sec, public) = gpg_key(None);
        let (_, other) = gpg_key(None);
        assert!(check_gpg_pair(&sec, Some(&other), "")
            .unwrap_err()
            .contains("does not match"));
        let derived = check_gpg_pair(&sec, None, "").unwrap();
        assert!(derived.contains("BEGIN PGP PUBLIC KEY BLOCK"));
        let fp = |k: &str| import_armored_public(k).unwrap().fingerprint();
        assert_eq!(fp(&derived), fp(&public));
        assert!(check_gpg_pair("garbage", None, "").is_err());
        assert!(check_gpg_pair(&sec, Some("garbage"), "").is_err());
    }

    #[test]
    fn rsa_keys_parse_in_pkcs1_and_pkcs8() {
        let key = rsa_key();
        let p8 = key.to_pkcs8_pem(LineEnding::LF).unwrap();
        let p1 = key.to_pkcs1_pem(LineEnding::LF).unwrap();
        assert_eq!(rsa_private(&p8).unwrap(), key);
        assert_eq!(rsa_private(&p1).unwrap(), key);
        assert!(rsa_private("nope").is_err());
        let spki = check_rsa_pair(&p1, None).unwrap();
        assert!(spki.contains("BEGIN PUBLIC KEY"));
        assert_eq!(check_rsa_pair(&p8, Some(&spki)).unwrap(), spki.trim());
        let other = rsa_key()
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        assert!(check_rsa_pair(&p8, Some(&other)).is_err());
        assert!(rsa_public("x").is_err());
    }

    #[test]
    fn rsa_signatures_verify_per_digest() {
        let key = rsa_key();
        let public = RsaPublicKey::from(&key);
        let sig = Signature::try_from(rsa_sign(&key, b"idx", RsaDigest::Sha1).as_slice()).unwrap();
        VerifyingKey::<Sha1>::new(public.clone())
            .verify(b"idx", &sig)
            .unwrap();
        let sig =
            Signature::try_from(rsa_sign(&key, b"idx", RsaDigest::Sha512).as_slice()).unwrap();
        VerifyingKey::<Sha512>::new(public.clone())
            .verify(b"idx", &sig)
            .unwrap();
        let sig =
            Signature::try_from(rsa_sign(&key, b"idx", RsaDigest::Sha256).as_slice()).unwrap();
        assert!(VerifyingKey::<Sha1>::new(public)
            .verify(b"idx", &sig)
            .is_err());
    }

    #[test]
    fn a_gpg_key_is_stored_unlocked_and_still_signs() {
        let (sec, public) = gpg_key(Some("s3cret"));
        assert!(gpg_native(&sec, "wrong").is_err());
        let native = gpg_native(&sec, "s3cret").unwrap();
        assert_eq!(native.algorithm, "ed25519");
        assert_eq!(native.fingerprint.len(), 40);
        assert_eq!(native.key_id.len(), 16);
        // The stored key signs without a passphrase, as the native signer does.
        let key = import_armored(&native.private).unwrap();
        let sig = gpg_detached(&key, "", b"Release\n").unwrap();
        verify_detached(&public, b"Release\n", &sig).unwrap();
    }

    #[test]
    fn an_rsa_key_is_stored_as_pkcs8() {
        let key = rsa_key();
        let pkcs1 = key.to_pkcs1_pem(LineEnding::LF).unwrap();
        let native = rsa_native(&pkcs1).unwrap();
        assert!(native.private.contains("BEGIN PRIVATE KEY"));
        assert_eq!(RsaPrivateKey::from_pkcs8_pem(&native.private).unwrap(), key);
        assert_eq!(native.algorithm, "rsa2048");
        assert_eq!(native.key_id.len(), 16);
    }
}
