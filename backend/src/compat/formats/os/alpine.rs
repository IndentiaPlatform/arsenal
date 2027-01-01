//! Alpine (plan O3): `APKINDEX.tar.gz` generation for locals, RSA-signed
//! indexes, merged virtual indexes and `alpine.*` properties.
//!
//! An `.apk` deployed to `<branch>/<repository>/<arch>/` of a local (or
//! federated) repository is parsed after the deploy ([`AlpineHooks`]): its
//! `.PKGINFO` and apk checksum go into `artifact_metadata` (key
//! `compat_alpine`) and the item gets `alpine.name`, `.version`, `.branch`,
//! `.repository` and `.architecture`. Packages elsewhere are stored as they
//! are: no properties, no index.
//!
//! The index queue then rewrites that folder's `APKINDEX.tar.gz` (a generated
//! file). With an RSA `primaryKeyPairRef` the index starts with the cut
//! signature stream `.SIGN.RSA.<pairName>.rsa.pub` (RSA-SHA1 over the index
//! stream), as `abuild-sign` writes it.
//!
//! A virtual merges its members' indexes on read and signs the merge with its
//! own key; a remote proxies.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::body::Bytes;
use axum::http::Method;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::handlers::alpine::{
    apkindex_text_from_archive, build_apk_signature_segment_for, build_apkindex_segment,
    is_valid_apk_name_or_version, parse_apk_package, tar_mtime_now, MergedApkIndex,
};
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::formats::hooks::{FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::keypairs::{self, KeyPair, PairType};
use crate::services::signing_service::RsaDigest;

use super::debian::{hosted, member_file, not_found, typed_response};

/// The metadata key the parsed package is stored under.
const META_KEY: &str = "compat_alpine";

/// The index file of a `<branch>/<repository>/<arch>/` folder.
pub const INDEX: &str = "APKINDEX.tar.gz";

const CONTENT_TYPE: &str = "application/x-gzip";

/// How long a virtual's merged index is reused.
const VIRTUAL_TTL: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------- model ----

/// An indexed package: what its `APKINDEX` stanza lists.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApkPkg {
    pub name: String,
    pub version: String,
    /// `Q1` + base64(SHA-1 of the control stream).
    pub checksum: String,
    pub size: u64,
    #[serde(default)]
    pub installed_size: i64,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub maintainer: String,
    #[serde(default)]
    pub build_time: Option<i64>,
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub provider_priority: Option<u16>,
    #[serde(default)]
    pub depends: Vec<String>,
    #[serde(default)]
    pub provides: Vec<String>,
    #[serde(default)]
    pub install_if: Vec<String>,
}

impl ApkPkg {
    /// Parse a package; `None` for a file that is no readable apk or whose
    /// name/version an index cannot carry.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let info = parse_apk_package(data)?;
        let p = info.pkginfo;
        let (name, version) = (p.name?, p.version?);
        if !is_valid_apk_name_or_version(&name) || !is_valid_apk_name_or_version(&version) {
            return None;
        }
        let s = |v: Option<String>| v.unwrap_or_default();
        Some(Self {
            name,
            version,
            checksum: info.checksum,
            size: data.len() as u64,
            installed_size: p.installed_size.unwrap_or(0),
            description: s(p.description),
            url: s(p.url),
            license: s(p.license),
            origin: s(p.origin),
            maintainer: s(p.maintainer),
            build_time: p.build_time,
            commit: s(p.commit),
            provider_priority: p.provider_priority,
            depends: p.depends,
            provides: p.provides,
            install_if: p.install_if,
        })
    }

    /// The `alpine.*` properties of the package at `coords`.
    pub fn properties(&self, coords: &Coords) -> Properties {
        [
            ("name", self.name.as_str()),
            ("version", &self.version),
            ("branch", &coords.branch),
            ("repository", &coords.repository),
            ("architecture", &coords.arch),
        ]
        .iter()
        .map(|(k, v)| (format!("alpine.{k}"), vec![v.to_string()]))
        .collect()
    }

    /// The `APKINDEX` stanza, in `apk index` field order, ending in a blank
    /// line.
    pub fn stanza(&self, arch: &str) -> String {
        let mut x = String::new();
        let mut push = |k: char, v: &str, always: bool| {
            if always || !v.is_empty() {
                x.push_str(&format!("{k}:{}\n", v.replace('\n', " ")));
            }
        };
        push('C', &self.checksum, true);
        push('P', &self.name, true);
        push('V', &self.version, true);
        push('A', arch, true);
        push('S', &self.size.to_string(), true);
        push('I', &self.installed_size.to_string(), true);
        push('T', &self.description, true);
        push('U', &self.url, true);
        push('L', &self.license, true);
        push('o', &self.origin, false);
        push('m', &self.maintainer, false);
        push(
            't',
            &self.build_time.map(|t| t.to_string()).unwrap_or_default(),
            false,
        );
        push('c', &self.commit, false);
        let prio = self
            .provider_priority
            .filter(|p| *p > 0)
            .map(|p| p.to_string());
        push('k', prio.as_deref().unwrap_or(""), false);
        push('D', &self.depends.join(" "), false);
        push('p', &self.provides.join(" "), false);
        push('i', &self.install_if.join(" "), false);
        x.push('\n');
        x
    }
}

/// Where an indexed package lives: `<branch>/<repository>/<arch>/<file>.apk`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coords {
    pub branch: String,
    pub repository: String,
    pub arch: String,
}

impl Coords {
    /// The coordinates of an indexed package path; `None` outside the
    /// structure.
    pub fn of(path: &str) -> Option<Self> {
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        match parts.as_slice() {
            [b, r, a, file]
                if file.ends_with(".apk")
                    && file.len() > 4
                    && [b, r, a].iter().all(|p| !p.is_empty()) =>
            {
                Some(Self {
                    branch: b.to_string(),
                    repository: r.to_string(),
                    arch: a.to_string(),
                })
            }
            _ => None,
        }
    }

    /// The index folder.
    pub fn folder(&self) -> String {
        format!("{}/{}/{}", self.branch, self.repository, self.arch)
    }
}

/// The folder of a `<branch>/<repository>/<arch>/APKINDEX.tar.gz` path.
pub fn index_folder(path: &str) -> Option<&str> {
    let path = path.trim_start_matches('/');
    let folder = path.strip_suffix(INDEX)?.strip_suffix('/')?;
    (folder.split('/').count() == 3 && folder.split('/').all(|p| !p.is_empty())).then_some(folder)
}

/// The `.SIGN.RSA.*` public key file name of a key pair.
pub fn key_file(pair: &str) -> String {
    format!("{pair}.rsa.pub")
}

/// The `APKINDEX.tar.gz` bytes of `text`: the index stream, preceded by the
/// signature stream when `key` is an RSA key pair.
pub fn archive(text: &str, mtime: u64, key: Option<&KeyPair>) -> Result<Vec<u8>, String> {
    let index = build_apkindex_segment(text, mtime).map_err(|e| e.to_string())?;
    let Some(key) = key.filter(|k| k.pair_type == PairType::Rsa) else {
        return Ok(index);
    };
    let sig = key.rsa(&index, RsaDigest::Sha1)?;
    let mut out = build_apk_signature_segment_for(&sig, &key_file(&key.name), mtime)
        .map_err(|e| e.to_string())?;
    out.extend_from_slice(&index);
    Ok(out)
}

// ---------------------------------------------------------------- local ----

/// Parse the package stored at `path`, record its metadata and `alpine.*`
/// properties.
async fn record(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    let Some(coords) = Coords::of(path) else {
        return Ok(false);
    };
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Some(pkg) = ApkPkg::parse(&bytes) else {
        return Ok(false);
    };
    let id: Option<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM artifacts WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repo.id)
    .bind(path)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some(id) = id else {
        return Err(format!("{path} is not stored"));
    };
    let block = json!({ META_KEY: pkg });
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, 'alpine', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = artifact_metadata.metadata || $2",
    )
    .bind(id)
    .bind(&block)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    props::set(state, &repo.key, path, &pkg.properties(&coords)).await?;
    Ok(true)
}

/// The SQL `LIKE` pattern of the packages a scope covers.
fn scope_pattern(scope: &str) -> String {
    let escaped = scope
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    if escaped.is_empty() {
        "%.apk".to_string()
    } else {
        format!("{escaped}/%.apk")
    }
}

/// Rewrite the indexes of `scope` (a folder, `""` = every folder).
async fn build_local(state: &SharedState, repo: &FmtRepo, scope: &str) -> Result<(), String> {
    let pattern = scope_pattern(scope);
    let unparsed: Vec<String> = arsenal_store::query_scalar(
        "SELECT a.path FROM artifacts a \
         LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND a.path LIKE $2 \
           AND (m.artifact_id IS NULL OR NOT (m.metadata ? 'compat_alpine'))",
    )
    .bind(repo.id)
    .bind(&pattern)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    for path in unparsed.iter().filter(|p| Coords::of(p).is_some()) {
        if let Err(e) = record(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Alpine package not parsed");
        }
    }
    let rows: Vec<(String, Value, chrono::DateTime<chrono::Utc>)> = arsenal_store::query_as(
        "SELECT a.path, m.metadata -> 'compat_alpine', a.updated_at FROM artifacts a \
         JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND a.path LIKE $2 \
           AND m.metadata ? 'compat_alpine' \
         ORDER BY a.path",
    )
    .bind(repo.id)
    .bind(&pattern)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let mut folders: BTreeMap<String, (String, i64)> = BTreeMap::new();
    for (path, meta, at) in rows {
        let Some(coords) = Coords::of(&path) else {
            continue;
        };
        let Ok(pkg) = serde_json::from_value::<ApkPkg>(meta) else {
            continue;
        };
        let entry = folders.entry(coords.folder()).or_default();
        entry.0.push_str(&pkg.stanza(&coords.arch));
        entry.1 = entry.1.max(at.timestamp());
    }
    let key = keypairs::for_repo(state, &repo.key)
        .await
        .map_err(|e| e.to_string())?;
    let mut keep = Vec::new();
    for (folder, (text, mtime)) in &folders {
        let data = archive(text, (*mtime).max(0) as u64, key.as_ref())?;
        let path = format!("{folder}/{INDEX}");
        store::write(state, &repo.key, &path, Bytes::from(data), CONTENT_TYPE).await?;
        keep.push(path);
    }
    let prefix = if scope.is_empty() {
        String::new()
    } else {
        format!("{scope}/")
    };
    store::prune(state, &repo.key, repo.id, &prefix, &keep).await
}

// -------------------------------------------------------------- virtual ----

type MergeCache = Mutex<HashMap<(String, String), (Instant, Bytes)>>;

fn merges() -> &'static MergeCache {
    static CACHE: OnceLock<MergeCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn forget(key: &str) {
    if let Ok(mut c) = merges().lock() {
        c.retain(|(k, _), _| k != key);
    }
}

/// The merged, signed index of `folder` over the members (`None` when no
/// member has one).
async fn merged(
    state: &SharedState,
    repo: &FmtRepo,
    folder: &str,
) -> Result<Option<Bytes>, String> {
    let cache_key = (repo.key.clone(), folder.to_string());
    if let Some((at, data)) = merges()
        .lock()
        .ok()
        .and_then(|c| c.get(&cache_key).cloned())
    {
        if at.elapsed() < VIRTUAL_TTL {
            return Ok(Some(data));
        }
    }
    let members = crate::api::handlers::proxy_helpers::fetch_virtual_members(&state.db, repo.id)
        .await
        .map_err(|_| "virtual members not readable".to_string())?;
    let mut merge = MergedApkIndex::default();
    let mut found = false;
    for member in &members {
        let Some(data) = member_file(state, member, &format!("{folder}/{INDEX}")).await else {
            continue;
        };
        if let Some(text) = apkindex_text_from_archive(&data) {
            found = true;
            merge.extend(&text);
        }
    }
    if !found {
        return Ok(None);
    }
    let key = keypairs::for_repo(state, &repo.key)
        .await
        .map_err(|e| e.to_string())?;
    let data = Bytes::from(archive(&merge.text, tar_mtime_now(), key.as_ref())?);
    if let Ok(mut c) = merges().lock() {
        c.retain(|_, (at, _)| at.elapsed() < VIRTUAL_TTL);
        c.insert(cache_key, (Instant::now(), data.clone()));
    }
    Ok(Some(data))
}

async fn virtual_read(
    state: &SharedState,
    repo: &FmtRepo,
    method: &Method,
    path: &str,
) -> Option<Response> {
    let folder = index_folder(path)?;
    Some(match merged(state, repo, folder).await {
        Ok(Some(data)) => typed_response(method, CONTENT_TYPE, data),
        Ok(None) => not_found(path),
        Err(e) => {
            tracing::debug!(error = %e, key = %repo.key, "Alpine virtual index not merged");
            not_found(path)
        }
    })
}

// ---------------------------------------------------------------- hooks ----

/// Hooks of `alpine` repositories.
pub struct AlpineHooks;

#[async_trait]
impl FormatHooks for AlpineHooks {
    async fn after_deploy(&self, state: &SharedState, repo: &FmtRepo, path: &str, _: &Declared) {
        if !hosted(&repo.rclass) || Coords::of(path).is_none() {
            return;
        }
        if let Err(e) = record(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Alpine package not parsed");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        let path = path.trim_matches('/');
        if let Some(c) = Coords::of(path) {
            return Some(c.folder());
        }
        let last = path.rsplit('/').next().unwrap_or_default();
        (!last.contains('.')).then(String::new)
    }

    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        scope: &str,
    ) -> Result<(), String> {
        if repo.rclass == "virtual" {
            forget(&repo.key);
            return Ok(());
        }
        if !hosted(&repo.rclass) {
            return Ok(());
        }
        build_local(state, repo, scope).await
    }

    async fn before_read(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        method: &Method,
        path: &str,
    ) -> Option<Response> {
        if repo.rclass != "virtual" {
            return None;
        }
        virtual_read(state, repo, method, path).await
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::formats::keypairs::Signer;
    use crate::compat::formats::sign;
    use std::io::Read;

    fn pkg() -> ApkPkg {
        ApkPkg {
            name: "epapk".into(),
            version: "1.0-r0".into(),
            checksum: "Q1abc=".into(),
            size: 42,
            installed_size: 7,
            description: "multi\nline".into(),
            depends: vec!["so:libc.musl-x86_64.so.1".into(), "busybox".into()],
            provider_priority: Some(0),
            ..Default::default()
        }
    }

    #[test]
    fn coordinates_need_the_three_folders() {
        let c = Coords::of("v3.20/main/x86_64/epapk-1.0-r0.apk").unwrap();
        assert_eq!(c.folder(), "v3.20/main/x86_64");
        assert_eq!(c.arch, "x86_64");
        assert!(Coords::of("/v3.20/main/x86_64/a.apk").is_some());
        assert_eq!(Coords::of("stray/epapk-1.0-r0.apk"), None);
        assert_eq!(Coords::of("a/b/c/d/e.apk"), None);
        assert_eq!(Coords::of("a/b/c/APKINDEX.tar.gz"), None);
        assert_eq!(Coords::of("a//c/x.apk"), None);
    }

    #[test]
    fn properties_name_package_and_folders() {
        let c = Coords::of("v3.20/main/x86_64/epapk-1.0-r0.apk").unwrap();
        let p = pkg().properties(&c);
        let get = |k: &str| {
            p.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v[0].as_str())
        };
        assert_eq!(get("alpine.name"), Some("epapk"));
        assert_eq!(get("alpine.version"), Some("1.0-r0"));
        assert_eq!(get("alpine.branch"), Some("v3.20"));
        assert_eq!(get("alpine.repository"), Some("main"));
        assert_eq!(get("alpine.architecture"), Some("x86_64"));
    }

    #[test]
    fn stanza_follows_apk_index_order() {
        let s = pkg().stanza("x86_64");
        assert!(s.starts_with("C:Q1abc=\nP:epapk\nV:1.0-r0\nA:x86_64\nS:42\nI:7\nT:multi line\n"));
        assert!(s.contains("D:so:libc.musl-x86_64.so.1 busybox\n"));
        assert!(!s.contains("\nk:"));
        assert!(!s.contains("\no:"));
        assert!(s.ends_with("\n\n"));
    }

    #[test]
    fn index_folders() {
        assert_eq!(
            index_folder("v3.20/main/x86_64/APKINDEX.tar.gz"),
            Some("v3.20/main/x86_64")
        );
        assert_eq!(index_folder("/a/b/c/APKINDEX.tar.gz"), Some("a/b/c"));
        assert_eq!(index_folder("stray/APKINDEX.tar.gz"), None);
        assert_eq!(index_folder("a/b/c/x.apk"), None);
        assert_eq!(index_folder("APKINDEX.tar.gz"), None);
    }

    #[test]
    fn scopes() {
        let h = AlpineHooks;
        assert_eq!(
            h.index_scope("v3.20/main/x86_64/a-1-r0.apk"),
            Some("v3.20/main/x86_64".into())
        );
        assert_eq!(h.index_scope("stray/a-1-r0.apk"), None);
        assert_eq!(h.index_scope("v3.20/main"), Some(String::new()));
        assert_eq!(h.index_scope("v3.20/main/x86_64/APKINDEX.tar.gz"), None);
        assert_eq!(scope_pattern(""), "%.apk");
        assert_eq!(scope_pattern("v3_1/m/x"), "v3\\_1/m/x/%.apk");
        assert!(ApkPkg::parse(b"not an apk").is_none());
    }

    fn members(data: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = data;
        loop {
            let mut d = flate2::bufread::GzDecoder::new(rest);
            let mut inflated = Vec::new();
            d.read_to_end(&mut inflated).unwrap();
            let left = d.into_inner();
            let mut t = tar::Archive::new(&inflated[..]);
            for e in t.entries().unwrap() {
                let Ok(e) = e else { break };
                out.push(e.path().unwrap().to_string_lossy().into_owned());
            }
            if left.is_empty() {
                break;
            }
            rest = left;
        }
        out
    }

    #[test]
    fn archive_is_signed_only_with_an_rsa_pair() {
        let text = pkg().stanza("x86_64");
        let plain = archive(&text, 5, None).unwrap();
        assert_eq!(members(&plain), vec!["APKINDEX".to_string()]);
        assert_eq!(
            apkindex_text_from_archive(&plain).as_deref(),
            Some(text.as_str())
        );
        let key = KeyPair {
            name: "kp".into(),
            pair_type: PairType::Rsa,
            public_key: String::new(),
            signer: Signer::Rsa(Box::new(sign::tests::rsa_key())),
        };
        let signed = archive(&text, 5, Some(&key)).unwrap();
        assert_eq!(
            members(&signed),
            vec![".SIGN.RSA.kp.rsa.pub".to_string(), "APKINDEX".to_string()]
        );
        assert!(signed.ends_with(&plain));
        assert_eq!(
            apkindex_text_from_archive(&signed).as_deref(),
            Some(text.as_str())
        );
        // Deterministic: an unchanged folder rewrites identical bytes.
        assert_eq!(archive(&text, 5, Some(&key)).unwrap(), signed);
    }

    #[tokio::test]
    async fn build_skips_remote_repositories() {
        let state = crate::compat::tests::test_state();
        let mut repo = FmtRepo {
            id: Uuid::nil(),
            key: "a".into(),
            rclass: "remote".into(),
            package_type: "alpine".into(),
            config: json!({}),
        };
        assert_eq!(AlpineHooks.build_index(&state, &repo, "").await, Ok(()));
        repo.rclass = "virtual".into();
        assert_eq!(AlpineHooks.build_index(&state, &repo, "").await, Ok(()));
        assert!(AlpineHooks
            .before_read(&state, &repo, &Method::GET, "a/b.apk")
            .await
            .is_none());
        repo.rclass = "local".into();
        assert!(AlpineHooks
            .before_read(&state, &repo, &Method::GET, "a/b/c/APKINDEX.tar.gz")
            .await
            .is_none());
    }
}
