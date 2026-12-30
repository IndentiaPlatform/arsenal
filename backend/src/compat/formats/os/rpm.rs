//! RPM / YUM (plan O2): `repodata/` generation for locals, signed
//! `repomd.xml`, merged virtual metadata and `rpm.metadata.*` properties.
//!
//! An `.rpm` deployed into a local (or federated) repository is parsed after
//! the deploy ([`RpmHooks::after_deploy`]): its header fields, size and
//! SHA-1 go into `artifact_metadata` (key `compat_rpm`, next to whatever the
//! native handler recorded) and the item gets `rpm.metadata.name`,
//! `.version`, `.release`, `.arch`, `.epoch`, ... properties.
//!
//! While `calculateYumMetadata` is on, the index queue then rewrites, for
//! every metadata root (the first `yumRootDepth` folders of a package path),
//! `<root>/repodata/repomd.xml` with `primary` and `other` (and `filelists`
//! with `enableFileListsIndexing`), SHA-1 (`type="sha"`) checksums and
//! `location href` relative to the root, as generated files. A GPG
//! `primaryKeyPairRef` adds `repomd.xml.asc` and `repomd.xml.key`. While it
//! is off, only `POST api/yum/<key>` (the reindex scope [`FORCED`]) builds.
//!
//! A virtual merges its members' `primary`/`other`/`filelists` on read and
//! signs the merged `repomd.xml` with its own key; a remote proxies.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::body::Bytes;
use axum::http::Method;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::Digest;
use uuid::Uuid;

use crate::api::handlers::rpm::{push_rpm_entry_list, push_rpm_file_list, xml_escape};
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::formats::hooks::{FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::keypairs;
use crate::formats::rpm::{RpmHandler, RpmRepodataInfo, RPM_SOURCE_ARCH};

use super::debian::{
    compress, flag, hosted, member_file, not_found, typed_response, MAX_MEMBER_INDEX,
};

/// The reindex scope of `POST api/yum/<key>`: build even while automatic
/// calculation is off.
pub const FORCED: &str = "!";

/// The metadata key the parsed header is stored under.
const META_KEY: &str = "compat_rpm";

/// How long a virtual's merged metadata is reused.
const VIRTUAL_TTL: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------- model ----

/// An indexed package: the header fields the metadata lists.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RpmPkg {
    pub name: String,
    pub version: String,
    pub release: String,
    pub arch: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub sourcerpm: String,
    pub size: u64,
    pub sha1: String,
    #[serde(default)]
    pub info: RpmRepodataInfo,
}

impl RpmPkg {
    /// Parse a package; `None` for a file that is no RPM.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let h = RpmHandler::parse_rpm_header(data).ok()?;
        let info = RpmHandler::parse_rpm_repodata_info(data).unwrap_or_default();
        let arch = if info.source {
            RPM_SOURCE_ARCH.to_string()
        } else {
            h.arch
        };
        let opt = |v: Option<String>| v.unwrap_or_default();
        Some(Self {
            name: h.name,
            version: h.version,
            release: h.release,
            arch,
            summary: opt(h.summary),
            description: opt(h.description),
            license: opt(h.license),
            group: opt(h.group),
            url: opt(h.url),
            sourcerpm: opt(h.source_rpm),
            size: data.len() as u64,
            sha1: hex::encode(sha1::Sha1::digest(data)),
            info,
        })
    }

    fn epoch(&self) -> u64 {
        self.info.epoch.unwrap_or(0)
    }

    /// The `rpm.metadata.*` properties.
    pub fn properties(&self) -> Properties {
        let epoch = self.epoch().to_string();
        let vendor = self.info.vendor.clone().unwrap_or_default();
        [
            ("name", self.name.as_str()),
            ("version", &self.version),
            ("release", &self.release),
            ("arch", &self.arch),
            ("epoch", &epoch),
            ("summary", &self.summary),
            ("group", &self.group),
            ("license", &self.license),
            ("vendor", &vendor),
        ]
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (format!("rpm.metadata.{k}"), vec![v.to_string()]))
        .collect()
    }

    fn version_xml(&self) -> String {
        format!(
            "<version epoch=\"{}\" ver=\"{}\" rel=\"{}\"/>",
            self.epoch(),
            xml_escape(&self.version),
            xml_escape(&self.release)
        )
    }

    /// The `primary.xml` element; `href` is relative to the metadata root,
    /// `time` the file time.
    pub fn primary(&self, href: &str, time: i64) -> String {
        let i = &self.info;
        let s = |v: &Option<String>| xml_escape(v.as_deref().unwrap_or(""));
        let mut x = String::new();
        x.push_str("  <package type=\"rpm\">\n");
        x.push_str(&format!("    <name>{}</name>\n", xml_escape(&self.name)));
        x.push_str(&format!("    <arch>{}</arch>\n", xml_escape(&self.arch)));
        x.push_str(&format!("    {}\n", self.version_xml()));
        x.push_str(&format!(
            "    <checksum type=\"sha\" pkgid=\"YES\">{}</checksum>\n",
            self.sha1
        ));
        x.push_str(&format!(
            "    <summary>{}</summary>\n    <description>{}</description>\n",
            xml_escape(&self.summary),
            xml_escape(&self.description)
        ));
        x.push_str(&format!(
            "    <packager>{}</packager>\n    <url>{}</url>\n",
            s(&i.packager),
            xml_escape(&self.url)
        ));
        x.push_str(&format!(
            "    <time file=\"{time}\" build=\"{}\"/>\n",
            i.build_time.unwrap_or(0)
        ));
        x.push_str(&format!(
            "    <size package=\"{}\" installed=\"{}\" archive=\"{}\"/>\n",
            self.size,
            i.installed_size.unwrap_or(0),
            i.archive_size.unwrap_or(0)
        ));
        x.push_str(&format!("    <location href=\"{}\"/>\n", xml_escape(href)));
        x.push_str("    <format>\n");
        x.push_str(&format!(
            "      <rpm:license>{}</rpm:license>\n      <rpm:vendor>{}</rpm:vendor>\n",
            xml_escape(&self.license),
            s(&i.vendor)
        ));
        x.push_str(&format!(
            "      <rpm:group>{}</rpm:group>\n      <rpm:buildhost>{}</rpm:buildhost>\n",
            xml_escape(&self.group),
            s(&i.buildhost)
        ));
        x.push_str(&format!(
            "      <rpm:sourcerpm>{}</rpm:sourcerpm>\n",
            xml_escape(&self.sourcerpm)
        ));
        x.push_str(&format!(
            "      <rpm:header-range start=\"{}\" end=\"{}\"/>\n",
            i.header_start, i.header_end
        ));
        for (tag, list) in [
            ("rpm:provides", &i.provides),
            ("rpm:requires", &i.requires),
            ("rpm:conflicts", &i.conflicts),
            ("rpm:obsoletes", &i.obsoletes),
            ("rpm:suggests", &i.suggests),
            ("rpm:enhances", &i.enhances),
            ("rpm:recommends", &i.recommends),
            ("rpm:supplements", &i.supplements),
        ] {
            push_rpm_entry_list(&mut x, tag, list);
        }
        push_rpm_file_list(
            &mut x,
            "      ",
            i.files
                .iter()
                .filter(|f| crate::formats::rpm::is_primary_file(&f.path)),
        );
        x.push_str("    </format>\n  </package>\n");
        x
    }

    fn opening(&self) -> String {
        format!(
            "  <package pkgid=\"{}\" name=\"{}\" arch=\"{}\">\n    {}\n",
            self.sha1,
            xml_escape(&self.name),
            xml_escape(&self.arch),
            self.version_xml()
        )
    }

    /// The `filelists.xml` element.
    pub fn filelists(&self) -> String {
        let mut x = self.opening();
        push_rpm_file_list(&mut x, "    ", self.info.files.iter());
        x.push_str("  </package>\n");
        x
    }

    /// The `other.xml` element (no changelog entries).
    pub fn other(&self) -> String {
        format!("{}  </package>\n", self.opening())
    }
}

// ------------------------------------------------------------ documents ----

/// The package elements of the three metadata documents.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Docs {
    pub primary: Vec<String>,
    pub other: Vec<String>,
    /// `None` when file lists are not indexed.
    pub filelists: Option<Vec<String>>,
}

impl Docs {
    pub fn new(filelists: bool) -> Self {
        Self {
            filelists: filelists.then(Vec::new),
            ..Self::default()
        }
    }

    pub fn add(&mut self, pkg: &RpmPkg, href: &str, time: i64) {
        self.primary.push(pkg.primary(href, time));
        self.other.push(pkg.other());
        if let Some(f) = self.filelists.as_mut() {
            f.push(pkg.filelists());
        }
    }
}

fn document(kind: &str, packages: &[String]) -> String {
    let (root, ns) = match kind {
        "primary" => (
            "metadata",
            "http://linux.duke.edu/metadata/common\" xmlns:rpm=\"http://linux.duke.edu/metadata/rpm",
        ),
        "filelists" => ("filelists", "http://linux.duke.edu/metadata/filelists"),
        _ => ("otherdata", "http://linux.duke.edu/metadata/other"),
    };
    let mut x = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<{root} xmlns=\"{ns}\" packages=\"{}\">\n",
        packages.len()
    );
    for p in packages {
        x.push_str(p);
    }
    x.push_str(&format!("</{root}>\n"));
    x
}

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(data))
}

/// The files of a `repodata/` folder, names relative to it, `repomd.xml`
/// last.
pub fn repodata_files(docs: &Docs, now: i64) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut kinds: Vec<(&str, &[String])> =
        vec![("primary", &docs.primary), ("other", &docs.other)];
    if let Some(f) = &docs.filelists {
        kinds.push(("filelists", f));
    }
    let mut files = Vec::new();
    let mut repomd = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<repomd xmlns=\"http://linux.duke.edu/metadata/repo\" \
         xmlns:rpm=\"http://linux.duke.edu/metadata/rpm\">\n  <revision>{now}</revision>\n"
    );
    for (kind, packages) in kinds {
        let open = document(kind, packages).into_bytes();
        let gz = compress("gz", &open)?;
        let sum = sha1_hex(&gz);
        let name = format!("{sum}-{kind}.xml.gz");
        repomd.push_str(&format!(
            "  <data type=\"{kind}\">\n    <checksum type=\"sha\">{sum}</checksum>\n    \
             <open-checksum type=\"sha\">{}</open-checksum>\n    \
             <location href=\"repodata/{name}\"/>\n    <timestamp>{now}</timestamp>\n    \
             <size>{}</size>\n    <open-size>{}</open-size>\n  </data>\n",
            sha1_hex(&open),
            gz.len(),
            open.len()
        ));
        files.push((name, gz));
    }
    repomd.push_str("</repomd>\n");
    files.push(("repomd.xml".to_string(), repomd.into_bytes()));
    Ok(files)
}

/// Add `repomd.xml.asc` and `repomd.xml.key` for a GPG key pair.
fn sign(files: &mut Vec<(String, Vec<u8>)>, key: &keypairs::KeyPair) -> Result<(), String> {
    let repomd = files
        .iter()
        .find(|(n, _)| n == "repomd.xml")
        .map(|(_, d)| d.clone())
        .unwrap_or_default();
    files.push(("repomd.xml.asc".into(), key.detached(&repomd)?.into_bytes()));
    files.push(("repomd.xml.key".into(), key.public_key.clone().into_bytes()));
    Ok(())
}

/// The metadata root of a package path at `depth` (its first `depth`
/// folders) and the path relative to it; `None` when the path is not deep
/// enough or lies inside a `repodata/` folder.
pub fn root_of(path: &str, depth: usize) -> Option<(String, String)> {
    let path = path.trim_start_matches('/');
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() <= depth || parts.contains(&"repodata") {
        return None;
    }
    Some((parts[..depth].join("/"), parts[depth..].join("/")))
}

/// `(root prefix with trailing slash or "", file name)` of a
/// `[<root>/]repodata/<file>` path.
pub fn repodata_path(path: &str) -> Option<(&str, &str)> {
    let path = path.trim_start_matches('/');
    let (prefix, file) = if let Some(f) = path.strip_prefix("repodata/") {
        ("", f)
    } else {
        let at = path.find("/repodata/")?;
        (&path[..=at], &path[at + "/repodata/".len()..])
    };
    (!file.is_empty() && !file.contains('/')).then_some((prefix, file))
}

/// `(type, href)` of each `<data>` entry of a `repomd.xml`.
pub fn repomd_locations(repomd: &str) -> Vec<(String, String)> {
    let attr = |s: &str, name: &str| -> Option<String> {
        let start = s.find(&format!("{name}=\""))? + name.len() + 2;
        let end = s[start..].find('"')? + start;
        Some(s[start..end].to_string())
    };
    repomd
        .split("<data ")
        .skip(1)
        .filter_map(|chunk| {
            let kind = attr(chunk, "type")?;
            let loc = &chunk[chunk.find("<location")?..];
            Some((kind, attr(loc, "href")?))
        })
        .collect()
}

/// The `<package ...>...</package>` elements of a metadata document.
pub fn package_elements(doc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = doc;
    while let Some(start) = rest.find("<package") {
        let after = &rest[start + "<package".len()..];
        if !after.starts_with([' ', '>', '\n', '\t']) {
            rest = after;
            continue;
        }
        let Some(end) = after.find("</package>") else {
            break;
        };
        let end = start + "<package".len() + end + "</package>".len();
        out.push(format!("  {}\n", &rest[start..end]));
        rest = &rest[end..];
    }
    out
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next() {
        Some("gz") => "application/x-gzip",
        Some("xml") => "application/xml",
        Some("asc") => "application/pgp-signature",
        Some("key") => "application/pgp-keys",
        _ => "application/octet-stream",
    }
}

fn depth(config: &Value) -> usize {
    config
        .get("yumRootDepth")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(32) as usize
}

// ---------------------------------------------------------------- local ----

/// Parse the package stored at `path`, record its metadata and
/// `rpm.metadata.*` properties.
async fn record(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Some(pkg) = RpmPkg::parse(&bytes) else {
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
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, 'rpm', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = artifact_metadata.metadata || $2",
    )
    .bind(id)
    .bind(&block)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    props::set(state, &repo.key, path, &pkg.properties()).await?;
    Ok(true)
}

fn is_package(path: &str) -> bool {
    path.ends_with(".rpm") && !path.split('/').any(|p| p == "repodata")
}

/// Rewrite every metadata root of a local.
async fn build_local(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    let unparsed: Vec<String> = arsenal_store::query_scalar(
        "SELECT a.path FROM artifacts a \
         LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND a.path LIKE '%.rpm' \
           AND (m.artifact_id IS NULL OR NOT (m.metadata ? 'compat_rpm'))",
    )
    .bind(repo.id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    for path in unparsed.iter().filter(|p| is_package(p)) {
        if let Err(e) = record(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "RPM package not parsed");
        }
    }
    let rows: Vec<(String, Value, chrono::DateTime<chrono::Utc>)> = arsenal_store::query_as(
        "SELECT a.path, m.metadata -> 'compat_rpm', a.updated_at FROM artifacts a \
         JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND m.metadata ? 'compat_rpm' \
         ORDER BY a.path",
    )
    .bind(repo.id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let file_lists = flag(&repo.config, "enableFileListsIndexing");
    let depth = depth(&repo.config);
    let mut roots: BTreeMap<String, Docs> = BTreeMap::new();
    for (path, meta, at) in rows {
        let Some((root, href)) = is_package(&path).then(|| root_of(&path, depth)).flatten() else {
            continue;
        };
        let Ok(pkg) = serde_json::from_value::<RpmPkg>(meta) else {
            continue;
        };
        roots
            .entry(root)
            .or_insert_with(|| Docs::new(file_lists))
            .add(&pkg, &href, at.timestamp());
    }
    let key = keypairs::for_repo(state, &repo.key)
        .await
        .map_err(|e| e.to_string())?;
    let now = chrono::Utc::now().timestamp();
    let mut keep = Vec::new();
    for (root, docs) in &roots {
        let mut files = repodata_files(docs, now)?;
        if let Some(key) = &key {
            sign(&mut files, key)?;
        }
        let folder = if root.is_empty() {
            "repodata".to_string()
        } else {
            format!("{root}/repodata")
        };
        for (name, data) in files {
            let path = format!("{folder}/{name}");
            store::write(
                state,
                &repo.key,
                &path,
                Bytes::from(data),
                content_type(&name),
            )
            .await?;
            keep.push(path);
        }
    }
    store::prune(state, &repo.key, repo.id, "", &keep).await
}

// -------------------------------------------------------------- virtual ----

type Bundle = Arc<HashMap<String, Bytes>>;
type BundleCache = Mutex<HashMap<(String, String), (Instant, Bundle)>>;

fn bundles() -> &'static BundleCache {
    static CACHE: OnceLock<BundleCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn forget(key: &str) {
    if let Ok(mut c) = bundles().lock() {
        c.retain(|(k, _), _| k != key);
    }
}

fn gunzip(data: &[u8]) -> Option<String> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(data)
        .take(MAX_MEMBER_INDEX as u64)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// The merged, signed `repodata/` files of `prefix` over the members.
async fn merged(state: &SharedState, repo: &FmtRepo, prefix: &str) -> Result<Bundle, String> {
    let cache_key = (repo.key.clone(), prefix.to_string());
    if let Some((at, bundle)) = bundles()
        .lock()
        .ok()
        .and_then(|c| c.get(&cache_key).cloned())
    {
        if at.elapsed() < VIRTUAL_TTL {
            return Ok(bundle);
        }
    }
    let members = crate::api::handlers::proxy_helpers::fetch_virtual_members(&state.db, repo.id)
        .await
        .map_err(|_| "virtual members not readable".to_string())?;
    let mut docs = Docs::default();
    let mut found = false;
    for member in &members {
        let Some(repomd) =
            member_file(state, member, &format!("{prefix}repodata/repomd.xml")).await
        else {
            continue;
        };
        found = true;
        for (kind, href) in repomd_locations(&String::from_utf8_lossy(&repomd)) {
            let target = match kind.as_str() {
                "primary" => &mut docs.primary,
                "other" => &mut docs.other,
                "filelists" => docs.filelists.get_or_insert_with(Vec::new),
                _ => continue,
            };
            let Some(data) = member_file(state, member, &format!("{prefix}{href}")).await else {
                continue;
            };
            let text = if href.ends_with(".gz") {
                gunzip(&data)
            } else {
                Some(String::from_utf8_lossy(&data).into_owned())
            };
            target.extend(package_elements(&text.unwrap_or_default()));
        }
    }
    if !found {
        return Err(format!("no member has metadata under '{prefix}'"));
    }
    let mut files = repodata_files(&docs, chrono::Utc::now().timestamp())?;
    if let Some(key) = keypairs::for_repo(state, &repo.key)
        .await
        .map_err(|e| e.to_string())?
    {
        sign(&mut files, &key)?;
    }
    let bundle: Bundle = Arc::new(
        files
            .into_iter()
            .map(|(n, d)| (n, Bytes::from(d)))
            .collect(),
    );
    if let Ok(mut c) = bundles().lock() {
        c.retain(|_, (at, _)| at.elapsed() < VIRTUAL_TTL);
        c.insert(cache_key, (Instant::now(), bundle.clone()));
    }
    Ok(bundle)
}

async fn virtual_read(
    state: &SharedState,
    repo: &FmtRepo,
    method: &Method,
    path: &str,
) -> Option<Response> {
    let (prefix, file) = repodata_path(path)?;
    let bundle = match merged(state, repo, prefix).await {
        Ok(b) => b,
        Err(e) => {
            tracing::debug!(error = %e, key = %repo.key, "RPM virtual metadata not merged");
            return Some(not_found(path));
        }
    };
    Some(match bundle.get(file) {
        Some(data) => typed_response(method, content_type(file), data.clone()),
        None => not_found(path),
    })
}

// ---------------------------------------------------------------- hooks ----

/// Hooks of `rpm` repositories.
pub struct RpmHooks;

#[async_trait]
impl FormatHooks for RpmHooks {
    async fn after_deploy(&self, state: &SharedState, repo: &FmtRepo, path: &str, _: &Declared) {
        if !hosted(&repo.rclass) || !is_package(path) {
            return;
        }
        if let Err(e) = record(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "RPM package not parsed");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        let path = path.trim_matches('/');
        let last = path.rsplit('/').next().unwrap_or_default();
        (is_package(path) || !last.contains('.')).then(String::new)
    }

    fn reindex_scopes(&self, _: Option<&str>) -> Vec<String> {
        vec![FORCED.to_string()]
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
        let auto = flag(&repo.config, "calculateYumMetadata");
        if !hosted(&repo.rclass) || (scope != FORCED && !auto) {
            return Ok(());
        }
        build_local(state, repo).await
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
    use crate::services::curation_sync::{RpmEntry, RpmFileEntry};

    fn pkg() -> RpmPkg {
        RpmPkg {
            name: "basesystem".into(),
            version: "11".into(),
            release: "13.el9".into(),
            arch: "noarch".into(),
            summary: "The skeleton <package>".into(),
            license: "Public Domain".into(),
            size: 42,
            sha1: "ab".repeat(20),
            info: RpmRepodataInfo {
                epoch: Some(1),
                vendor: Some("Rocky".into()),
                provides: vec![RpmEntry {
                    name: "basesystem".into(),
                    ..Default::default()
                }],
                files: vec![
                    RpmFileEntry {
                        path: "/etc/x".into(),
                        kind: None,
                    },
                    RpmFileEntry {
                        path: "/usr/share/doc".into(),
                        kind: Some("dir".into()),
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn properties_carry_the_header_fields() {
        let p = pkg().properties();
        let get = |k: &str| {
            p.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v[0].clone())
        };
        assert_eq!(get("rpm.metadata.name").as_deref(), Some("basesystem"));
        assert_eq!(get("rpm.metadata.epoch").as_deref(), Some("1"));
        assert_eq!(get("rpm.metadata.vendor").as_deref(), Some("Rocky"));
        assert_eq!(get("rpm.metadata.group"), None);
    }

    #[test]
    fn package_elements_are_escaped_and_located() {
        let p = pkg();
        let primary = p.primary("el9/basesystem.rpm", 7);
        assert!(primary.contains("<location href=\"el9/basesystem.rpm\"/>"));
        assert!(primary.contains("checksum type=\"sha\" pkgid=\"YES\""));
        assert!(primary.contains("&lt;package&gt;"));
        assert!(primary.contains("<file>/etc/x</file>"));
        assert!(!primary.contains("/usr/share/doc"));
        assert!(primary.contains("epoch=\"1\""));
        assert!(p
            .filelists()
            .contains("<file type=\"dir\">/usr/share/doc</file>"));
        assert!(p.other().ends_with("</package>\n"));
    }

    #[test]
    fn repodata_lists_sha1_checksums_and_optional_filelists() {
        let mut docs = Docs::new(false);
        docs.add(&pkg(), "a.rpm", 1);
        let files = repodata_files(&docs, 5).unwrap();
        let (name, repomd) = files.last().unwrap();
        assert_eq!(name, "repomd.xml");
        let repomd = String::from_utf8(repomd.clone()).unwrap();
        assert!(repomd.contains("<data type=\"primary\">"));
        assert!(repomd.contains("<data type=\"other\">"));
        assert!(!repomd.contains("filelists"));
        assert!(repomd.contains("<checksum type=\"sha\">"));
        let locs = repomd_locations(&repomd);
        assert_eq!(locs.len(), 2);
        let (_, primary) = files
            .iter()
            .find(|(n, _)| n.ends_with("-primary.xml.gz"))
            .unwrap();
        assert_eq!(
            locs[0],
            ("primary".into(), format!("repodata/{}", files[0].0))
        );
        assert_eq!(sha1_hex(primary), files[0].0.split('-').next().unwrap());
        let text = gunzip(primary).unwrap();
        assert!(text.contains("packages=\"1\""));
        assert_eq!(package_elements(&text), docs.primary);

        let mut docs = Docs::new(true);
        docs.add(&pkg(), "a.rpm", 1);
        let files = repodata_files(&docs, 5).unwrap();
        assert_eq!(files.len(), 4);
        assert!(files[2].0.ends_with("-filelists.xml.gz"));
    }

    #[test]
    fn roots_follow_the_depth() {
        assert_eq!(
            root_of("el9/basesystem.rpm", 0),
            Some((String::new(), "el9/basesystem.rpm".into()))
        );
        assert_eq!(
            root_of("el9/x/b.rpm", 1),
            Some(("el9".into(), "x/b.rpm".into()))
        );
        assert_eq!(root_of("b.rpm", 1), None);
        assert_eq!(root_of("repodata/b.rpm", 0), None);
        assert_eq!(depth(&json!({"yumRootDepth": 2})), 2);
        assert_eq!(depth(&json!({})), 0);
    }

    #[test]
    fn repodata_paths_split_root_and_file() {
        assert_eq!(
            repodata_path("repodata/repomd.xml"),
            Some(("", "repomd.xml"))
        );
        assert_eq!(
            repodata_path("/el9/repodata/x-primary.xml.gz"),
            Some(("el9/", "x-primary.xml.gz"))
        );
        assert_eq!(repodata_path("repodata/"), None);
        assert_eq!(repodata_path("a/b.rpm"), None);
        assert_eq!(repodata_path("repodata/a/b"), None);
    }

    #[test]
    fn element_scan_skips_other_tags() {
        let doc = "<metadata><packages/><package type=\"rpm\"><name>a</name></package>\
                   <package pkgid=\"x\"></package><package";
        let found = package_elements(doc);
        assert_eq!(found.len(), 2);
        assert!(found[0].starts_with("  <package type"));
    }

    #[test]
    fn scopes_and_content_types() {
        let h = RpmHooks;
        assert_eq!(h.index_scope("a/b.rpm"), Some(String::new()));
        assert_eq!(h.index_scope("a/folder"), Some(String::new()));
        assert_eq!(h.index_scope("repodata/repomd.xml"), None);
        assert_eq!(h.index_scope("repodata/x.rpm"), None);
        assert_eq!(h.reindex_scopes(None), vec![FORCED.to_string()]);
        assert_eq!(content_type("repomd.xml.asc"), "application/pgp-signature");
        assert_eq!(content_type("repomd.xml.key"), "application/pgp-keys");
        assert_eq!(content_type("x.xml.gz"), "application/x-gzip");
        assert_eq!(content_type("repomd.xml"), "application/xml");
        assert!(RpmPkg::parse(b"not an rpm").is_none());
    }

    #[tokio::test]
    async fn build_skips_manual_and_remote_repositories() {
        let state = crate::compat::tests::test_state();
        let mut repo = FmtRepo {
            id: Uuid::nil(),
            key: "r".into(),
            rclass: "local".into(),
            package_type: "rpm".into(),
            config: json!({"calculateYumMetadata": false}),
        };
        assert_eq!(RpmHooks.build_index(&state, &repo, "").await, Ok(()));
        repo.rclass = "remote".into();
        assert_eq!(RpmHooks.build_index(&state, &repo, FORCED).await, Ok(()));
        repo.rclass = "virtual".into();
        assert_eq!(RpmHooks.build_index(&state, &repo, FORCED).await, Ok(()));
        assert!(RpmHooks
            .before_read(&state, &repo, &Method::GET, "a/b.rpm")
            .await
            .is_none());
    }
}
