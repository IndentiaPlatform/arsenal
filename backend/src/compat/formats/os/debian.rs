//! Debian (plan O1): path-deploy indexing, signed `Release` files,
//! snapshots, merged virtual indexes and cached-remote coordinates.
//!
//! A `.deb` deployed into a local repository with the
//! `deb.distribution` / `deb.component` / `deb.architecture` matrix
//! parameters is parsed after the deploy ([`DebianHooks::after_deploy`]):
//! its control stanza, size and digests go into `artifact_metadata`
//! (format `debian`) and the item gets `deb.name`, `deb.version` and
//! `deb.maintainer`. The index queue then rewrites, per distribution,
//! `dists/<d>/<c>/binary-<a>/Packages` (+ `.gz` and every configured
//! optional compression) and `dists/<d>/Release` as generated files, plus
//! `InRelease` / `Release.gpg` when the repository has a primary key pair.
//! `.ddeb` packages are indexed only while `ddebSupported` is on.
//!
//! `by-hash/<ALGO>/<digest>` reads are answered on read from the index file
//! of that folder with that digest, for locals (and their snapshots) and
//! virtuals. A virtual merges the `Release` and `Packages` files of its
//! members on read and signs the result with its own key; the merged set is
//! cached briefly so `Release` and its signatures agree. A remote proxies;
//! a `.deb` it serves gets `deb.name`/`deb.version` on its cache entry, and
//! `indexCached` recomputes those for every cached package.
//!
//! `POST api/deb/<key>/snapshot` copies `dists/<d>/` to `snapshots/<tag>/`;
//! `api/deb/<key>/snapshots/<tag>/pool/...` reads the live `pool/`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::lang::{content_uri, deploy_bytes, stored};
use crate::compat::formats::{authz, keypairs};
use crate::formats::debian::DebianHandler;
use crate::models::repository::RepositoryType;

/// The largest control file read from a package.
const MAX_CONTROL: u64 = 4 << 20;

/// The largest remote package body parsed on the fly for its coordinates.
const MAX_REMOTE_PACKAGE: u64 = 256 << 20;

/// The largest member index a virtual merges.
pub(crate) const MAX_MEMBER_INDEX: usize = 256 << 20;

/// The largest snapshot request body.
const MAX_SNAPSHOT_BODY: usize = 64 << 10;

/// How long a virtual's merged indexes are reused.
const VIRTUAL_TTL: Duration = Duration::from_secs(60);

/// The optional index compressions, in the order they are written.
pub const OPTIONAL_FORMATS: &[&str] = &["bz2", "xz", "lzma", "zst"];

/// The architecture every distribution lists by default.
const DEFAULT_ARCH: &str = "i386";

/// Control fields the index writes itself.
const OWN_FIELDS: &[&str] = &[
    "filename",
    "size",
    "md5sum",
    "sha1",
    "sha256",
    "sha512",
    "description-md5",
];

// --------------------------------------------------------------- parsing ----

/// The raw control file of a `.deb` (`control` in its `control.tar*`).
pub fn control_text(deb: &[u8]) -> Option<String> {
    let (name, member) = DebianHandler::control_tar_member(deb).ok()?;
    let reader: Box<dyn Read + '_> = if name.ends_with(".gz") {
        Box::new(flate2::read::GzDecoder::new(member))
    } else if name.ends_with(".xz") {
        Box::new(xz2::read::XzDecoder::new(member))
    } else if name.ends_with(".zst") {
        Box::new(zstd::stream::read::Decoder::new(member).ok()?)
    } else {
        Box::new(member)
    };
    let mut archive = tar::Archive::new(reader);
    for entry in archive.entries().ok()? {
        let entry = entry.ok()?;
        let path = entry.path().ok()?.to_string_lossy().into_owned();
        if path.trim_start_matches("./") == "control" {
            let mut text = String::new();
            entry.take(MAX_CONTROL).read_to_string(&mut text).ok()?;
            return Some(text);
        }
    }
    None
}

/// The fields of one deb822 stanza in order; continuation lines stay in
/// the value (`"first\n second"`).
pub fn fields(stanza: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in stanza.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some((_, value)) = out.last_mut() {
                value.push('\n');
                value.push_str(line);
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

/// The value of field `name` (case-insensitive).
pub fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The stanzas of a `Packages` document.
pub fn stanzas(doc: &str) -> Vec<String> {
    doc.replace("\r\n", "\n")
        .split("\n\n")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("{s}\n"))
        .collect()
}

/// A package file the index lists.
pub fn is_package(path: &str, ddeb: bool) -> bool {
    path.ends_with(".deb") || path.ends_with(".udeb") || (ddeb && path.ends_with(".ddeb"))
}

fn is_any_package(path: &str) -> bool {
    is_package(path, true)
}

// ---------------------------------------------------------- index model ----

/// An indexed package: its control stanza, size and digests.
#[derive(Debug, Clone, PartialEq)]
pub struct Indexed {
    pub path: String,
    pub control: String,
    pub size: u64,
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
}

impl Indexed {
    pub fn of(path: &str, control: String, data: &[u8]) -> Self {
        use md5::{Digest, Md5};
        Self {
            path: path.trim_start_matches('/').to_string(),
            control,
            size: data.len() as u64,
            md5: hex::encode(Md5::digest(data)),
            sha1: hex::encode(sha1::Sha1::digest(data)),
            sha256: hex::encode(sha2::Sha256::digest(data)),
        }
    }

    fn from_metadata(path: String, meta: &Value) -> Option<Self> {
        let s = |k: &str| meta.get(k).and_then(Value::as_str).map(str::to_string);
        Some(Self {
            path,
            control: s("compat_control")?,
            size: meta.get("compat_size").and_then(Value::as_u64)?,
            md5: s("compat_md5")?,
            sha1: s("compat_sha1")?,
            sha256: s("compat_sha256")?,
        })
    }

    /// The `Packages` stanza: the control fields, then `Filename`, `Size`,
    /// `SHA1`, `SHA256` (no `MD5sum`, as the original).
    pub fn stanza(&self) -> String {
        let mut out = String::new();
        for (k, v) in fields(&self.control) {
            if OWN_FIELDS.contains(&k.to_ascii_lowercase().as_str()) {
                continue;
            }
            out.push_str(&format!("{k}: {v}\n"));
        }
        out.push_str(&format!("Filename: {}\n", self.path));
        out.push_str(&format!("Size: {}\n", self.size));
        out.push_str(&format!("SHA1: {}\n", self.sha1));
        out.push_str(&format!("SHA256: {}\n", self.sha256));
        out
    }
}

/// The coordinates a package is indexed under.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Coordinates {
    pub distributions: Vec<String>,
    pub components: Vec<String>,
    pub architectures: Vec<String>,
}

impl Coordinates {
    pub fn of(props: &Properties) -> Self {
        let values = |k: &str| -> Vec<String> {
            props
                .iter()
                .filter(|(key, _)| key == k)
                .flat_map(|(_, v)| v.iter())
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .collect()
        };
        Self {
            distributions: values("deb.distribution"),
            components: values("deb.component"),
            architectures: values("deb.architecture"),
        }
    }
}

/// The index of one distribution: `component → architecture → stanzas`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DistIndex {
    pub components: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    pub architectures: BTreeSet<String>,
}

impl DistIndex {
    fn with_default_arch() -> Self {
        let mut d = Self::default();
        d.architectures.insert(DEFAULT_ARCH.to_string());
        d
    }

    /// Add `stanza` under `comp`/`arch` (`all` goes into every
    /// architecture), skipping a package already listed there.
    fn add(&mut self, comp: &str, arch: &str, stanza: &str) {
        let comp = self.components.entry(comp.to_string()).or_default();
        let id = identity(stanza);
        let put = |list: &mut Vec<String>| {
            if !list.iter().any(|s| identity(s) == id) {
                list.push(stanza.to_string());
            }
        };
        if arch == "all" {
            put(comp.entry("all".to_string()).or_default());
        } else {
            self.architectures.insert(arch.to_string());
            put(comp.entry(arch.to_string()).or_default());
        }
    }

    /// The stanzas of `comp`/`arch` (`all` packages included).
    pub fn packages(&self, comp: &str, arch: &str) -> String {
        let Some(c) = self.components.get(comp) else {
            return String::new();
        };
        let mut list: Vec<&String> = c.get(arch).into_iter().flatten().collect();
        list.extend(c.get("all").into_iter().flatten());
        list.iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn identity(stanza: &str) -> (String, String, String) {
    let f = fields(stanza);
    let g = |k| field(&f, k).unwrap_or_default().to_string();
    (g("Package"), g("Version"), g("Architecture"))
}

/// Group indexed packages per distribution.
pub fn layout(packages: &[(Indexed, Coordinates)]) -> BTreeMap<String, DistIndex> {
    let mut out: BTreeMap<String, DistIndex> = BTreeMap::new();
    for (pkg, coords) in packages {
        let control = fields(&pkg.control);
        let own_arch = field(&control, "Architecture").unwrap_or("all").to_string();
        let archs = if coords.architectures.is_empty() {
            vec![own_arch]
        } else {
            coords.architectures.clone()
        };
        let comps = if coords.components.is_empty() {
            vec!["main".to_string()]
        } else {
            coords.components.clone()
        };
        let stanza = pkg.stanza();
        for d in &coords.distributions {
            let dist = out
                .entry(d.clone())
                .or_insert_with(DistIndex::with_default_arch);
            for c in &comps {
                for a in &archs {
                    dist.add(c, a, &stanza);
                }
            }
        }
    }
    out
}

/// The valid optional compressions of a repository configuration.
pub fn optional_formats(config: &Value) -> Vec<String> {
    let configured: Vec<&str> = config
        .get("optionalIndexCompressionFormats")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    OPTIONAL_FORMATS
        .iter()
        .filter(|f| configured.contains(f))
        .map(|f| f.to_string())
        .collect()
}

/// `data` compressed as `format` (`gz`, `bz2`, `xz`, `lzma`, `zst`).
pub fn compress(format: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let e = |e: std::io::Error| e.to_string();
    match format {
        "gz" => {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(data).map_err(e)?;
            enc.finish().map_err(e)
        }
        "bz2" => {
            let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
            enc.write_all(data).map_err(e)?;
            enc.finish().map_err(e)
        }
        "xz" => {
            let mut enc = xz2::write::XzEncoder::new(Vec::new(), 6);
            enc.write_all(data).map_err(e)?;
            enc.finish().map_err(e)
        }
        "lzma" => {
            let opts = xz2::stream::LzmaOptions::new_preset(6).map_err(|e| e.to_string())?;
            let stream = xz2::stream::Stream::new_lzma_encoder(&opts).map_err(|e| e.to_string())?;
            let mut enc = xz2::write::XzEncoder::new_stream(Vec::new(), stream);
            enc.write_all(data).map_err(e)?;
            enc.finish().map_err(e)
        }
        "zst" => zstd::encode_all(data, 3).map_err(e),
        other => Err(format!("unknown compression {other}")),
    }
}

/// The digest algorithms of `Release` and `by-hash`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algo {
    Md5,
    Sha1,
    Sha256,
}

impl Algo {
    pub const ALL: [Algo; 3] = [Algo::Md5, Algo::Sha1, Algo::Sha256];

    /// The `Release` section and `by-hash` folder name.
    pub fn name(self) -> &'static str {
        match self {
            Algo::Md5 => "MD5Sum",
            Algo::Sha1 => "SHA1",
            Algo::Sha256 => "SHA256",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == s)
    }

    pub fn digest(self, data: &[u8]) -> String {
        use sha2::Digest;
        match self {
            Algo::Md5 => hex::encode(md5::Md5::digest(data)),
            Algo::Sha1 => hex::encode(sha1::Sha1::digest(data)),
            Algo::Sha256 => hex::encode(sha2::Sha256::digest(data)),
        }
    }

    fn column(self) -> &'static str {
        match self {
            Algo::Md5 => "md5",
            Algo::Sha1 => "sha1",
            Algo::Sha256 => "sha256",
        }
    }
}

/// `(folder, algorithm, digest)` of a `<folder>/by-hash/<ALGO>/<digest>`
/// path.
pub fn by_hash(path: &str) -> Option<(&str, Algo, &str)> {
    let path = path.trim_matches('/');
    let (rest, digest) = path.rsplit_once('/')?;
    let (rest, algo) = rest.rsplit_once('/')?;
    let folder = rest.strip_suffix("/by-hash")?;
    let algo = Algo::parse(algo)?;
    let ok = !digest.is_empty() && digest.chars().all(|c| c.is_ascii_hexdigit());
    ok.then_some((folder, algo, digest))
}

/// What a `Release` file says about its distribution.
pub struct ReleaseInfo<'a> {
    pub dist: &'a str,
    pub origin: &'a str,
    pub label: &'a str,
    pub date: &'a str,
}

/// The index files of one distribution (paths relative to `dists/<d>/`)
/// and its `Release`, last.
pub fn dist_files(
    info: &ReleaseInfo<'_>,
    index: &DistIndex,
    formats: &[String],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for comp in index.components.keys() {
        for arch in &index.architectures {
            let dir = format!("{comp}/binary-{arch}");
            let plain = index.packages(comp, arch).into_bytes();
            files.push((format!("{dir}/Packages.gz"), compress("gz", &plain)?));
            for f in formats {
                files.push((format!("{dir}/Packages.{f}"), compress(f, &plain)?));
            }
            files.push((format!("{dir}/Packages"), plain));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let release = release_doc(info, index, &files);
    files.push(("Release".to_string(), release.into_bytes()));
    Ok(files)
}

/// The `Release` document listing `files`.
pub fn release_doc(
    info: &ReleaseInfo<'_>,
    index: &DistIndex,
    files: &[(String, Vec<u8>)],
) -> String {
    let comps: Vec<&str> = index.components.keys().map(String::as_str).collect();
    let archs: Vec<&str> = index.architectures.iter().map(String::as_str).collect();
    let mut out = format!(
        "Origin: {}\nLabel: {}\nSuite: {d}\nCodename: {d}\nDate: {}\nComponents: {}\n\
         Architectures: {}\nAcquire-By-Hash: yes\n",
        info.origin,
        info.label,
        info.date,
        comps.join(" "),
        archs.join(" "),
        d = info.dist,
    );
    for algo in Algo::ALL {
        out.push_str(algo.name());
        out.push_str(":\n");
        for (path, data) in files {
            out.push_str(&format!(
                " {} {:>16} {}\n",
                algo.digest(data),
                data.len(),
                path
            ));
        }
    }
    out
}

/// `Components` and `Architectures` of a `Release` document.
pub fn release_layout(release: &str) -> (Vec<String>, Vec<String>) {
    let f = fields(release.split("\n\n").next().unwrap_or_default());
    let list = |k| {
        field(&f, k)
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    (list("Components"), list("Architectures"))
}

/// The `Date:` of a `Release` written now.
pub fn release_date(now: chrono::DateTime<chrono::Utc>) -> String {
    now.format("%a, %d %b %Y %H:%M:%S UTC").to_string()
}

/// Sign `Release`: `InRelease` (clear-signed) and `Release.gpg` (detached).
fn signed(key: &keypairs::KeyPair, release: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let text = String::from_utf8_lossy(release);
    Ok(vec![
        ("InRelease".to_string(), key.clearsign(&text)?.into_bytes()),
        (
            "Release.gpg".to_string(),
            key.detached(release)?.into_bytes(),
        ),
    ])
}

pub(crate) fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

pub(crate) fn flag(config: &Value, key: &str) -> bool {
    config.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("gz") => "application/x-gzip",
        Some("bz2") => "application/x-bzip2",
        Some("xz") => "application/x-xz",
        Some("lzma") => "application/x-lzma",
        Some("zst") => "application/zstd",
        Some("deb" | "ddeb" | "udeb") => "application/vnd.debian.binary-package",
        _ if path.ends_with("Release.gpg") => "application/pgp-signature",
        _ => "text/plain",
    }
}

fn file_response(method: &Method, path: &str, data: Bytes) -> Response {
    typed_response(method, content_type(path), data)
}

/// A `200` carrying `data` (no body for `HEAD`).
pub(crate) fn typed_response(method: &Method, content_type: &'static str, data: Bytes) -> Response {
    let len = data.len();
    let body = if *method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(data)
    };
    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CONTENT_LENGTH, len.into());
    resp
}

pub(crate) fn not_found(path: &str) -> Response {
    ArtifactoryError::not_found(format!("Could not find resource '{path}'")).into_response()
}

// ---------------------------------------------------------- local index ----

/// Parse the package stored at `path` and record its metadata and
/// `deb.*` properties. `Ok(false)` for a file that is no package.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    record(state, repo, path, &bytes).await
}

async fn record(
    state: &SharedState,
    repo: &FmtRepo,
    path: &str,
    bytes: &[u8],
) -> Result<bool, String> {
    let Some(control) = control_text(bytes) else {
        return Ok(false);
    };
    let pkg = Indexed::of(path, control, bytes);
    let f = fields(&pkg.control);
    let (name, version) = (field(&f, "Package"), field(&f, "Version"));
    let (Some(name), Some(version)) = (name, version) else {
        return Ok(false);
    };
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo.id)
    .bind(path)
    .bind(name)
    .bind(version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id,)) = row else {
        return Err(format!("{path} is not stored"));
    };
    let native = DebianHandler::parse_control(&pkg.control).ok();
    let metadata = json!({
        "format": "debian",
        "package": name,
        "name": name,
        "version": version,
        "architecture": field(&f, "Architecture"),
        "maintainer": field(&f, "Maintainer"),
        "filename": store::file_name(path),
        "path": path,
        "control": native,
        "compat_control": pkg.control,
        "compat_size": pkg.size,
        "compat_md5": pkg.md5,
        "compat_sha1": pkg.sha1,
        "compat_sha256": pkg.sha256,
    });
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'debian', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET format = 'debian', metadata = $2",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    props::set(state, &repo.key, path, &package_props(&f)).await?;
    Ok(true)
}

/// The `deb.*` properties a package's control fields give.
pub fn package_props(control: &[(String, String)]) -> Properties {
    [
        ("deb.name", "Package"),
        ("deb.version", "Version"),
        ("deb.maintainer", "Maintainer"),
    ]
    .iter()
    .filter_map(|(p, f)| field(control, f).map(|v| (p.to_string(), vec![v.to_string()])))
    .collect()
}

/// The indexed packages of a local with their coordinates.
async fn indexed(
    state: &SharedState,
    repo: &FmtRepo,
) -> Result<Vec<(Indexed, Coordinates)>, String> {
    let ddeb = flag(&repo.config, "ddebSupported");
    let rows: Vec<(String, Value)> = arsenal_store::query_as(
        "SELECT a.path, m.metadata FROM artifacts a \
         JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND m.format = 'debian' \
           AND m.metadata ? 'compat_control' AND NOT starts_with(a.path, 'snapshots/') \
         ORDER BY a.path",
    )
    .bind(repo.id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let coords: Vec<(String, String, String)> = arsenal_store::query_as(
        "SELECT path, key, value FROM compat_properties WHERE repository_id = $1 \
           AND key IN ('deb.distribution', 'deb.component', 'deb.architecture') \
         ORDER BY path, key, value",
    )
    .bind(repo.id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let mut by_path: HashMap<String, Properties> = HashMap::new();
    for (path, k, v) in coords {
        let entry = by_path.entry(path).or_default();
        match entry.iter_mut().find(|(key, _)| *key == k) {
            Some((_, values)) => values.push(v),
            None => entry.push((k, vec![v])),
        }
    }
    Ok(rows
        .into_iter()
        .filter(|(path, _)| is_package(path, ddeb))
        .filter_map(|(path, meta)| {
            let c = Coordinates::of(by_path.get(&path)?);
            Indexed::from_metadata(path, &meta).map(|p| (p, c))
        })
        .filter(|(_, c)| !c.distributions.is_empty())
        .collect())
}

/// `Origin` and `Label` of the repository's Release files.
async fn origin_label(state: &SharedState, repo: &FmtRepo) -> (String, String) {
    let root = props::get(state, repo.id, "").await.unwrap_or_default();
    let get = |k: &str| {
        root.iter()
            .find(|(key, _)| key == k)
            .and_then(|(_, v)| v.first().cloned())
    };
    (
        get("deb.release.origin").unwrap_or_else(|| "Artifactory".into()),
        get("deb.release.label").unwrap_or_else(|| "Artifactory".into()),
    )
}

/// Rewrite every distribution's index of a local.
async fn build_local(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    let unindexed: Vec<String> = arsenal_store::query_scalar(
        "SELECT a.path FROM artifacts a \
         LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false \
           AND (a.path LIKE '%.deb' OR a.path LIKE '%.ddeb' OR a.path LIKE '%.udeb') \
           AND (m.artifact_id IS NULL OR NOT (m.metadata ? 'compat_control'))",
    )
    .bind(repo.id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    for path in unindexed {
        if let Err(e) = index_stored(state, repo, &path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Debian package not parsed");
        }
    }
    let packages = indexed(state, repo).await?;
    let dists = layout(&packages);
    let (origin, label) = origin_label(state, repo).await;
    let formats = optional_formats(&repo.config);
    let key = keypairs::for_repo(state, &repo.key)
        .await
        .map_err(|e| e.to_string())?;
    let date = release_date(chrono::Utc::now());
    let mut keep = Vec::new();
    for (dist, index) in &dists {
        let info = ReleaseInfo {
            dist,
            origin: &origin,
            label: &label,
            date: &date,
        };
        let mut files = dist_files(&info, index, &formats)?;
        if let Some(key) = &key {
            let release = files.last().map(|(_, d)| d.clone()).unwrap_or_default();
            files.extend(signed(key, &release)?);
        }
        for (rel, data) in files {
            let path = format!("dists/{dist}/{rel}");
            store::write(
                state,
                &repo.key,
                &path,
                Bytes::from(data),
                content_type(&rel),
            )
            .await?;
            keep.push(path);
        }
    }
    store::prune(state, &repo.key, repo.id, "dists/", &keep).await
}

/// A stored index file of `folder` with digest `digest`.
async fn stored_by_hash(
    state: &SharedState,
    repo: &FmtRepo,
    folder: &str,
    algo: Algo,
    digest: &str,
) -> Option<(String, Bytes)> {
    let path: Option<String> = arsenal_store::query_scalar(
        "SELECT path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND starts_with(path, $2) AND strpos(substr(path, length($2) + 1), '/') = 0 \
           AND lower(trim(CASE $4 WHEN 'md5' THEN checksum_md5 \
                                  WHEN 'sha1' THEN checksum_sha1 \
                                  ELSE checksum_sha256 END)) = lower($3) LIMIT 1",
    )
    .bind(repo.id)
    .bind(format!("{folder}/"))
    .bind(digest)
    .bind(algo.column())
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let path = path?;
    let data = store::read(state, &repo.key, &path).await.ok().flatten()?;
    Some((path, data))
}

// ---------------------------------------------------------------- remote ----

/// Record `deb.name`/`deb.version` on a remote's cache entry from the
/// package bytes.
async fn record_cached(state: &SharedState, repo: &FmtRepo, path: &str, bytes: &[u8]) {
    let Some(control) = control_text(bytes) else {
        return;
    };
    let f = fields(&control);
    if let Err(e) = props::set(state, &repo.key, path, &package_props(&f)).await {
        tracing::warn!(error = %e, key = %repo.key, path, "Cached Debian coordinates not stored");
    }
}

/// `indexCached`: recompute the coordinates of every cached package.
async fn build_remote(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    let Some(proxy) = state.proxy_service.as_ref() else {
        return Ok(());
    };
    for path in proxy.list_cached_paths(&repo.key).await {
        if !is_any_package(&path) {
            continue;
        }
        if let Ok(Some(body)) = proxy
            .get_cached_artifact_by_path_ignoring_expiry(&repo.key, &path)
            .await
        {
            record_cached(state, repo, &path, &body.content).await;
        }
    }
    Ok(())
}

/// Buffer a remote's package answer to read its control file, then hand
/// the same bytes on.
async fn remote_read(
    state: &SharedState,
    repo: &FmtRepo,
    path: &str,
    response: Response,
) -> Response {
    let small = response
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n <= MAX_REMOTE_PACKAGE);
    if response.status() != StatusCode::OK || !small {
        return response;
    }
    let (parts, body) = response.into_parts();
    #[allow(clippy::disallowed_methods)] // bounded by the Content-Length check
    let Ok(bytes) = axum::body::to_bytes(body, MAX_REMOTE_PACKAGE as usize).await
    else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    record_cached(state, repo, path, &bytes).await;
    Response::from_parts(parts, Body::from(bytes))
}

// --------------------------------------------------------------- virtual ----

type Bundle = Arc<BTreeMap<String, Bytes>>;
type BundleCache = Mutex<HashMap<(String, String), (Instant, Bundle)>>;

fn bundles() -> &'static BundleCache {
    static CACHE: OnceLock<BundleCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// A member's file, from storage (local) or through the proxy (remote).
pub(crate) async fn member_file(
    state: &SharedState,
    member: &crate::models::repository::Repository,
    path: &str,
) -> Option<Bytes> {
    match member.repo_type {
        RepositoryType::Remote => {
            let proxy = state.proxy_service.as_ref()?;
            proxy
                .fetch_artifact_capped(member, path, MAX_MEMBER_INDEX)
                .await
                .ok()
                .map(|(b, _)| b)
        }
        RepositoryType::Virtual => None,
        _ => store::read(state, &member.key, path).await.ok().flatten(),
    }
}

/// A member's `Packages` text, plain or decompressed from `.gz`.
async fn member_packages(
    state: &SharedState,
    member: &crate::models::repository::Repository,
    dir: &str,
) -> Option<String> {
    if let Some(b) = member_file(state, member, &format!("{dir}/Packages")).await {
        return Some(String::from_utf8_lossy(&b).into_owned());
    }
    let gz = member_file(state, member, &format!("{dir}/Packages.gz")).await?;
    let mut text = String::new();
    flate2::read::GzDecoder::new(&gz[..])
        .take(MAX_MEMBER_INDEX as u64)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// The merged, signed index files of `dist` over the virtual's members.
async fn merged(state: &SharedState, repo: &FmtRepo, dist: &str) -> Result<Bundle, String> {
    let cache_key = (repo.key.clone(), dist.to_string());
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
    let mut index = DistIndex::with_default_arch();
    let mut found = false;
    for member in &members {
        let Some(release) = member_file(state, member, &format!("dists/{dist}/Release")).await
        else {
            continue;
        };
        found = true;
        let (comps, archs) = release_layout(&String::from_utf8_lossy(&release));
        for comp in &comps {
            index.components.entry(comp.clone()).or_default();
            for arch in &archs {
                index.architectures.insert(arch.clone());
                let dir = format!("dists/{dist}/{comp}/binary-{arch}");
                let Some(text) = member_packages(state, member, &dir).await else {
                    continue;
                };
                for s in stanzas(&text) {
                    let f = fields(&s);
                    let own = field(&f, "Architecture").unwrap_or(arch);
                    index.add(comp, if own == "all" { "all" } else { arch }, &s);
                }
            }
        }
    }
    if !found {
        return Err(format!("no member has distribution {dist}"));
    }
    let (origin, label) = origin_label(state, repo).await;
    let date = release_date(chrono::Utc::now());
    let info = ReleaseInfo {
        dist,
        origin: &origin,
        label: &label,
        date: &date,
    };
    let mut files = dist_files(&info, &index, &optional_formats(&repo.config))?;
    if let Some(key) = keypairs::for_repo(state, &repo.key)
        .await
        .map_err(|e| e.to_string())?
    {
        let release = files.last().map(|(_, d)| d.clone()).unwrap_or_default();
        files.extend(signed(&key, &release)?);
    }
    let bundle: Bundle = Arc::new(
        files
            .into_iter()
            .map(|(p, d)| (p, Bytes::from(d)))
            .collect(),
    );
    if let Ok(mut c) = bundles().lock() {
        c.retain(|_, (at, _)| at.elapsed() < VIRTUAL_TTL);
        c.insert(cache_key, (Instant::now(), bundle.clone()));
    }
    Ok(bundle)
}

/// The file of a merged bundle a path names (`by-hash` included).
pub fn bundle_file<'a>(
    bundle: &'a BTreeMap<String, Bytes>,
    rel: &str,
) -> Option<(&'a str, &'a Bytes)> {
    if let Some((folder, algo, digest)) = by_hash(rel) {
        let prefix = format!("{folder}/");
        return bundle
            .iter()
            .filter(|(p, _)| {
                p.strip_prefix(&prefix)
                    .is_some_and(|name| !name.contains('/'))
            })
            .find(|(_, d)| algo.digest(d).eq_ignore_ascii_case(digest))
            .map(|(p, d)| (p.as_str(), d));
    }
    bundle.get_key_value(rel).map(|(p, d)| (p.as_str(), d))
}

/// `(distribution, path below dists/<d>/)` of a `dists/` path.
pub fn dists_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.trim_start_matches('/').strip_prefix("dists/")?;
    let (dist, rel) = rest.split_once('/')?;
    (!dist.is_empty() && !rel.is_empty()).then_some((dist, rel))
}

async fn virtual_read(
    state: &SharedState,
    repo: &FmtRepo,
    method: &Method,
    path: &str,
) -> Option<Response> {
    let (dist, rel) = dists_path(path)?;
    let bundle = match merged(state, repo, dist).await {
        Ok(b) => b,
        Err(e) => {
            tracing::debug!(error = %e, key = %repo.key, "Debian virtual index not merged");
            return Some(not_found(path));
        }
    };
    Some(match bundle_file(&bundle, rel) {
        Some((p, data)) => file_response(method, p, data.clone()),
        None => not_found(path),
    })
}

// -------------------------------------------------------------- snapshot ----

/// `POST api/deb/<key>/snapshot`: copy `dists/<d>/` under
/// `snapshots/<tag>/`.
async fn snapshot(state: &SharedState, repo: &FmtRepo, request: Request) -> Response {
    let headers = request.headers().clone();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a snapshot request (JSON), capped at MAX_SNAPSHOT_BODY (64 KiB) (#1608)
    let body = axum::body::to_bytes(request.into_body(), MAX_SNAPSHOT_BODY)
        .await
        .unwrap_or_default();
    let doc: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let text = |k: &str| {
        doc.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains('/') && *s != "." && *s != "..")
            .map(str::to_string)
    };
    let Some(distribution) = text("distribution") else {
        return ArtifactoryError::bad_request("A snapshot needs a 'distribution'").into_response();
    };
    let Some(tag) = text("tag") else {
        return ArtifactoryError::bad_request("A snapshot needs a 'tag'").into_response();
    };
    // Write on the snapshot folder before anything about the repository is
    // answered (its class, its distributions).
    let folder = format!("snapshots/{tag}");
    let hidden = || ArtifactoryError::not_found("Not Found").into_response();
    if let Err(refused) = authz::permit(&headers, &repo.key, "write", &folder, hidden).await {
        return refused;
    }
    if !hosted(&repo.rclass) {
        return ArtifactoryError::bad_request(format!(
            "Snapshots are supported only for local repositories, '{}' is not one",
            repo.key
        ))
        .into_response();
    }
    let prefix = format!("dists/{distribution}/");
    let files = match props::generated_under(state, repo.id, &prefix).await {
        Ok(f) => f,
        Err(e) => {
            return ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response()
        }
    };
    if files.is_empty() {
        return ArtifactoryError::bad_request(format!(
            "Distribution '{distribution}' has no metadata in repository '{}'",
            repo.key
        ))
        .into_response();
    }
    for path in files {
        let data = match store::read(state, &repo.key, &path).await {
            Ok(Some(d)) => d,
            Ok(None) => continue,
            Err(e) => {
                return ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response()
            }
        };
        if let Err(resp) =
            deploy_bytes(&headers, &repo.key, &format!("{folder}/{path}"), data).await
        {
            return resp;
        }
    }
    let source: Properties = vec![("deb.snapshot.source".into(), vec![repo.key.clone()])];
    if let Err(e) = props::set(state, &repo.key, &folder, &source).await {
        return ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain")],
        format!(
            "Snapshot of distribution '{distribution}' of repository '{}' created at {folder}",
            repo.key
        ),
    )
        .into_response()
}

/// The repository path an `api/deb/<key>/<rest>` read names: snapshot
/// packages come from the live `pool/`.
pub fn read_path(rest: &str) -> String {
    let rest = rest.trim_start_matches('/');
    if let Some(after) = rest.strip_prefix("snapshots/") {
        if let Some((_, inner)) = after.split_once('/') {
            if inner.starts_with("pool/") {
                return inner.to_string();
            }
        }
    }
    rest.to_string()
}

/// Answer an `api/deb/<key>/...` request this module owns; `Err` hands it
/// on (reindex calls, native routes).
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let method = request.method().clone();
    let owned = (method == Method::POST && rest.trim_matches('/') == "snapshot")
        || (matches!(method, Method::GET | Method::HEAD) && !rest.trim_matches('/').is_empty());
    if !owned {
        return Err(Box::new(request));
    }
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "debian")
    else {
        return Err(Box::new(request));
    };
    if method == Method::POST {
        // A repository the caller cannot see answers exactly like a missing
        // one: the native route decides (review finding 3).
        if authz::hidden(request.headers(), key).await {
            return Err(Box::new(request));
        }
        return Ok(snapshot(state, &repo, request).await);
    }
    Ok(stored(request, &content_uri(key, &read_path(rest))).await)
}

// ----------------------------------------------------------------- hooks ----

/// Hooks of `debian` repositories.
pub struct DebianHooks;

#[async_trait]
impl FormatHooks for DebianHooks {
    async fn after_deploy(&self, state: &SharedState, repo: &FmtRepo, path: &str, _: &Declared) {
        if !hosted(&repo.rclass) || !is_any_package(path) || path.starts_with("snapshots/") {
            return;
        }
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Debian package not parsed");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        let path = path.trim_matches('/');
        let feeds = is_any_package(path) || !path.contains('.') || path.is_empty();
        (feeds && !path.starts_with("dists") && !path.starts_with("snapshots")).then(String::new)
    }

    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _: &str,
    ) -> Result<(), String> {
        match repo.rclass.as_str() {
            "local" | "federated" => build_local(state, repo).await,
            "remote" => build_remote(state, repo).await,
            _ => Ok(()),
        }
    }

    async fn before_read(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        method: &Method,
        path: &str,
    ) -> Option<Response> {
        if repo.rclass == "virtual" {
            return virtual_read(state, repo, method, path).await;
        }
        if !hosted(&repo.rclass) {
            return None;
        }
        let (folder, algo, digest) = by_hash(path)?;
        Some(
            match stored_by_hash(state, repo, folder, algo, digest).await {
                Some((p, data)) => file_response(method, &p, data),
                None => not_found(path),
            },
        )
    }

    async fn after_read(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        response: Response,
    ) -> Response {
        if repo.rclass == "remote" && is_any_package(path) {
            return remote_read(state, repo, path, response).await;
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deb(control: &str) -> Vec<u8> {
        let ctl = crate::api::handlers::debian::control_tar_gz(control);
        let mut out = b"!<arch>\n".to_vec();
        crate::api::handlers::debian::append_ar_member(&mut out, "debian-binary", b"2.0\n");
        crate::api::handlers::debian::append_ar_member(&mut out, "control.tar.gz", &ctl);
        crate::api::handlers::debian::append_ar_member(&mut out, "data.tar.gz", &ctl);
        out
    }

    const CONTROL: &str = "Package: epdeb\nVersion: 1.0.0\nArchitecture: amd64\n\
        Maintainer: ep <ep@example.org>\nDescription: test\n more text\n";

    #[test]
    fn the_control_file_comes_out_of_the_package() {
        let text = control_text(&deb(CONTROL)).unwrap();
        let f = fields(&text);
        assert_eq!(field(&f, "package"), Some("epdeb"));
        assert_eq!(field(&f, "Description"), Some("test\n more text"));
        assert!(control_text(b"not a deb").is_none());
        let p = package_props(&f);
        assert_eq!(p[0], ("deb.name".to_string(), vec!["epdeb".to_string()]));
        assert_eq!(p.len(), 3);
    }

    fn pkg(path: &str, arch: &str) -> Indexed {
        let control = CONTROL.replace("amd64", arch);
        Indexed::of(path, control, b"data")
    }

    fn coords(d: &str, c: &str, a: &str) -> Coordinates {
        let props: Properties = vec![
            ("deb.distribution".into(), vec![d.into()]),
            ("deb.component".into(), vec![c.into()]),
            (
                "deb.architecture".into(),
                if a.is_empty() { vec![] } else { vec![a.into()] },
            ),
        ];
        Coordinates::of(&props)
    }

    #[test]
    fn stanzas_carry_filename_and_digests_but_no_md5() {
        let s = pkg("pool/e/epdeb.deb", "amd64").stanza();
        assert!(s.starts_with("Package: epdeb\n"));
        assert!(s.contains("Filename: pool/e/epdeb.deb\n"));
        assert!(s.contains("Size: 4\n"));
        assert!(s.contains(&format!("SHA256: {}\n", Algo::Sha256.digest(b"data"))));
        assert!(!s.contains("MD5sum"));
        assert!(s.contains("Description: test\n more text\n"));
    }

    #[test]
    fn layout_groups_per_distribution_and_adds_i386() {
        let all = pkg("pool/a.deb", "all");
        let d = layout(&[
            (pkg("pool/x.deb", "amd64"), coords("focal", "main", "amd64")),
            (all, coords("focal", "main", "")),
            (
                pkg("pool/y.deb", "amd64"),
                coords("jammy", "contrib", "amd64"),
            ),
        ]);
        assert_eq!(d.len(), 2);
        let focal = &d["focal"];
        assert_eq!(
            focal.architectures.iter().cloned().collect::<Vec<_>>(),
            vec!["amd64", "i386"]
        );
        assert!(focal.packages("main", "amd64").contains("pool/x.deb"));
        assert!(focal.packages("main", "amd64").contains("pool/a.deb"));
        assert!(focal.packages("main", "i386").contains("pool/a.deb"));
        assert!(!focal.packages("main", "i386").contains("pool/x.deb"));
        assert_eq!(focal.packages("nope", "amd64"), "");
        assert!(d["jammy"].components.contains_key("contrib"));
        // no distribution: not placed
        assert!(layout(&[(pkg("p.deb", "amd64"), Coordinates::default())]).is_empty());
    }

    #[test]
    fn release_lists_every_index_with_all_digests() {
        let d = layout(&[(pkg("pool/x.deb", "amd64"), coords("focal", "main", "amd64"))]);
        let info = ReleaseInfo {
            dist: "focal",
            origin: "Artifactory",
            label: "L",
            date: "now",
        };
        let files = dist_files(&info, &d["focal"], &["bz2".into(), "xz".into()]).unwrap();
        let (name, release) = files.last().unwrap();
        assert_eq!(name, "Release");
        let release = String::from_utf8(release.clone()).unwrap();
        for want in [
            "Origin: Artifactory\n",
            "Label: L\n",
            "Suite: focal\n",
            "Codename: focal\n",
            "Components: main\n",
            "Architectures: amd64 i386\n",
            "Acquire-By-Hash: yes\n",
            "MD5Sum:\n",
            "SHA1:\n",
            "SHA256:\n",
        ] {
            assert!(release.contains(want), "{want}");
        }
        assert!(release.contains("main/binary-amd64/Packages.xz\n"));
        assert!(release.contains("main/binary-i386/Packages.bz2\n"));
        let plain = files
            .iter()
            .find(|(p, _)| p == "main/binary-amd64/Packages")
            .unwrap();
        let line = format!(
            " {} {:>16} main/binary-amd64/Packages\n",
            Algo::Sha256.digest(&plain.1),
            plain.1.len()
        );
        assert!(release.contains(&line));
        assert_eq!(
            release_layout(&release),
            (
                vec!["main".to_string()],
                vec!["amd64".to_string(), "i386".to_string()]
            )
        );
    }

    #[test]
    fn compressions_round_trip() {
        let data = b"Package: x\n".repeat(50);
        let gz = compress("gz", &data).unwrap();
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&gz[..])
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, data);
        let xz = compress("xz", &data).unwrap();
        let mut out = Vec::new();
        xz2::read::XzDecoder::new(&xz[..])
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, data);
        let bz = compress("bz2", &data).unwrap();
        let mut out = Vec::new();
        bzip2::read::BzDecoder::new(&bz[..])
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, data);
        assert_eq!(
            zstd::decode_all(&compress("zst", &data).unwrap()[..]).unwrap(),
            data
        );
        assert!(!compress("lzma", &data).unwrap().is_empty());
        assert!(compress("zip", &data).is_err());
    }

    #[test]
    fn optional_formats_keep_the_canonical_order() {
        let c = json!({"optionalIndexCompressionFormats": ["zst", "bz2", "nope"]});
        assert_eq!(optional_formats(&c), vec!["bz2", "zst"]);
        assert!(optional_formats(&json!({})).is_empty());
    }

    #[test]
    fn by_hash_paths() {
        let (folder, algo, digest) =
            by_hash("dists/focal/main/binary-amd64/by-hash/SHA256/abc1").unwrap();
        assert_eq!(
            (folder, algo, digest),
            ("dists/focal/main/binary-amd64", Algo::Sha256, "abc1")
        );
        assert_eq!(by_hash("x/by-hash/MD5Sum/00").unwrap().1, Algo::Md5);
        assert!(by_hash("x/by-hash/SHA512/00").is_none());
        assert!(by_hash("x/by-hash/SHA1/zz").is_none());
        assert!(by_hash("x/Packages").is_none());
    }

    #[test]
    fn bundles_answer_plain_and_by_hash_paths() {
        let mut b = BTreeMap::new();
        b.insert(
            "main/binary-amd64/Packages".to_string(),
            Bytes::from_static(b"P"),
        );
        b.insert("Release".to_string(), Bytes::from_static(b"R"));
        assert_eq!(bundle_file(&b, "Release").unwrap().0, "Release");
        let h = Algo::Sha1.digest(b"P");
        let (p, _) = bundle_file(&b, &format!("main/binary-amd64/by-hash/SHA1/{h}")).unwrap();
        assert_eq!(p, "main/binary-amd64/Packages");
        assert!(bundle_file(&b, &format!("by-hash/SHA1/{h}")).is_none());
        assert!(bundle_file(&b, "InRelease").is_none());
    }

    #[test]
    fn merging_skips_duplicate_packages() {
        let mut d = DistIndex::with_default_arch();
        let s = pkg("pool/x.deb", "amd64").stanza();
        d.add("main", "amd64", &s);
        d.add("main", "amd64", &s);
        assert_eq!(stanzas(&d.packages("main", "amd64")).len(), 1);
        let two = format!("{s}\n{}", pkg("pool/y.deb", "arm64").stanza());
        assert_eq!(stanzas(&two).len(), 2);
    }

    #[test]
    fn paths_and_scopes() {
        assert_eq!(
            dists_path("dists/focal/Release"),
            Some(("focal", "Release"))
        );
        assert_eq!(dists_path("dists/focal"), None);
        assert_eq!(dists_path("pool/x.deb"), None);
        assert_eq!(read_path("snapshots/s1/pool/main/x.deb"), "pool/main/x.deb");
        assert_eq!(
            read_path("snapshots/s1/dists/focal/Release"),
            "snapshots/s1/dists/focal/Release"
        );
        assert_eq!(read_path("dists/focal/Release"), "dists/focal/Release");
        let h = DebianHooks;
        assert_eq!(h.index_scope("pool/x.deb"), Some(String::new()));
        assert_eq!(h.index_scope("pool/x.ddeb"), Some(String::new()));
        assert_eq!(h.index_scope("pool"), Some(String::new()));
        assert_eq!(h.index_scope("dists/focal/Release"), None);
        assert_eq!(h.index_scope("snapshots/s/dists/focal/Release"), None);
        assert_eq!(h.index_scope("readme.txt"), None);
        assert!(
            is_package("a.deb", false)
                && !is_package("a.ddeb", false)
                && is_package("a.ddeb", true)
        );
    }

    #[test]
    fn content_types_and_dates() {
        assert_eq!(content_type("Packages.gz"), "application/x-gzip");
        assert_eq!(content_type("Release.gpg"), "application/pgp-signature");
        assert_eq!(content_type("Release"), "text/plain");
        let t = chrono::DateTime::parse_from_rfc3339("2026-11-23T10:00:00Z").unwrap();
        assert_eq!(release_date(t.into()), "Mon, 23 Nov 2026 10:00:00 UTC");
        let r = file_response(&Method::HEAD, "Release", Bytes::from_static(b"abc"));
        assert_eq!(r.headers()[header::CONTENT_LENGTH], "3");
    }
}
