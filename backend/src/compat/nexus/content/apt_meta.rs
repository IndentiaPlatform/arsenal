//! The apt hosted documents as Nexus renders them (N6.8,
//! REQ-NEXUS-FMT-A-100..102), pure: the `Packages` paragraphs from each
//! package's own control file, the `Release` file over the indexes, their
//! compressed forms and the OpenPGP signatures (`Release.gpg` detached,
//! `InRelease` clear-signed) made with the repository's `aptSigning` key.

use std::io::Write;

use chrono::{DateTime, SubsecRound, Utc};
use pgp::composed::cleartext::CleartextSignedMessage;
use pgp::composed::{Deserializable, StandaloneSignature};
use pgp::crypto::hash::HashAlgorithm;
use pgp::packet::{SignatureConfig, SignatureType, Subpacket, SubpacketData};
use pgp::types::PublicKeyTrait;
use pgp::{ArmorOptions, SignedSecretKey};
use sha2::Digest;

/// The only component a Nexus apt hosted repository has.
pub const COMPONENT: &str = "main";

/// Control fields Nexus replaces with the ones it computes.
const COMPUTED: &[&str] = &["filename", "size", "md5sum", "sha1", "sha256", "sha512"];

/// One stored package, as its `Packages` paragraph needs it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Deb {
    /// The control file, as in the package.
    pub control: String,
    pub size: i64,
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
}

impl Deb {
    /// Reads a `.deb`: its control file and digests (`None` if it is not a
    /// Debian package with `Package`, `Version` and `Architecture`).
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let control = crate::formats::debian::DebianHandler::extract_control_text(bytes).ok()?;
        let deb = Self {
            control,
            size: bytes.len() as i64,
            md5: super::rubygems_meta::md5_hex(bytes),
            sha1: super::rubygems_meta::sha1_hex(bytes),
            sha256: hex::encode(sha2::Sha256::digest(bytes)),
        };
        deb.coordinate().map(|_| deb)
    }

    /// The value of the control field `key` (first line).
    pub fn field(&self, key: &str) -> Option<String> {
        self.control.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            (!l.starts_with([' ', '\t']) && k.trim().eq_ignore_ascii_case(key))
                .then(|| v.trim().to_string())
                .filter(|v| !v.is_empty())
        })
    }

    /// `(Package, Version, Architecture)`.
    pub fn coordinate(&self) -> Option<(String, String, String)> {
        Some((
            self.field("Package")?,
            self.field("Version")?,
            self.field("Architecture")?,
        ))
    }

    /// `<name>_<version>_<arch>.deb`.
    pub fn file_name(&self) -> Option<String> {
        let (n, v, a) = self.coordinate()?;
        Some(format!("{n}_{v}_{a}.deb"))
    }

    /// `pool/<first letter>/<name>/<file>`.
    pub fn pool_path(&self) -> Option<String> {
        let (n, ..) = self.coordinate()?;
        Some(pool_path(&n, &self.file_name()?))
    }

    /// The `Packages` paragraph (no trailing blank line).
    pub fn paragraph(&self) -> String {
        let mut out = String::new();
        let mut skipping = false;
        for line in self.control.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if line.starts_with([' ', '\t']) {
                if !skipping {
                    out.push_str(line);
                    out.push('\n');
                }
                continue;
            }
            let key = line.split(':').next().unwrap_or("").trim();
            skipping = COMPUTED.contains(&key.to_ascii_lowercase().as_str());
            if !skipping {
                out.push_str(line);
                out.push('\n');
            }
        }
        out.push_str(&format!(
            "Filename: {}\nSize: {}\nMD5Sum: {}\nSHA1: {}\nSHA256: {}\n",
            self.pool_path().unwrap_or_default(),
            self.size,
            self.md5,
            self.sha1,
            self.sha256
        ));
        out
    }
}

/// `pool/<first letter of name>/<name>/<file>`.
pub fn pool_path(name: &str, file: &str) -> String {
    let first: String = name.chars().take(1).collect();
    format!("pool/{first}/{name}/{file}")
}

/// The `Packages` index of the packages of `arch` (`all` packages are not
/// copied into other architectures, as Nexus does not).
pub fn packages(debs: &[Deb], arch: &str) -> String {
    let mut chosen: Vec<&Deb> = debs
        .iter()
        .filter(|d| d.field("Architecture").as_deref() == Some(arch))
        .collect();
    chosen.sort_by_key(|d| (d.field("Package"), d.field("Version")));
    chosen
        .iter()
        .map(|d| d.paragraph())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The architectures of `debs`, sorted, once each.
pub fn architectures(debs: &[Deb]) -> Vec<String> {
    let mut a: Vec<String> = debs
        .iter()
        .filter_map(|d| d.field("Architecture"))
        .collect();
    a.sort();
    a.dedup();
    a
}

/// Gzip without a timestamp.
pub fn gzip(data: &[u8]) -> Vec<u8> {
    super::rubygems_meta::gzip(data)
}

/// bzip2.
pub fn bzip2(data: &[u8]) -> Vec<u8> {
    let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
    let _ = enc.write_all(data);
    enc.finish().unwrap_or_default()
}

/// The files of one distribution: `(path below dists/<d>/, bytes)` for every
/// index (`main/binary-<arch>/Packages`, `.gz`, `.bz2`), then `Release`.
pub fn indexes(debs: &[Deb]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for arch in architectures(debs) {
        let text = packages(debs, &arch).into_bytes();
        let dir = format!("{COMPONENT}/binary-{arch}");
        out.push((format!("{dir}/Packages.gz"), gzip(&text)));
        out.push((format!("{dir}/Packages.bz2"), bzip2(&text)));
        out.push((format!("{dir}/Packages"), text));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The `Release` file of `dist` over `files` (from [`indexes`]).
pub fn release(
    dist: &str,
    date: DateTime<Utc>,
    archs: &[String],
    files: &[(String, Vec<u8>)],
) -> String {
    let mut out = format!(
        "Suite: {dist}\nCodename: {dist}\nComponents: {COMPONENT}\nDate: {}\nArchitectures: {}\n",
        date.format("%a, %d %b %Y %H:%M:%S UTC"),
        archs.join(" ")
    );
    out.push_str("SHA256: \n");
    for (p, b) in files {
        let h = hex::encode(sha2::Sha256::digest(b));
        out.push_str(&format!(" {h} {} {p}\n", b.len()));
    }
    out.push_str("MD5Sum: \n");
    for (p, b) in files {
        out.push_str(&format!(
            " {} {} {p}\n",
            super::rubygems_meta::md5_hex(b),
            b.len()
        ));
    }
    out
}

// ---------------------------------------------------------------- signing ----

/// A signing key with its passphrase.
pub struct Signer {
    key: SignedSecretKey,
    passphrase: String,
    /// The signature creation time.
    at: DateTime<Utc>,
}

impl Signer {
    /// Reads an armored secret key (`aptSigning.keypair`).
    pub fn new(armored: &str, passphrase: Option<&str>) -> Result<Self, String> {
        let (key, _) = SignedSecretKey::from_string(armored).map_err(|e| e.to_string())?;
        Ok(Self {
            key,
            passphrase: passphrase.unwrap_or("").to_string(),
            at: Utc::now(),
        })
    }

    /// Signs as of `at`: RSA and EdDSA signatures are deterministic, so the
    /// same text signed as of the same time gives the same bytes (a proxy
    /// sees one `InRelease`, as Nexus stores it once).
    pub fn at(mut self, at: DateTime<Utc>) -> Self {
        self.at = at;
        self
    }

    fn config(&self, typ: SignatureType) -> SignatureConfig {
        let mut c = SignatureConfig::v4(typ, self.key.algorithm(), HashAlgorithm::SHA2_256);
        c.hashed_subpackets = vec![
            Subpacket::regular(SubpacketData::IssuerFingerprint(self.key.fingerprint())),
            Subpacket::regular(SubpacketData::SignatureCreationTime(
                self.at.trunc_subsecs(0),
            )),
        ];
        c.unhashed_subpackets = vec![Subpacket::regular(SubpacketData::Issuer(self.key.key_id()))];
        c
    }

    /// An armored detached signature over `data` (`Release.gpg`).
    pub fn detached(&self, data: &[u8]) -> Result<String, String> {
        let pw = self.passphrase.clone();
        let sig = self
            .config(SignatureType::Binary)
            .sign(&self.key, move || pw, data)
            .map_err(|e| e.to_string())?;
        StandaloneSignature::new(sig)
            .to_armored_string(ArmorOptions::default())
            .map_err(|e| e.to_string())
    }

    /// A binary detached signature over `data` (terraform `SHA256SUMS.sig`).
    pub fn detached_binary(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        use pgp::ser::Serialize;
        let pw = self.passphrase.clone();
        let sig = self
            .config(SignatureType::Binary)
            .sign(&self.key, move || pw, data)
            .map_err(|e| e.to_string())?;
        StandaloneSignature::new(sig)
            .to_bytes()
            .map_err(|e| e.to_string())
    }

    /// `text` clear-signed (`InRelease`). OpenPGP verifiers hash cleartext
    /// without trailing whitespace (RFC 4880 7.1) while the signer hashes it
    /// as given, so the text is signed without it.
    pub fn clear(&self, text: &str) -> Result<String, String> {
        let config = self.config(SignatureType::Text);
        let pw = self.passphrase.clone();
        let text = cleartext(text);
        CleartextSignedMessage::new_many(&text, |normalized| {
            Ok(vec![config.sign(&self.key, move || pw, normalized)?])
        })
        .and_then(|m| m.to_armored_string(ArmorOptions::default()))
        .map_err(|e| e.to_string())
    }
}

/// `text` with the trailing whitespace of every line removed.
pub fn cleartext(text: &str) -> String {
    let mut out: String = text
        .lines()
        .map(|l| l.trim_end_matches([' ', '\t', '\r']))
        .collect::<Vec<_>>()
        .join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use pgp::composed::key::{KeyType, SecretKeyParamsBuilder};
    use pgp::types::KeyVersion;
    use pgp::SignedPublicKey;

    fn deb(control: &str, size: i64) -> Deb {
        Deb {
            control: control.into(),
            size,
            md5: "m".into(),
            sha1: "s1".into(),
            sha256: "s256".into(),
        }
    }

    const CONTROL: &str = "Package: hello\nVersion: 1.0\nArchitecture: amd64\n\
        Maintainer: EP <ep@example.invalid>\nDescription: short\n more text\nSize: 9\n";

    #[test]
    fn a_paragraph_copies_the_control_and_adds_the_computed_fields() {
        let d = deb(CONTROL, 42);
        assert_eq!(
            d.coordinate(),
            Some(("hello".into(), "1.0".into(), "amd64".into()))
        );
        assert_eq!(
            d.pool_path().as_deref(),
            Some("pool/h/hello/hello_1.0_amd64.deb")
        );
        assert_eq!(
            d.paragraph(),
            "Package: hello\nVersion: 1.0\nArchitecture: amd64\n\
             Maintainer: EP <ep@example.invalid>\nDescription: short\n more text\n\
             Filename: pool/h/hello/hello_1.0_amd64.deb\nSize: 42\nMD5Sum: m\nSHA1: s1\nSHA256: s256\n"
        );
    }

    #[test]
    fn packages_are_per_architecture_and_sorted() {
        let a2 = deb("Package: a\nVersion: 2\nArchitecture: amd64\n", 1);
        let a1 = deb("Package: a\nVersion: 1\nArchitecture: amd64\n", 1);
        let i = deb("Package: b\nVersion: 1\nArchitecture: i386\n", 1);
        let all = vec![a2, i, a1];
        assert_eq!(architectures(&all), vec!["amd64", "i386"]);
        let p = packages(&all, "amd64");
        assert!(p.starts_with("Package: a\nVersion: 1\n"));
        assert!(p.contains("\n\nPackage: a\nVersion: 2\n"));
        assert!(!p.contains("Package: b"));
        assert_eq!(packages(&all, "arm64"), "");
        assert!(deb("Package: x\n", 1).coordinate().is_none());
    }

    #[test]
    fn release_lists_every_index_with_its_hash_and_size() {
        let all = vec![deb(CONTROL, 3)];
        let files = indexes(&all);
        let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "main/binary-amd64/Packages",
                "main/binary-amd64/Packages.bz2",
                "main/binary-amd64/Packages.gz"
            ]
        );
        let date = DateTime::parse_from_rfc3339("2026-11-26T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let r = release("bookworm", date, &architectures(&all), &files);
        assert!(r.starts_with(
            "Suite: bookworm\nCodename: bookworm\nComponents: main\n\
             Date: Thu, 26 Nov 2026 10:00:00 UTC\nArchitectures: amd64\nSHA256: \n"
        ));
        let p = &files[0].1;
        let line = format!(
            " {} {} main/binary-amd64/Packages\n",
            hex::encode(sha2::Sha256::digest(p)),
            p.len()
        );
        assert!(r.contains(&line));
        assert!(r.contains("MD5Sum: \n"));
        let mut gz = flate2::read::GzDecoder::new(&files[2].1[..]);
        let mut back = Vec::new();
        std::io::Read::read_to_end(&mut gz, &mut back).unwrap();
        assert_eq!(&back, p);
    }

    #[test]
    fn cleartext_drops_trailing_whitespace_only() {
        assert_eq!(cleartext("SHA256: \n a 1 p\t\nend"), "SHA256:\n a 1 p\nend");
        assert_eq!(cleartext("x\n"), "x\n");
    }

    #[test]
    fn signatures_verify_with_the_public_key() {
        let mut params = SecretKeyParamsBuilder::default();
        params
            .version(KeyVersion::V4)
            .key_type(KeyType::EdDSALegacy)
            .can_certify(true)
            .can_sign(true)
            .primary_user_id("t <t@example.invalid>".into())
            .passphrase(None);
        let mut rng = rand08::rngs::OsRng;
        let key = params
            .build()
            .unwrap()
            .generate(rng)
            .unwrap()
            .sign(&mut rng, String::new)
            .unwrap();
        let armored = key.to_armored_string(ArmorOptions::default()).unwrap();
        let public = SignedPublicKey::from(key);
        let signer = Signer::new(&armored, None).unwrap();
        let sig = signer.detached(b"Release text\n").unwrap();
        let date = DateTime::parse_from_rfc3339("2026-11-26T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let signer = signer.at(date);
        assert_eq!(
            signer.clear("Suite: x\n").unwrap(),
            signer.clear("Suite: x\n").unwrap()
        );
        let (sig, _) = StandaloneSignature::from_string(&sig).unwrap();
        sig.verify(&public, b"Release text\n").unwrap();
        let clear = signer.clear("Suite: x\nSHA256: \n a 1 p\n").unwrap();
        assert!(clear.contains("\nSHA256:\n"));
        assert!(clear.starts_with("-----BEGIN PGP SIGNED MESSAGE-----"));
        let (msg, _) = CleartextSignedMessage::from_string(&clear).unwrap();
        msg.verify(&public).unwrap();
        assert!(Signer::new("not a key", None).is_err());
    }
}
