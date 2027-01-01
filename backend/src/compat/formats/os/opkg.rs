//! OPKG (plan O4): per-folder `Packages` feeds for locals, `opkg.*`
//! properties and GPG-signed `Packages.sig`.
//!
//! An `.ipk` deployed to any folder of a local (or federated) repository is
//! parsed after the deploy ([`OpkgHooks`]): its control file, size and
//! digests go into `artifact_metadata` (key `compat_opkg`) and the item gets
//! `opkg.name`, `opkg.version` and `opkg.architecture`.
//!
//! The index queue then rewrites that folder's `Packages` and `Packages.gz`
//! (generated files) from the packages stored directly in it; with a GPG
//! `primaryKeyPairRef` an armored detached `Packages.sig` over `Packages`
//! is written too (and pruned once the key is gone). `POST
//! api/opkg/reindex/<key>` rebuilds every folder synchronously
//! ([`super::super::reindex`]). Remotes proxy the feed natively.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};

use async_trait::async_trait;
use axum::body::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::formats::hooks::{FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::keypairs::{self, KeyPair, PairType};

use super::debian::{control_text, field, fields, hosted};

/// The metadata key the parsed package is stored under.
const META_KEY: &str = "compat_opkg";

/// The feed index of a folder.
pub const PACKAGES: &str = "Packages";
pub const PACKAGES_GZ: &str = "Packages.gz";
pub const PACKAGES_SIG: &str = "Packages.sig";

/// Upper bound on the inflated `control.tar.gz` member and the control file.
const MAX_MEMBER: u64 = 4 << 20;

/// Control fields the index writes itself.
const OWN_FIELDS: &[&str] = &["filename", "size", "md5sum", "sha1sum", "sha256sum"];

// --------------------------------------------------------------- parsing ----

/// The `control` file of a gzip'd tar stream (`control.tar.gz`).
fn control_of_tar_gz(data: &[u8]) -> Option<String> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(data).take(MAX_MEMBER));
    for entry in archive.entries().ok()? {
        let entry = entry.ok()?;
        let path = entry.path().ok()?.to_string_lossy().into_owned();
        if path.trim_start_matches("./") == "control" {
            let mut text = String::new();
            entry.take(MAX_MEMBER).read_to_string(&mut text).ok()?;
            return Some(text);
        }
    }
    None
}

/// The raw control file of an `.ipk`: an `ar` archive like a `.deb`, or the
/// gzip'd tar that `opkg-build` writes by default (`./control.tar.gz` inside).
pub fn ipk_control(ipk: &[u8]) -> Option<String> {
    if ipk.starts_with(b"!<arch>\n") {
        return control_text(ipk);
    }
    let mut outer = tar::Archive::new(flate2::read::GzDecoder::new(ipk));
    for entry in outer.entries().ok()? {
        let entry = entry.ok()?;
        let path = entry.path().ok()?.to_string_lossy().into_owned();
        if path.trim_start_matches("./") == "control.tar.gz" {
            let mut member = Vec::new();
            entry.take(MAX_MEMBER).read_to_end(&mut member).ok()?;
            return control_of_tar_gz(&member);
        }
    }
    None
}

// ---------------------------------------------------------------- model ----

/// An indexed package: its control file, size and digests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpkPkg {
    pub control: String,
    pub size: u64,
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
}

impl IpkPkg {
    /// Parse a package; `None` for a file that is no readable ipk or whose
    /// control file names no package or version.
    pub fn parse(data: &[u8]) -> Option<Self> {
        use md5::{Digest, Md5};
        let control = ipk_control(data)?;
        let f = fields(&control);
        if field(&f, "Package").is_none_or(str::is_empty)
            || field(&f, "Version").is_none_or(str::is_empty)
        {
            return None;
        }
        Some(Self {
            control,
            size: data.len() as u64,
            md5: hex::encode(Md5::digest(data)),
            sha1: hex::encode(sha1::Sha1::digest(data)),
            sha256: hex::encode(sha2::Sha256::digest(data)),
        })
    }

    fn get(&self, name: &str) -> String {
        field(&fields(&self.control), name)
            .unwrap_or_default()
            .to_string()
    }

    /// The `opkg.*` properties.
    pub fn properties(&self) -> Properties {
        let arch = Some(self.get("Architecture"))
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "all".to_string());
        [
            ("opkg.name", self.get("Package")),
            ("opkg.version", self.get("Version")),
            ("opkg.architecture", arch),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), vec![v]))
        .collect()
    }

    /// The `Packages` stanza of the package stored as `file` in the folder:
    /// the control fields, then `Filename`, `Size` and the digests.
    pub fn stanza(&self, file: &str) -> String {
        let mut out = String::new();
        for (k, v) in fields(&self.control) {
            if !OWN_FIELDS.contains(&k.to_ascii_lowercase().as_str()) {
                out.push_str(&format!("{k}: {v}\n"));
            }
        }
        out.push_str(&format!("Filename: {file}\n"));
        out.push_str(&format!("Size: {}\n", self.size));
        out.push_str(&format!("MD5sum: {}\n", self.md5));
        out.push_str(&format!("SHA1sum: {}\n", self.sha1));
        out.push_str(&format!("SHA256sum: {}\n", self.sha256));
        out
    }
}

/// `(folder, file)` of a package path (`""` = the repository root).
pub fn split(path: &str) -> (&str, &str) {
    let path = path.trim_matches('/');
    path.rsplit_once('/').unwrap_or(("", path))
}

/// A package the feed lists.
pub fn is_ipk(path: &str) -> bool {
    let (_, file) = split(path);
    file.len() > 4 && file.ends_with(".ipk")
}

/// The feed files of a folder: `Packages`, `Packages.gz` and, with a GPG
/// key, `Packages.sig`.
pub fn feed_files(
    text: &str,
    key: Option<&KeyPair>,
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    let mut out = vec![
        (PACKAGES, text.as_bytes().to_vec()),
        (PACKAGES_GZ, gz.finish().map_err(|e| e.to_string())?),
    ];
    if let Some(key) = key.filter(|k| k.pair_type == PairType::Gpg) {
        out.push((PACKAGES_SIG, key.detached(text.as_bytes())?.into_bytes()));
    }
    Ok(out)
}

fn child(folder: &str, file: &str) -> String {
    if folder.is_empty() {
        file.to_string()
    } else {
        format!("{folder}/{file}")
    }
}

/// The generated files a build of `scope` owns: those directly in the scope
/// folder, or every one for a whole-repository build (`None`).
fn owned(generated: &[String], scope: Option<&str>) -> Vec<String> {
    generated
        .iter()
        .filter(|g| scope.is_none_or(|s| split(g).0 == s))
        .cloned()
        .collect()
}

// ---------------------------------------------------------------- local ----

/// Parse the package stored at `path`, record its metadata and `opkg.*`
/// properties.
async fn record(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Some(pkg) = IpkPkg::parse(&bytes) else {
        return Ok(false);
    };
    store::merge_metadata(state, repo.id, path, "opkg", &json!({ META_KEY: pkg })).await?;
    props::set(state, &repo.key, path, &pkg.properties()).await?;
    Ok(true)
}

/// The SQL `LIKE` pattern of the packages under a scope.
fn scope_pattern(scope: Option<&str>) -> String {
    match scope.filter(|s| !s.is_empty()) {
        None => "%.ipk".to_string(),
        Some(s) => {
            let escaped = s
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("{escaped}/%.ipk")
        }
    }
}

/// Rewrite the feed of one folder (`Some`) or of every folder (`None`).
async fn build_local(
    state: &SharedState,
    repo: &FmtRepo,
    scope: Option<&str>,
) -> Result<(), String> {
    let pattern = scope_pattern(scope);
    let in_scope = |p: &str| is_ipk(p) && scope.is_none_or(|s| split(p).0 == s);
    let unparsed: Vec<String> = arsenal_store::query_scalar(
        "SELECT a.path FROM artifacts a \
         LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND a.path LIKE $2 \
           AND (m.artifact_id IS NULL OR NOT (m.metadata ? 'compat_opkg'))",
    )
    .bind(repo.id)
    .bind(&pattern)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    for path in unparsed.iter().filter(|p| in_scope(p)) {
        if let Err(e) = record(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "OPKG package not parsed");
        }
    }
    let rows: Vec<(String, Value)> = arsenal_store::query_as(
        "SELECT a.path, m.metadata -> 'compat_opkg' FROM artifacts a \
         JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND a.path LIKE $2 \
           AND m.metadata ? 'compat_opkg' \
         ORDER BY a.path",
    )
    .bind(repo.id)
    .bind(&pattern)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let mut folders: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, meta) in rows.iter().filter(|(p, _)| in_scope(p)) {
        let Ok(pkg) = serde_json::from_value::<IpkPkg>(meta.clone()) else {
            continue;
        };
        let (folder, file) = split(path);
        folders
            .entry(folder.to_string())
            .or_default()
            .push(pkg.stanza(file));
    }
    let key = keypairs::for_repo(state, &repo.key)
        .await
        .map_err(|e| e.to_string())?;
    let mut keep = BTreeSet::new();
    for (folder, stanzas) in &folders {
        let text = stanzas.join("\n");
        for (name, data) in feed_files(&text, key.as_ref())? {
            let path = child(folder, name);
            store::write(state, &repo.key, &path, Bytes::from(data), "text/plain").await?;
            keep.insert(path);
        }
    }
    let prefix = scope
        .filter(|s| !s.is_empty())
        .map(|s| format!("{s}/"))
        .unwrap_or_default();
    let generated = props::generated_under(state, repo.id, &prefix).await?;
    let keep: Vec<String> = keep.into_iter().collect();
    for path in store::stale(&owned(&generated, scope), &keep) {
        store::remove(state, &repo.key, path).await?;
    }
    Ok(())
}

/// Whole-repository scope marker (a folder scope is the folder path; the
/// repository root folder is `"/"`).
const ALL: &str = "";
const ROOT: &str = "/";

fn folder_scope(scope: &str) -> Option<&str> {
    match scope {
        ALL => None,
        ROOT => Some(""),
        s => Some(s),
    }
}

// ---------------------------------------------------------------- hooks ----

/// Hooks of `opkg` repositories.
pub struct OpkgHooks;

#[async_trait]
impl FormatHooks for OpkgHooks {
    async fn after_deploy(&self, state: &SharedState, repo: &FmtRepo, path: &str, _: &Declared) {
        if !hosted(&repo.rclass) || !is_ipk(path) {
            return;
        }
        if let Err(e) = record(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "OPKG package not parsed");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        if is_ipk(path) {
            let folder = split(path).0;
            return Some(if folder.is_empty() { ROOT } else { folder }.to_string());
        }
        // A deleted folder: rebuild everything.
        let last = path
            .trim_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        (!last.contains('.') && last != PACKAGES).then(|| ALL.to_string())
    }

    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        scope: &str,
    ) -> Result<(), String> {
        if !hosted(&repo.rclass) {
            return Ok(());
        }
        build_local(state, repo, folder_scope(scope)).await
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::formats::keypairs::Signer;
    use crate::compat::formats::sign;
    use uuid::Uuid;

    const CONTROL: &str = "Package: epipk\nVersion: 1.0\nArchitecture: all\n\
        Maintainer: ep <ep@example.org>\nDescription: test\n MD5sum: x\nSize: 9\n";

    fn tgz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut t = tar::Builder::new(gz);
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            t.append_data(&mut h, name, *data).unwrap();
        }
        t.into_inner().unwrap().finish().unwrap()
    }

    fn ipk(control: &str) -> Vec<u8> {
        let c = tgz(&[("./control", control.as_bytes())]);
        let d = tgz(&[("./usr/README", b"ep\n")]);
        tgz(&[
            ("./debian-binary", b"2.0\n"),
            ("./control.tar.gz", &c),
            ("./data.tar.gz", &d),
        ])
    }

    fn ar_ipk(control: &str) -> Vec<u8> {
        let c = tgz(&[("./control", control.as_bytes())]);
        let mut out = b"!<arch>\n".to_vec();
        for (name, data) in [("debian-binary", &b"2.0\n"[..]), ("control.tar.gz", &c[..])] {
            out.extend_from_slice(
                format!(
                    "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                    name,
                    0,
                    0,
                    0,
                    100644,
                    data.len()
                )
                .as_bytes(),
            );
            out.extend_from_slice(data);
            if data.len() % 2 == 1 {
                out.push(b'\n');
            }
        }
        out
    }

    #[test]
    fn parses_tar_and_ar_packages() {
        let data = ipk(CONTROL);
        let pkg = IpkPkg::parse(&data).unwrap();
        assert_eq!(pkg.size, data.len() as u64);
        assert_eq!(pkg.sha256.len(), 64);
        assert_eq!(pkg.md5.len(), 32);
        assert_eq!(pkg.get("Package"), "epipk");
        let ar = IpkPkg::parse(&ar_ipk(CONTROL)).unwrap();
        assert_eq!(ar.get("Version"), "1.0");
        assert!(IpkPkg::parse(b"not an ipk").is_none());
        assert!(IpkPkg::parse(&ipk("Package: x\n")).is_none());
        assert!(IpkPkg::parse(&tgz(&[("./debian-binary", b"2.0\n")])).is_none());
    }

    #[test]
    fn properties_default_the_architecture() {
        let pkg = IpkPkg::parse(&ipk(CONTROL)).unwrap();
        let p = pkg.properties();
        assert_eq!(p[0], ("opkg.name".into(), vec!["epipk".into()]));
        assert_eq!(p[1], ("opkg.version".into(), vec!["1.0".into()]));
        assert_eq!(p[2], ("opkg.architecture".into(), vec!["all".into()]));
        let bare = IpkPkg::parse(&ipk("Package: a\nVersion: 2\n")).unwrap();
        assert_eq!(bare.properties()[2].1, vec!["all".to_string()]);
    }

    #[test]
    fn stanza_replaces_own_fields() {
        let pkg = IpkPkg::parse(&ipk(CONTROL)).unwrap();
        let s = pkg.stanza("epipk_1.0_all.ipk");
        assert!(s.starts_with("Package: epipk\nVersion: 1.0\nArchitecture: all\n"));
        assert!(s.contains("Filename: epipk_1.0_all.ipk\n"));
        assert!(s.contains(&format!("Size: {}\n", pkg.size)));
        assert!(s.contains(&format!("MD5sum: {}\n", pkg.md5)));
        assert!(s.contains(&format!("SHA1sum: {}\n", pkg.sha1)));
        assert!(s.contains(&format!("SHA256sum: {}\n", pkg.sha256)));
        assert!(!s.contains("Size: 9"));
    }

    #[test]
    fn paths_and_scopes() {
        assert_eq!(split("feed/all/a_1_all.ipk"), ("feed/all", "a_1_all.ipk"));
        assert_eq!(split("/a.ipk"), ("", "a.ipk"));
        assert!(is_ipk("x/a.ipk"));
        assert!(!is_ipk("x/.ipk"));
        assert!(!is_ipk("x/Packages"));
        let h = OpkgHooks;
        assert_eq!(h.index_scope("feed/all/a.ipk"), Some("feed/all".into()));
        assert_eq!(h.index_scope("a.ipk"), Some(ROOT.into()));
        assert_eq!(h.index_scope("feed/all"), Some(ALL.into()));
        assert_eq!(h.index_scope("feed/all/Packages"), None);
        assert_eq!(h.index_scope("feed/all/Packages.gz"), None);
        assert_eq!(folder_scope(ALL), None);
        assert_eq!(folder_scope(ROOT), Some(""));
        assert_eq!(folder_scope("a/b"), Some("a/b"));
        assert_eq!(scope_pattern(None), "%.ipk");
        assert_eq!(scope_pattern(Some("")), "%.ipk");
        assert_eq!(scope_pattern(Some("f_1")), "f\\_1/%.ipk");
        assert_eq!(child("", PACKAGES), "Packages");
        assert_eq!(child("a", PACKAGES), "a/Packages");
    }

    #[test]
    fn folder_builds_own_only_direct_children() {
        let generated = vec![
            "Packages".to_string(),
            "feed/Packages".to_string(),
            "feed/all/Packages".to_string(),
        ];
        assert_eq!(owned(&generated, Some("feed")), vec!["feed/Packages"]);
        assert_eq!(owned(&generated, Some("")), vec!["Packages"]);
        assert_eq!(owned(&generated, None).len(), 3);
    }

    #[test]
    fn feed_is_signed_only_with_a_gpg_pair() {
        let text = IpkPkg::parse(&ipk(CONTROL)).unwrap().stanza("a.ipk");
        let plain = feed_files(&text, None).unwrap();
        assert_eq!(
            plain.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            vec![PACKAGES, PACKAGES_GZ]
        );
        let mut d = flate2::read::GzDecoder::new(&plain[1].1[..]);
        let mut inflated = String::new();
        d.read_to_string(&mut inflated).unwrap();
        assert_eq!(inflated, text);
        let rsa = KeyPair {
            name: "r".into(),
            pair_type: PairType::Rsa,
            public_key: String::new(),
            signer: Signer::Rsa(Box::new(sign::tests::rsa_key())),
        };
        assert_eq!(feed_files(&text, Some(&rsa)).unwrap().len(), 2);
        let (private, _) = sign::tests::gpg_key(None);
        let gpg = KeyPair {
            name: "g".into(),
            pair_type: PairType::Gpg,
            public_key: String::new(),
            signer: Signer::Gpg {
                key: Box::new(sign::import_armored(&private).unwrap()),
                passphrase: Default::default(),
            },
        };
        let signed = feed_files(&text, Some(&gpg)).unwrap();
        assert_eq!(signed[2].0, PACKAGES_SIG);
        assert!(String::from_utf8_lossy(&signed[2].1).contains("BEGIN PGP SIGNATURE"));
    }

    #[tokio::test]
    async fn build_skips_remote_repositories() {
        let state = crate::compat::tests::test_state();
        let repo = FmtRepo {
            id: Uuid::nil(),
            key: "o".into(),
            rclass: "remote".into(),
            package_type: "opkg".into(),
            config: json!({}),
        };
        assert_eq!(OpkgHooks.build_index(&state, &repo, "").await, Ok(()));
        OpkgHooks
            .after_deploy(&state, &repo, "a/b.ipk", &Declared::default())
            .await;
    }
}
