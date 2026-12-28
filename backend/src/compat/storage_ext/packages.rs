//! `GET api/v1/packages/index`: the packages of the repositories the caller
//! reads, for the web UI's Packages pages, a page at a time.
//!
//! The pages used to list them with one AQL `items.find` over every file of
//! every repository. On a registry with tens of thousands of image tags that
//! query reads each manifest from storage to list its layers, and it cannot
//! be cancelled. Here the packages come from an index kept in memory and
//! built from shared immutable tables on a worker thread. The list can use
//! a previous build during refresh. Missing package versions read live.
//!
//! The list does not need manifest sizes. Image details join the selected
//! image's tags and manifests separately.
//!
//! * A container repository's packages are its images, its versions the
//!   tags in `oci_tags`. No manifest is read; a reference by digest is no
//!   version. Details read one image's tags live, like Recent reads live
//!   publications.
//! * Any other repository's files are mapped onto `name` + `version` by
//!   [`coordinates_of`], the rules the web UI applied to the AQL listing.
//!
//! The index holds every repository; a request sees the packages of the
//! repositories it may read, on a path-scoped repository only the files
//! its permission target lets through (the AQL rule: a container repository
//! is shown only to a caller who reads it whole).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant};

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    routing::get,
    Extension, Json, Router,
};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;

use super::super::access_tokens::{narrowed_groups, presented_secret};
use super::super::auth::{CompatAuthState, CompatUser};
use super::super::error::ArtifactoryError;
use super::super::items::{ReadScope, RepoScope};
use super::super::oci_storage;
use super::super::repos::model::PackageType;
use super::super::storage::db_err;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// Age after which a request starts a background rebuild.
const FRESH: Duration = Duration::from_secs(300);
/// Repositories a caller may read before the request is refused (AQL's cap).
const REPO_CAP: i64 = 100_000;
/// Default and ceiling of the `limit` parameter.
const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: usize = 500;

pub fn routes(auth: CompatAuthState) -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/v1/packages/index", get(list))
        .route("/artifactory/api/v1/packages/index/recent", get(recent))
        .route("/artifactory/api/v1/packages/index/package", get(package))
        .layer(Extension(auth))
}

// ----------------------------------------------------------- coordinates --

/// A file's package name and version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coordinates {
    pub name: String,
    pub version: String,
}

fn coords(name: impl Into<String>, version: impl Into<String>) -> Option<Coordinates> {
    Some(Coordinates {
        name: name.into(),
        version: version.into(),
    })
}

/// A file's properties, values in stored order.
pub type Props = BTreeMap<String, Vec<String>>;

const MAVEN_LIKE: [&str; 4] = ["maven", "gradle", "ivy", "sbt"];

/// Property prefixes that carry `<prefix>.name` / `<prefix>.version`, by
/// package type.
const NAME_PROPS: [(&str, &[&str]); 10] = [
    ("npm", &["npm"]),
    ("helm", &["chart", "helm"]),
    ("conda", &["conda"]),
    ("cran", &["cran"]),
    ("debian", &["deb"]),
    ("rpm", &["rpm.metadata"]),
    ("cargo", &["crate"]),
    ("gems", &["gem"]),
    ("composer", &["composer"]),
    ("nuget", &["nuget"]),
];

/// Every property key [`coordinates_of`] reads.
pub fn coordinate_keys() -> Vec<String> {
    let mut keys = vec!["pypi.name".to_string(), "pypi.version".to_string()];
    for (_, prefixes) in NAME_PROPS {
        for p in prefixes {
            for suffix in ["name", "id", "version"] {
                keys.push(format!("{p}.{suffix}"));
            }
        }
    }
    keys
}

static SIDE_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(\.(sha1|sha256|sha512|md5|asc)$)|^maven-metadata\.xml").unwrap()
});
static DASHED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.+?)-(\d[^-]*(?:-[^-]+)*)$").unwrap());
static TGZ: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.tgz$").unwrap());
static GENERIC_ARCHIVE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.(tar\.gz|tgz|zip|tar|jar|gem|crate|nupkg)$").unwrap());
static PYPI_SDIST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.(tar\.gz|tar\.bz2|zip|egg)$").unwrap());
static DEB_CRAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.(deb|tar\.gz|tgz|zip)$").unwrap());
static CONDA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.(tar\.bz2|conda)$").unwrap());

fn first<'a>(props: &'a Props, key: &str) -> Option<&'a str> {
    props
        .get(key)?
        .iter()
        .map(String::as_str)
        .find(|v| !v.trim().is_empty())
}

/// `file` without the extension `ext` matches, or `None` without one.
fn stem<'a>(file: &'a str, ext: &Regex) -> Option<&'a str> {
    ext.find(file).map(|m| &file[..m.start()])
}

/// `<name>-<version>.<ext>`, the version starting with a digit.
fn dashed(file: &str, ext: &Regex) -> Option<Coordinates> {
    let caps = DASHED.captures(stem(file, ext)?)?;
    coords(&caps[1], &caps[2])
}

fn from_props(kind: &str, props: &Props) -> Option<Coordinates> {
    let (_, prefixes) = NAME_PROPS.iter().find(|(k, _)| *k == kind)?;
    prefixes.iter().find_map(|p| {
        let name =
            first(props, &format!("{p}.name")).or_else(|| first(props, &format!("{p}.id")))?;
        let version = first(props, &format!("{p}.version"))?;
        coords(name, version)
    })
}

fn pypi(file: &str, props: &Props) -> Option<Coordinates> {
    if let (Some(n), Some(v)) = (first(props, "pypi.name"), first(props, "pypi.version")) {
        return coords(n, v);
    }
    if file.to_ascii_lowercase().ends_with(".whl") {
        let mut parts = file.split('-');
        let (n, v) = (parts.next()?, parts.next()?);
        return (!n.is_empty() && !v.is_empty())
            .then(|| coords(n, v))
            .flatten();
    }
    let s = stem(file, &PYPI_SDIST)?;
    let at = s.rfind('-')?;
    (at > 0 && at < s.len() - 1)
        .then(|| coords(&s[..at], &s[at + 1..]))
        .flatten()
}

/// Name and version of a file of a (non-container) repository of package
/// type `kind` (lowercase): the format's own properties when set, else its
/// layout. `None` for files that are no package (indexes, checksums, loose
/// files). The same rules as the web UI's `coordinatesOf`.
pub fn coordinates_of(kind: &str, path: &str, props: &Props) -> Option<Coordinates> {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let (file, dirs) = segs.split_last()?;
    if SIDE_FILE.is_match(file) {
        return None;
    }
    if let Some(c) = from_props(kind, props) {
        return Some(c);
    }
    if MAVEN_LIKE.contains(&kind) {
        let [group @ .., artifact, version] = dirs else {
            return None;
        };
        if group.is_empty() {
            return None;
        }
        return coords(format!("{}:{artifact}", group.join(".")), *version);
    }
    match kind {
        "npm" => {
            TGZ.find(file)?;
            let at = dirs.iter().position(|d| *d == "-");
            let name = dirs[..at.unwrap_or(dirs.len())].join("/");
            if name.is_empty() {
                return dashed(file, &TGZ);
            }
            let base = name.rsplit('/').next().unwrap_or(&name);
            let version = file.strip_prefix(&format!("{base}-"))?;
            coords(name.clone(), &version[..version.len() - 4])
        }
        "pypi" => pypi(file, props),
        "helm" => dashed(file, &TGZ),
        "debian" | "cran" => {
            let mut parts = stem(file, &DEB_CRAN)?.split('_');
            let (n, v) = (parts.next()?, parts.next()?);
            (!n.is_empty() && !v.is_empty())
                .then(|| coords(n, v))
                .flatten()
        }
        "conda" => {
            let parts: Vec<&str> = stem(file, &CONDA)?.split('-').collect();
            let n = parts.len();
            (n >= 3)
                .then(|| coords(parts[..n - 2].join("-"), parts[n - 2]))
                .flatten()
        }
        _ => match dirs {
            [name @ .., version] if !name.is_empty() => coords(name.join("/"), *version),
            _ => dashed(file, &GENERIC_ARCHIVE),
        },
    }
}

// ------------------------------------------------------------- versions --

/// `localeCompare` with `numeric: true`, closely enough: digit runs by
/// value, other text case-insensitively, then by case.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    fn runs(s: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut start = 0;
        let bytes = s.as_bytes();
        for i in 1..=bytes.len() {
            if i == bytes.len() || bytes[i].is_ascii_digit() != bytes[start].is_ascii_digit() {
                if !s.is_char_boundary(i) {
                    continue;
                }
                out.push(&s[start..i]);
                start = i;
            }
        }
        out
    }
    let (ra, rb) = (runs(a), runs(b));
    for (x, y) in ra.iter().zip(rb.iter()) {
        let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
        let o = if digits(x) && digits(y) {
            let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        } else {
            x.to_lowercase().cmp(&y.to_lowercase())
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    ra.len().cmp(&rb.len()).then_with(|| b.cmp(a)) // lowercase before uppercase, as ICU sorts
}

/// Numeric-aware version order: `1.10` after `1.9`, a pre-release
/// (`1.0-rc1`) before its release. The web UI's `compareVersions`.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let pa: Vec<&str> = a.split(['.', '+']).collect();
    let pb: Vec<&str> = b.split(['.', '+']).collect();
    for i in 0..pa.len().max(pb.len()) {
        let (Some(x), Some(y)) = (pa.get(i), pb.get(i)) else {
            return if pa.len() < pb.len() {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        };
        let (xn, xr) = x.split_once('-').unwrap_or((x, ""));
        let (yn, yr) = y.split_once('-').unwrap_or((y, ""));
        let c = natural_cmp(xn, yn);
        if c != Ordering::Equal {
            return c;
        }
        if xr != yr {
            return match (xr.is_empty(), yr.is_empty()) {
                (true, _) => Ordering::Greater,
                (_, true) => Ordering::Less,
                _ => natural_cmp(xr, yr),
            };
        }
    }
    Ordering::Equal
}

/// A `*` / `?` wildcard query as a case-insensitive pattern matching
/// anywhere in a name (the web UI's `wildcardMatcher`).
pub fn wildcard(query: &str) -> Option<Regex> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let source: String = query
        .chars()
        .map(|c| match c {
            '*' => ".*".to_string(),
            '?' => ".".to_string(),
            c => regex::escape(&c.to_string()),
        })
        .collect();
    Regex::new(&format!("(?i){source}")).ok()
}

// ---------------------------------------------------------------- index --

/// What the index knows of a repository.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoInfo {
    pub key: String,
    /// Package type, lowercase: the route segment.
    pub kind: String,
    /// Package type as the repository lists it.
    pub label: String,
    pub container: bool,
}

/// One stored file of a package version.
#[derive(Debug, Clone, PartialEq)]
pub struct FileRef {
    pub repo: Uuid,
    /// Repository-relative, no leading or trailing `/`.
    pub path: String,
    pub size: i64,
    pub modified: DateTime<Utc>,
    /// A container tag's manifest: its digest and media type.
    pub manifest: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pkg {
    pub kind: String,
    pub label: String,
    pub name: String,
    sources: BTreeSet<Uuid>,
    pub versions: BTreeMap<String, Vec<FileRef>>,
}

impl Pkg {
    fn compare_key(&self, name: &str, kind: &str) -> Ordering {
        natural_cmp(&self.name, name)
            .then_with(|| self.name.as_str().cmp(name))
            .then_with(|| self.kind.as_str().cmp(kind))
    }
}

/// The finished index: packages by name, then type.
#[derive(Debug, Default)]
pub struct Index {
    pub pkgs: Vec<Pkg>,
    pub repos: HashMap<Uuid, RepoInfo>,
}

/// Rows folded into packages.
#[derive(Debug, Default)]
pub struct Builder {
    pkgs: HashMap<(String, String), Pkg>,
    repos: HashMap<Uuid, RepoInfo>,
}

impl Builder {
    pub fn new(repos: HashMap<Uuid, RepoInfo>) -> Self {
        Self {
            pkgs: HashMap::new(),
            repos,
        }
    }

    fn add(&mut self, c: Coordinates, file: FileRef) {
        let Some(info) = self.repos.get(&file.repo) else {
            return;
        };
        let pkg = self
            .pkgs
            .entry((info.kind.clone(), c.name.clone()))
            .or_insert_with(|| Pkg {
                kind: info.kind.clone(),
                label: info.label.clone(),
                name: c.name,
                versions: BTreeMap::new(),
                sources: BTreeSet::new(),
            });
        pkg.sources.insert(file.repo);
        pkg.versions.entry(c.version).or_default().push(file);
    }

    /// A file of a repository that is not a container repository.
    pub fn add_file(
        &mut self,
        repo: Uuid,
        path: &str,
        size: i64,
        modified: DateTime<Utc>,
        props: &Props,
    ) {
        let Some(info) = self.repos.get(&repo).filter(|i| !i.container) else {
            return;
        };
        let path = path.trim_matches('/');
        let Some(c) = coordinates_of(&info.kind, path, props) else {
            return;
        };
        self.add(
            c,
            FileRef {
                repo,
                path: path.to_string(),
                size,
                modified,
                manifest: None,
            },
        );
    }

    /// A tag of a container repository; a reference by digest is skipped.
    pub fn add_tag(&mut self, repo: Uuid, row: &oci_storage::TagRow, size: i64) {
        if row.tag.starts_with("sha256:") || !self.repos.get(&repo).is_some_and(|i| i.container) {
            return;
        }
        self.add(
            Coordinates {
                name: row.name.clone(),
                version: row.tag.clone(),
            },
            FileRef {
                repo,
                path: row.manifest_path(),
                size,
                modified: row.updated,
                manifest: Some((row.digest.clone(), row.content_type.clone())),
            },
        );
    }

    pub fn finish(self) -> Index {
        let mut pkgs: Vec<Pkg> = self.pkgs.into_values().collect();
        pkgs.sort_by(|a, b| a.compare_key(&b.name, &b.kind));
        Index {
            pkgs,
            repos: self.repos,
        }
    }
}

// ----------------------------------------------------------------- views --

/// Whether the caller may see `f`.
fn admits(scope: &ReadScope, repos: &HashMap<Uuid, RepoInfo>, f: &FileRef) -> bool {
    match scope.repos.get(&f.repo) {
        Some((_, RepoScope::Whole)) => true,
        Some((_, s)) => !repos.get(&f.repo).is_some_and(|i| i.container) && s.admits(&f.path),
        None => false,
    }
}

/// The versions of `pkg` the caller sees, each with its visible files.
fn visible<'a>(
    index: &'a Index,
    scope: &ReadScope,
    pkg: &'a Pkg,
) -> Vec<(&'a str, Vec<&'a FileRef>)> {
    pkg.versions
        .iter()
        .filter_map(|(v, files)| {
            let seen: Vec<&FileRef> = files
                .iter()
                .filter(|f| admits(scope, &index.repos, f))
                .collect();
            (!seen.is_empty()).then_some((v.as_str(), seen))
        })
        .collect()
}

fn repo_keys<'a>(index: &Index, files: impl IntoIterator<Item = &'a FileRef>) -> Vec<String> {
    let keys: BTreeSet<&str> = files
        .into_iter()
        .filter_map(|f| index.repos.get(&f.repo).map(|r| r.key.as_str()))
        .collect();
    keys.into_iter().map(String::from).collect()
}

const fn is_false(b: &bool) -> bool {
    !*b
}

fn is_skill(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|f| f.eq_ignore_ascii_case("SKILL.md"))
}

/// One row of the package list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageRow {
    #[serde(rename = "type")]
    pub kind: String,
    pub type_label: String,
    pub name: String,
    pub latest: String,
    pub version_count: usize,
    pub repos: Vec<String>,
    pub modified: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "is_false")]
    pub skill: bool,
}

fn row(index: &Index, pkg: &Pkg, versions: &[(&str, Vec<&FileRef>)]) -> PackageRow {
    let files = || versions.iter().flat_map(|(_, f)| f.iter().copied());
    PackageRow {
        kind: pkg.kind.clone(),
        type_label: pkg.label.clone(),
        name: pkg.name.clone(),
        latest: versions
            .iter()
            .map(|(v, _)| *v)
            .max_by(|a, b| compare_versions(a, b))
            .unwrap_or_default()
            .to_string(),
        version_count: versions.len(),
        repos: repo_keys(index, files()),
        modified: files().map(|f| f.modified).max(),
        skill: files().any(|f| is_skill(&f.path)),
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    pub q: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub repo: Option<String>,
    /// Comma-separated repository keys (a project scope); all when absent.
    pub repos: Option<String>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
    #[serde(default)]
    pub refresh: bool,
}

/// One page of the package list, with the filter choices.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListBody {
    /// Every package the caller can see, before `q`, `type` and `repo`:
    /// the web tells "nothing here" from "no match" by it.
    pub all: usize,
    /// The packages left after the filters; `packages` is one page of them.
    pub total: usize,
    pub offset: usize,
    pub limit: usize,
    /// `(type, label)` of every visible package, by label.
    pub types: Vec<TypeFacet>,
    /// Keys of the repositories holding a visible package.
    pub repositories: Vec<String>,
    pub packages: Vec<PackageRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct TypeFacet {
    #[serde(rename = "type")]
    pub kind: String,
    pub label: String,
}

/// The list page `q` asks for. The type and repository choices cover every
/// visible package; `q`, `type` and `repo` narrow the rows.
pub fn list_body(index: &Index, scope: &ReadScope, q: &ListQuery) -> ListBody {
    let matcher = q.q.as_deref().and_then(wildcard);
    let kind = q.kind.as_deref().filter(|s| !s.is_empty());
    let repo = q.repo.as_deref().filter(|s| !s.is_empty());
    let mut types = BTreeSet::new();
    let mut repositories = BTreeSet::new();
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let offset = q.offset.unwrap_or(0);
    let mut rows = Vec::with_capacity(limit);
    let mut all = 0;
    let mut total = 0;
    for pkg in &index.pkgs {
        let mut allowed = false;
        let mut matches_repo = repo.is_none();
        for id in &pkg.sources {
            let Some((_, grant)) = scope.repos.get(id) else {
                continue;
            };
            if !matches!(grant, RepoScope::Whole)
                && !pkg
                    .versions
                    .values()
                    .flatten()
                    .any(|f| f.repo == *id && admits(scope, &index.repos, f))
            {
                continue;
            }
            let key = &index.repos[id].key;
            allowed = true;
            matches_repo |= repo == Some(key.as_str());
            repositories.insert(key.as_str());
        }
        if !allowed {
            continue;
        }
        all += 1;
        types.insert((pkg.label.as_str(), pkg.kind.as_str()));
        if !matches_repo
            || kind.is_some_and(|k| k != pkg.kind)
            || matcher.as_ref().is_some_and(|m| !m.is_match(&pkg.name))
        {
            continue;
        }
        if total >= offset && rows.len() < limit {
            rows.push(row(index, pkg, &visible(index, scope, pkg)));
        }
        total += 1;
    }
    let offset = offset.min(total);
    ListBody {
        all,
        total,
        offset,
        limit,
        types: types
            .into_iter()
            .map(|(label, kind)| TypeFacet {
                label: label.into(),
                kind: kind.into(),
            })
            .collect(),
        repositories: repositories.into_iter().map(String::from).collect(),
        packages: rows,
    }
}

/// One file of a version, as the version page shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    pub repo: String,
    pub path: String,
    pub name: String,
    pub size: i64,
    pub modified: DateTime<Utc>,
    pub props: Props,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionView {
    pub version: String,
    pub repos: Vec<String>,
    pub size: i64,
    pub modified: Option<DateTime<Utc>>,
    pub skill: bool,
    pub files: Vec<FileView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageView {
    #[serde(rename = "type")]
    pub kind: String,
    pub type_label: String,
    pub name: String,
    pub latest: String,
    pub repos: Vec<String>,
    pub modified: Option<DateTime<Utc>>,
    pub skill: bool,
    /// Newest first.
    pub versions: Vec<VersionView>,
}

/// The package `kind`/`name` with every version the caller sees, newest
/// first, and the files of each (properties still empty). The file refs
/// come along, in the same order, for the property lookup.
pub fn package_view<'a>(
    index: &'a Index,
    scope: &ReadScope,
    kind: &str,
    name: &str,
) -> Option<(PackageView, Vec<&'a FileRef>)> {
    let pkg = &index.pkgs[index
        .pkgs
        .binary_search_by(|p| p.compare_key(name, kind))
        .ok()?];
    let mut versions = visible(index, scope, pkg);
    if versions.is_empty() {
        return None;
    }
    versions.sort_by(|(a, _), (b, _)| compare_versions(b, a));
    let r = row(index, pkg, &versions);
    let mut refs = Vec::new();
    let views = versions
        .into_iter()
        .map(|(v, mut files)| {
            files.sort_by(|a, b| a.path.cmp(&b.path));
            refs.extend(files.iter().copied());
            VersionView {
                version: v.to_string(),
                repos: repo_keys(index, files.iter().copied()),
                size: files.iter().map(|f| f.size).sum(),
                modified: files.iter().map(|f| f.modified).max(),
                skill: files.iter().any(|f| is_skill(&f.path)),
                files: files
                    .iter()
                    .map(|f| FileView {
                        repo: index
                            .repos
                            .get(&f.repo)
                            .map(|r| r.key.clone())
                            .unwrap_or_default(),
                        path: f.path.clone(),
                        name: f.path.rsplit('/').next().unwrap_or_default().to_string(),
                        size: f.size,
                        modified: f.modified,
                        props: Props::new(),
                    })
                    .collect(),
            }
        })
        .collect();
    Some((
        PackageView {
            kind: r.kind,
            type_label: r.type_label,
            name: r.name,
            latest: r.latest,
            repos: r.repos,
            modified: r.modified,
            skill: r.skill,
            versions: views,
        },
        refs,
    ))
}

// --------------------------------------------------------------- loading --

/// Every repository but the virtual ones, with its package type.
async fn load_repos(state: &SharedState) -> ApiResult<HashMap<Uuid, RepoInfo>> {
    let rows: Vec<(Uuid, String, String, String)> =
        arsenal_store::query_as("SELECT id, key, format::text, repo_type::text FROM repositories")
            .fetch_all(&state.db)
            .await
            .map_err(db_err)?;
    let compat: HashMap<Uuid, (String, String)> =
        arsenal_store::query_as::<_, (Uuid, String, String)>(
            "SELECT repository_id, rclass, package_type FROM compat_repo_config",
        )
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|(id, rclass, pt)| (id, (rclass, pt)))
        .collect();
    Ok(rows
        .into_iter()
        .filter_map(|(id, key, format, repo_type)| {
            let (rclass, stored) = compat
                .get(&id)
                .cloned()
                .unwrap_or((repo_type, String::new()));
            if rclass.eq_ignore_ascii_case("virtual") {
                return None;
            }
            let pt = PackageType::parse(&stored)
                .or_else(|| super::super::system_repos::package_type(&stored))
                .or_else(|| {
                    crate::services::repository_service::parse_format_str(&format)
                        .map(|f| PackageType::of(&f))
                });
            let label = pt.map_or_else(|| format.clone(), |p| p.display.to_string());
            Some((
                id,
                RepoInfo {
                    key,
                    kind: label.to_lowercase(),
                    label,
                    container: oci_storage::is_container_format(&format),
                },
            ))
        })
        .collect())
}

/// One finished index.
pub struct Built {
    index: Index,
    at: DateTime<Utc>,
    started: Instant,
    elapsed: Duration,
    rows: usize,
}

async fn load(
    state: &SharedState,
    scope: Option<&ReadScope>,
    target: Option<&PackageQuery>,
) -> ApiResult<Built> {
    let started = Instant::now();
    let at = Utc::now();
    let mut repos = load_repos(state).await?;
    if let Some(scope) = scope {
        repos.retain(|id, _| scope.repos.contains_key(id));
    }
    if let Some(q) = target {
        repos.retain(|_, info| !info.container && info.kind == q.kind);
    }
    let snapshot = state.db.package_catalog().await.map_err(db_err)?;
    let name = target.map(|q| q.name.clone());
    let (index, rows) = tokio::task::spawn_blocking(move || {
        use arsenal_store::PackageRecord;
        let (images, files) = repos.keys().copied().partition(|id| repos[id].container);
        let mut builder = Builder::new(repos);
        let mut rows = 0;
        snapshot.visit(
            &files,
            &images,
            &coordinate_keys().into_iter().collect(),
            |repo, item| {
                rows += 1;
                match item {
                    PackageRecord::File {
                        path,
                        size,
                        modified,
                        properties,
                    } => {
                        let path = path.trim_matches('/');
                        if let Some(c) =
                            coordinates_of(&builder.repos[&repo].kind, path, &properties)
                                .filter(|c| name.as_ref().is_none_or(|n| n == &c.name))
                        {
                            builder.add(
                                c,
                                FileRef {
                                    repo,
                                    path: path.into(),
                                    size,
                                    modified,
                                    manifest: None,
                                },
                            );
                        }
                    }
                    PackageRecord::Tag {
                        name,
                        tag,
                        digest,
                        content_type,
                        updated,
                    } => {
                        builder.add_tag(
                            repo,
                            &oci_storage::TagRow {
                                name,
                                tag,
                                digest,
                                content_type,
                                updated,
                            },
                            0,
                        );
                    }
                }
            },
        )?;
        Ok::<_, arsenal_store::Error>((builder.finish(), rows))
    })
    .await
    .map_err(|_| {
        ArtifactoryError::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Package catalog worker stopped",
        )
    })?
    .map_err(db_err)?;
    Ok(Built {
        index,
        at,
        started,
        elapsed: started.elapsed(),
        rows,
    })
}

async fn load_image(state: &SharedState, scope: &ReadScope, q: &PackageQuery) -> ApiResult<Built> {
    let started = Instant::now();
    let at = Utc::now();
    let mut repos = load_repos(state).await?;
    repos.retain(|id, info| {
        info.container
            && info.kind == q.kind
            && scope
                .repos
                .get(id)
                .is_some_and(|(_, grant)| matches!(grant, RepoScope::Whole))
    });
    let mut builder = Builder::new(repos);
    let mut rows = 0;
    if !builder.repos.is_empty() {
        let repo_ids: Vec<Uuid> = builder.repos.keys().copied().collect();
        type Tag = (Uuid, String, String, String, DateTime<Utc>, i64);
        let tags: Vec<Tag> = arsenal_store::query_as(
            "SELECT t.repository_id, t.tag, t.manifest_digest, t.manifest_content_type, \
                    t.updated_at, COALESCE(m.size_bytes, 0) \
             FROM oci_tags t LEFT JOIN oci_manifests m \
                 ON m.repository_id = t.repository_id AND m.digest = t.manifest_digest \
             WHERE t.name = $1 AND t.repository_id = ANY($2)",
        )
        .bind(&q.name)
        .bind(&repo_ids)
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?;
        rows = tags.len();
        for (repo, tag, digest, content_type, updated, size) in tags {
            let row = oci_storage::TagRow {
                name: q.name.clone(),
                tag,
                digest,
                content_type,
                updated,
            };
            builder.add_tag(repo, &row, size);
        }
    }
    Ok(Built {
        index: builder.finish(),
        at,
        started,
        elapsed: started.elapsed(),
        rows,
    })
}

static BUILT: LazyLock<RwLock<Option<Arc<Built>>>> = LazyLock::new(|| RwLock::new(None));
/// Held while an index is built, so concurrent callers share one build.
static BUILDING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

fn cached() -> Option<Arc<Built>> {
    BUILT.read().ok()?.clone()
}

/// Build an index unless one started after `asked` already exists.
async fn rebuild(state: &SharedState, asked: Instant) -> ApiResult<Arc<Built>> {
    let _building = BUILDING.lock().await;
    if let Some(b) = cached().filter(|b| b.started >= asked) {
        return Ok(b);
    }
    let built = Arc::new(load(state, None, None).await?);
    tracing::info!(
        rows = built.rows,
        packages = built.index.pkgs.len(),
        elapsed_ms = built.elapsed.as_millis() as u64,
        "package index rebuilt"
    );
    if let Ok(mut slot) = BUILT.write() {
        *slot = Some(built.clone());
    }
    Ok(built)
}

/// The index to answer with, and whether a rebuild is running.
async fn current(state: &SharedState, refresh: bool) -> ApiResult<(Arc<Built>, bool)> {
    let now = Instant::now();
    match cached() {
        Some(b) if !refresh && b.started.elapsed() < FRESH => Ok((b, false)),
        Some(b) if !refresh => {
            let state = state.clone();
            tokio::spawn(async move {
                if let Err(e) = rebuild(&state, now).await {
                    tracing::warn!("package index rebuild failed: {e:?}");
                }
            });
            Ok((b, true))
        }
        _ => Ok((rebuild(state, now).await?, false)),
    }
}

/// The repositories (and paths) the caller reads, within `repos` when given:
/// the rule AQL applies to an `items.find` naming those repositories.
async fn caller_scope(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &crate::api::middleware::auth::AuthExtension,
    headers: &HeaderMap,
    repos: Option<&str>,
) -> ApiResult<ReadScope> {
    let only: Option<BTreeSet<String>> = repos.map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(String::from)
            .collect()
    });
    let wanted = |key: &str| !key.starts_with('~') && only.as_ref().is_none_or(|o| o.contains(key));
    let (readable, _) =
        crate::compat::auth::readable_repos_counted(state, Some(user), REPO_CAP).await?;
    let whole: Vec<(Uuid, String)> = readable
        .into_iter()
        .filter(|r| wanted(&r.key))
        .map(|r| (r.id, r.key))
        .collect();
    let groups_only = match presented_secret(headers) {
        Some(secret) => narrowed_groups(&state.db, &auth.auth_service, &secret).await,
        None => None,
    };
    Ok(super::super::items::read_scope(state, Some(user), whole, groups_only, wanted).await)
}

fn header(built: &Built, refreshing: bool) -> serde_json::Map<String, Value> {
    let Value::Object(m) = json!({
        "computedAt": built.at,
        "ageSeconds": built.started.elapsed().as_secs(),
        "refreshing": refreshing,
        "elapsedMs": built.elapsed.as_millis() as u64,
    }) else {
        unreachable!()
    };
    m
}

async fn list(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let scope = caller_scope(&state, &auth, &user, &headers, q.repos.as_deref()).await?;
    // A project-scoped cold read must not populate the shared all-project cache.
    let refresh = q.refresh && user.is_admin;
    let (built, refreshing) =
        if q.repos.is_some() && !refresh && cached().is_none_or(|b| b.started.elapsed() >= FRESH) {
            (Arc::new(load(&state, Some(&scope), None).await?), false)
        } else {
            current(&state, refresh).await?
        };
    let mut out = header(&built, refreshing);
    if let Value::Object(body) = json!(list_body(&built.index, &scope, &q)) {
        out.extend(body);
    }
    Ok(Json(Value::Object(out)))
}

#[derive(Deserialize)]
struct RecentQuery {
    repos: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecentRelease<'a> {
    #[serde(skip)]
    repo_id: Uuid,
    #[serde(rename = "type")]
    kind: &'a str,
    type_label: &'a str,
    name: String,
    version: String,
    repo: &'a str,
    modified: DateTime<Utc>,
}

// Cosign attachments are tags in the registry, but aren't runnable image releases.
fn is_attachment(tag: &str) -> bool {
    let Some((hash, suffix)) = tag.strip_prefix("sha256-").and_then(|s| s.split_once('.')) else {
        return false;
    };
    matches!(suffix, "att" | "sig" | "sbom")
        && hash.len() == 64
        && hash.bytes().all(|c| c.is_ascii_hexdigit())
}

/// Keep at most one visible release per (type, name). Input is newest first,
/// but equal timestamps can arrive in any order across repositories.
fn consider<'a>(
    rows: &mut Vec<RecentRelease<'a>>,
    repo_id: Uuid,
    info: &'a RepoInfo,
    coords: Coordinates,
    modified: DateTime<Utc>,
    limit: usize,
) {
    if let Some(i) = rows
        .iter()
        .position(|r| r.kind == info.kind && r.name == coords.name)
    {
        let old = &rows[i];
        if (modified, &coords.version, repo_id) <= (old.modified, &old.version, old.repo_id) {
            return;
        }
        rows.remove(i);
    }
    let pos = rows.partition_point(|r| {
        r.modified > modified
            || (r.modified == modified
                && natural_cmp(&r.name, &coords.name)
                    .then_with(|| r.name.cmp(&coords.name))
                    .then_with(|| r.kind.cmp(&info.kind))
                    == Ordering::Less)
    });
    if pos < limit {
        rows.insert(
            pos,
            RecentRelease {
                kind: &info.kind,
                type_label: &info.label,
                name: coords.name,
                version: coords.version,
                repo_id,
                repo: &info.key,
                modified,
            },
        );
        rows.truncate(limit);
    }
}

fn publication_coordinates(
    info: &RepoInfo,
    grant: &RepoScope,
    item: arsenal_store::Publication,
) -> Option<Coordinates> {
    use arsenal_store::Publication;
    match item {
        Publication::Image { name, tag }
            if info.container
                && matches!(grant, RepoScope::Whole)
                && !tag.starts_with("sha256:")
                && !is_attachment(&tag) =>
        {
            coords(name, tag)
        }
        Publication::File { path, props } if !info.container && grant.admits(&path) => {
            coordinates_of(&info.kind, &path, &props)
        }
        _ => None,
    }
}

async fn recent(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    headers: HeaderMap,
    Query(q): Query<RecentQuery>,
) -> ApiResult<Json<Value>> {
    let scope = caller_scope(&state, &auth, &user, &headers, q.repos.as_deref()).await?;
    let limit = q.limit.unwrap_or(5).clamp(1, 25);
    let repos = load_repos(&state).await?;
    let mut files = Vec::new();
    let mut containers = Vec::new();
    for (&id, (_, grant)) in &scope.repos {
        if let Some(repo) = repos.get(&id) {
            if !repo.container {
                files.push(id);
            } else if matches!(grant, RepoScope::Whole) {
                containers.push(id);
            }
        }
    }
    let mut packages = Vec::new();
    let mut images = Vec::new();
    let start = Instant::now();
    state
        .db
        .visit_publications(&files, &containers, |id, time, item| {
            let info = &repos[&id];
            let rows = if info.container {
                &mut images
            } else {
                &mut packages
            };
            if let Some(coords) = publication_coordinates(info, &scope.repos[&id].1, item) {
                consider(rows, id, info, coords, time, limit);
            }
            rows.len() == limit
        })
        .await
        .map_err(db_err)?;
    Ok(Json(json!({
        "computedAt": Utc::now(), "ageSeconds": 0, "refreshing": false,
        "elapsedMs": start.elapsed().as_millis() as u64, "packages": packages, "images": images
    })))
}

#[derive(Debug, Deserialize)]
pub struct PackageQuery {
    pub version: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub repos: Option<String>,
}

/// The stored properties of `files`, plus a container tag's derived
/// `docker.*` ones, in the order of `files`.
async fn file_props(state: &SharedState, files: &[&FileRef]) -> ApiResult<Vec<Props>> {
    let mut by_repo: HashMap<Uuid, Vec<String>> = HashMap::new();
    for f in files {
        let paths = by_repo.entry(f.repo).or_default();
        paths.push(f.path.clone());
        paths.push(format!("/{}", f.path));
    }
    let mut stored: HashMap<(Uuid, String), Props> = HashMap::new();
    for (repo, paths) in by_repo {
        let rows: Vec<(String, String, String)> = arsenal_store::query_as(
            "SELECT path, key, value FROM compat_properties \
             WHERE repository_id = $1 AND path = ANY($2) ORDER BY path, key, value",
        )
        .bind(repo)
        .bind(&paths)
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?;
        for (path, key, value) in rows {
            stored
                .entry((repo, path.trim_matches('/').to_string()))
                .or_default()
                .entry(key)
                .or_default()
                .push(value);
        }
    }
    Ok(files
        .iter()
        .map(|f| {
            let mut props = stored.remove(&(f.repo, f.path.clone())).unwrap_or_default();
            if let Some((digest, content_type)) = &f.manifest {
                let mut segs = f.path.rsplitn(3, '/');
                let (_, tag, name) = (segs.next(), segs.next(), segs.next());
                let row = oci_storage::TagRow {
                    name: name.unwrap_or_default().to_string(),
                    tag: tag.unwrap_or_default().to_string(),
                    digest: digest.clone(),
                    content_type: content_type.clone(),
                    updated: f.modified,
                };
                for (k, v) in oci_storage::docker_properties(&row, None, None) {
                    props.entry(k).or_insert(v);
                }
            }
            props
        })
        .collect())
}

async fn package(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    headers: HeaderMap,
    Query(q): Query<PackageQuery>,
) -> ApiResult<Json<Value>> {
    let scope = caller_scope(&state, &auth, &user, &headers, q.repos.as_deref()).await?;
    let (built, refreshing) = if oci_storage::is_container_format(&q.kind)
        || PackageType::parse(&q.kind)
            .is_some_and(|p| oci_storage::is_container_format(p.format.as_key()))
    {
        (Arc::new(load_image(&state, &scope, &q).await?), false)
    } else {
        // Recent and package links identify the exact version. A cached miss
        // must not become a 404 while a background refresh is still pending.
        let hit = cached().filter(|b| {
            b.index
                .pkgs
                .binary_search_by(|p| p.compare_key(&q.name, &q.kind))
                .ok()
                .is_some_and(|at| {
                    b.index.pkgs[at].versions.iter().any(|(version, files)| {
                        q.version.as_ref().is_none_or(|v| v == version)
                            && files
                                .iter()
                                .any(|file| admits(&scope, &b.index.repos, file))
                    })
                })
        });
        if let Some(index) = hit.filter(|b| b.started.elapsed() < FRESH) {
            (index, false)
        } else {
            (Arc::new(load(&state, Some(&scope), Some(&q)).await?), false)
        }
    };
    let Some((mut view, refs)) = package_view(&built.index, &scope, &q.kind, &q.name) else {
        return Err(ArtifactoryError::not_found(format!(
            "No package {} of type {}",
            q.name, q.kind
        )));
    };
    let mut props = file_props(&state, &refs).await?.into_iter();
    for f in view.versions.iter_mut().flat_map(|v| v.files.iter_mut()) {
        f.props = props.next().unwrap_or_default();
    }
    let mut out = header(&built, refreshing);
    out.insert("package".into(), json!(view));
    Ok(Json(Value::Object(out)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn c(name: &str, version: &str) -> Option<Coordinates> {
        coords(name, version)
    }

    fn props(pairs: &[(&str, &str)]) -> Props {
        let mut p = Props::new();
        for (k, v) in pairs {
            p.entry(k.to_string()).or_default().push(v.to_string());
        }
        p
    }

    #[test]
    fn coordinates_follow_the_web_rules() {
        let none = Props::new();
        let at = |kind: &str, path: &str| coordinates_of(kind, path, &none);
        assert_eq!(
            at("maven", "org/acme/demo/1.2.0/demo-1.2.0.jar"),
            c("org.acme:demo", "1.2.0")
        );
        assert_eq!(at("maven", "org/acme/demo/maven-metadata.xml"), None);
        assert_eq!(at("maven", "org/acme/demo/1.2.0/demo-1.2.0.jar.sha1"), None);
        assert_eq!(at("maven", "com/example-1.0.jar"), None);
        assert_eq!(
            at("npm", "lodash/lodash-4.17.21.tgz"),
            c("lodash", "4.17.21")
        );
        assert_eq!(
            at("npm", "@scope/pkg/-/pkg-1.0.0-beta.1.tgz"),
            c("@scope/pkg", "1.0.0-beta.1")
        );
        assert_eq!(at("npm", "lodash-4.17.21.tgz"), c("lodash", "4.17.21"));
        assert_eq!(at("npm", "x/-/other-1.tgz"), None);
        assert_eq!(
            coordinates_of(
                "npm",
                "x/-/x-1.tgz",
                &props(&[("npm.name", "real"), ("npm.version", "2.0.0")])
            ),
            c("real", "2.0.0")
        );
        assert_eq!(
            at("pypi", "requests/2.32.0/requests-2.32.0.tar.gz"),
            c("requests", "2.32.0")
        );
        assert_eq!(
            at("pypi", "simple/x/requests-2.32.0-py3-none-any.whl"),
            c("requests", "2.32.0")
        );
        assert_eq!(
            coordinates_of(
                "pypi",
                "x/y.whl",
                &props(&[("pypi.name", "n"), ("pypi.version", "1")])
            ),
            c("n", "1")
        );
        assert_eq!(at("pypi", "misc/notes.txt"), None);
        assert_eq!(at("helm", "demo-0.3.0.tgz"), c("demo", "0.3.0"));
        assert_eq!(
            coordinates_of(
                "helm",
                "x.tgz",
                &props(&[
                    ("chart.name", " "),
                    ("helm.name", "h"),
                    ("helm.version", "9")
                ])
            ),
            c("h", "9")
        );
        assert_eq!(at("helm", "index.yaml"), None);
        assert_eq!(at("debian", "pool/hello_1.0_amd64.deb"), c("hello", "1.0"));
        assert_eq!(
            at("cran", "src/contrib/mypkg_1.0.tar.gz"),
            c("mypkg", "1.0")
        );
        assert_eq!(at("cran", "src/contrib/mypkg.tar.gz"), None);
        assert_eq!(
            at("conda", "noarch/my-tool-1.0-py_0.tar.bz2"),
            c("my-tool", "1.0")
        );
        assert_eq!(at("conda", "noarch/repodata.json"), None);
        assert_eq!(
            at("generic", "pdf-tools/1.0.0/SKILL.md"),
            c("pdf-tools", "1.0.0")
        );
        assert_eq!(at("generic", "tool-2.1.zip"), c("tool", "2.1"));
        assert_eq!(at("generic", "release.zip"), None);
        assert_eq!(at("generic", ""), None);
        assert_eq!(
            coordinate_keys()
                .iter()
                .filter(|k| k.starts_with("rpm.metadata."))
                .count(),
            3
        );
    }

    #[test]
    fn versions_sort_numerically_with_pre_releases_first() {
        let mut v = vec!["1.9", "1.10", "1.0-rc1", "1.0", "0.9.0", "2"];
        v.sort_by(|a, b| compare_versions(a, b));
        assert_eq!(v, ["0.9.0", "1.0-rc1", "1.0", "1.9", "1.10", "2"]);
        assert_eq!(compare_versions("1.0", "1.0"), Ordering::Equal);
        assert_eq!(compare_versions("1.0.1", "1.0"), Ordering::Greater);
        assert_eq!(compare_versions("1.0-rc1", "1.0-rc2"), Ordering::Less);
        assert_eq!(compare_versions("1.0-rc1", "1.0"), Ordering::Less);
        assert_eq!(natural_cmp("App", "app"), Ordering::Greater);
        assert_eq!(natural_cmp("a2", "a10"), Ordering::Less);
        assert_eq!(natural_cmp("b", "a10"), Ordering::Greater);
        assert_eq!(natural_cmp("é1", "é2"), Ordering::Less);
    }

    #[test]
    fn wildcards_match_anywhere_ignoring_case() {
        let m = wildcard("Re*sts").unwrap();
        assert!(m.is_match("python-requests"));
        assert!(!m.is_match("reqs"));
        let q = wildcard("a?c").unwrap();
        assert!(q.is_match("xabcx") && !q.is_match("ac"));
        assert!(
            wildcard("a.b").unwrap().is_match("a.b") && !wildcard("a.b").unwrap().is_match("axb")
        );
        assert!(wildcard("  ").is_none());
    }

    const LIBS: Uuid = Uuid::from_u128(1);
    const DOCKER: Uuid = Uuid::from_u128(2);
    const SCOPED: Uuid = Uuid::from_u128(3);

    fn at(s: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(s, 0).unwrap()
    }

    fn info(key: &str, label: &str, container: bool) -> RepoInfo {
        RepoInfo {
            key: key.into(),
            kind: label.to_lowercase(),
            label: label.into(),
            container,
        }
    }

    fn tag(name: &str, tag: &str, t: i64) -> oci_storage::TagRow {
        oci_storage::TagRow {
            name: name.into(),
            tag: tag.into(),
            digest: format!("sha256:{tag}"),
            content_type: "application/vnd.oci.image.manifest.v1+json".into(),
            updated: at(t),
        }
    }

    fn sample() -> Index {
        let mut b = Builder::new(HashMap::from([
            (LIBS, info("libs", "Generic", false)),
            (DOCKER, info("docker", "Docker", true)),
            (SCOPED, info("team", "Generic", false)),
        ]));
        let none = Props::new();
        b.add_file(LIBS, "/tool/1.0/tool.zip", 10, at(1), &none);
        b.add_file(LIBS, "tool/1.10/tool.zip", 20, at(3), &none);
        b.add_file(LIBS, "tool/1.10/SKILL.md", 1, at(2), &none);
        b.add_file(LIBS, "loose.txt", 1, at(1), &none);
        b.add_file(SCOPED, "tool/2.0/tool.zip", 5, at(9), &none);
        b.add_file(SCOPED, "secret/1/x.zip", 5, at(9), &none);
        b.add_file(DOCKER, "v2/app/manifests/1", 5, at(9), &none); // container rows come from tags
        b.add_file(Uuid::from_u128(9), "orphan/1/x", 1, at(1), &none);
        b.add_tag(DOCKER, &tag("lvmit/app", "1.0", 4), 700);
        b.add_tag(DOCKER, &tag("lvmit/app", "sha256:abc", 5), 1);
        b.add_tag(LIBS, &tag("not/a", "container", 5), 1);
        b.finish()
    }

    fn scope(entries: &[(Uuid, &str, RepoScope)]) -> ReadScope {
        ReadScope {
            repos: entries
                .iter()
                .map(|(id, key, s)| (*id, (key.to_string(), s.clone())))
                .collect(),
        }
    }

    fn everyone() -> ReadScope {
        scope(&[
            (LIBS, "libs", RepoScope::Whole),
            (DOCKER, "docker", RepoScope::Whole),
            (SCOPED, "team", RepoScope::Whole),
        ])
    }

    #[tokio::test]
    async fn recent_file_opens_before_the_package_index_refreshes() {
        use crate::api::handlers::test_db_helpers as tdh;
        use crate::compat::auth::CompatPrincipal;
        use axum::{
            body::{to_bytes, Body, Bytes},
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;
        for (kind, path) in [
            ("npm", "demo/-/demo-1.0.0.tgz"),
            ("pypi", "demo/1.0.0/demo-1.0.0.tar.gz"),
            ("generic", "demo/1.0.0/file.txt"),
        ] {
            let Some(fx) = tdh::Fixture::setup("local", kind).await else {
                return;
            };
            let app = routes(CompatAuthState::new(&fx.state))
                .layer(Extension(CompatPrincipal::User(tdh::make_auth(
                    fx.user_id,
                    &fx.username,
                ))))
                .with_state(fx.state.clone());
            let get = |path: String| {
                app.clone()
                    .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            };
            let base = "/artifactory/api/v1/packages/index";
            assert_eq!(
                get(format!("{base}?repos={}", fx.repo_key))
                    .await
                    .unwrap()
                    .status(),
                StatusCode::OK
            );
            tdh::seed_artifact(
                &fx.state,
                &fx.pool,
                &fx.repo_info("local", None),
                path,
                path,
                "demo",
                "1.0.0",
                "application/octet-stream",
                Bytes::from_static(b"content"),
                fx.user_id,
            )
            .await;
            let detail = format!("{base}/package?type={kind}&name=demo&version=1.0.0");
            let result = get(format!("{detail}&repos={}", fx.repo_key))
                .await
                .unwrap();
            assert_eq!(result.status(), StatusCode::OK, "{kind}");
            let json: Value =
                serde_json::from_slice(&to_bytes(result.into_body(), 65536).await.unwrap())
                    .unwrap();
            assert_eq!(json["package"]["versions"][0]["version"], "1.0.0");
            assert_eq!(
                get(format!("{detail}&repos=unrelated"))
                    .await
                    .unwrap()
                    .status(),
                StatusCode::NOT_FOUND
            );
            fx.teardown().await;
        }
    }

    #[tokio::test]
    async fn recent_container_tag_opens_before_the_package_index_refreshes() {
        use crate::api::handlers::test_db_helpers as tdh;
        use crate::compat::auth::CompatPrincipal;
        use axum::{
            body::{to_bytes, Body},
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;

        let Some(fx) = tdh::Fixture::setup("remote", "docker").await else {
            return;
        };
        let principal = CompatPrincipal::User(tdh::make_auth(fx.user_id, &fx.username));
        let app = routes(CompatAuthState::new(&fx.state))
            .layer(Extension(principal))
            .with_state(fx.state.clone());
        let get = |path: String| {
            app.clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        };
        let body = |response: axum::response::Response| async move {
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        let base = "/artifactory/api/v1/packages/index";
        let repo = &fx.repo_key;
        let catalog = get(format!("{base}?repos={repo}")).await.unwrap();
        assert_eq!(catalog.status(), StatusCode::OK);

        arsenal_store::query(
            "INSERT INTO oci_tags (repository_id, name, tag, manifest_digest, manifest_content_type) \
             VALUES ($1, 'library/golang', 'latest', $2, 'application/vnd.oci.image.index.v1+json')",
        )
        .bind(fx.repo_id)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .execute(&fx.pool)
        .await
        .unwrap();

        let recent = get(format!("{base}/recent?repos={repo}")).await.unwrap();
        let recent = body(recent).await;
        assert_eq!(recent["images"][0]["name"], "library/golang");
        assert_eq!(recent["images"][0]["version"], "latest");

        let detail = format!("{base}/package?type=docker&name=library%2Fgolang");
        let detail_in_repo = get(format!("{detail}&repos={repo}")).await.unwrap();
        let detail_in_repo = body(detail_in_repo).await;
        assert_eq!(
            detail_in_repo["package"]["versions"][0]["version"],
            "latest"
        );
        assert_eq!(
            detail_in_repo["package"]["versions"][0]["repos"][0],
            repo.as_str()
        );

        let outside_scope = get(format!("{detail}&repos=unrelated")).await.unwrap();
        assert_eq!(outside_scope.status(), StatusCode::NOT_FOUND);
        fx.teardown().await;
    }

    fn recent_releases<'a>(
        index: &'a Index,
        scope: &ReadScope,
        limit: usize,
    ) -> (Vec<RecentRelease<'a>>, Vec<RecentRelease<'a>>) {
        let (mut packages, mut images) = (Vec::new(), Vec::new());
        for pkg in &index.pkgs {
            for (version, files) in &pkg.versions {
                for file in files {
                    let Some((_, grant)) = scope.repos.get(&file.repo) else {
                        continue;
                    };
                    let info = &index.repos[&file.repo];
                    let item = if info.container {
                        arsenal_store::Publication::Image {
                            name: pkg.name.clone(),
                            tag: version.clone(),
                        }
                    } else {
                        arsenal_store::Publication::File {
                            path: file.path.clone(),
                            props: Props::new(),
                        }
                    };
                    if let Some(coords) = publication_coordinates(info, grant, item) {
                        let rows = if info.container {
                            &mut images
                        } else {
                            &mut packages
                        };
                        consider(rows, file.repo, info, coords, file.modified, limit);
                    }
                }
            }
        }
        (packages, images)
    }

    #[test]
    fn recent_uses_the_newest_visible_publication_in_each_category() {
        let mut b = Builder::new(HashMap::from([
            (LIBS, info("libs", "Generic", false)),
            (SCOPED, info("hidden", "Generic", false)),
            (DOCKER, info("docker", "Docker", true)),
        ]));
        let none = Props::new();
        b.add_file(LIBS, "alpha/1/a.zip", 10, at(2), &none);
        b.add_file(LIBS, "tool/9/tool.zip", 10, at(3), &none);
        b.add_file(LIBS, "tool/2/tool.zip", 10, at(5), &none);
        b.add_file(LIBS, "tool/2/README", 10, at(4), &none);
        b.add_file(SCOPED, "tool/10/secret", 10, at(7), &none);
        b.add_tag(DOCKER, &tag("team/api", "latest", 6), 700);
        b.add_tag(DOCKER, &tag("team/api", "build-1", 8), 700);
        for suffix in ["att", "sig", "sbom"] {
            let attachment = format!("sha256-{}.{suffix}", "a".repeat(64));
            b.add_tag(DOCKER, &tag("team/api", &attachment, 10), 80);
        }
        b.add_tag(DOCKER, &tag("other", "sha256:abc", 11), 1);
        let index = b.finish();
        let read = scope(&[
            (LIBS, "libs", RepoScope::Whole),
            (DOCKER, "docker", RepoScope::Whole),
        ]);
        let (packages, images) = recent_releases(&index, &read, 1);
        assert_eq!(packages.len(), 1);
        assert_eq!(images.len(), 1);
        assert_eq!(
            json!(packages[0]),
            json!({
                "type":"generic","typeLabel":"Generic","name":"tool","version":"2",
                "repo":"libs","modified":at(5)
            })
        );
        assert_eq!(images[0].name, "team/api");
        assert_eq!(images[0].version, "build-1");
        let (packages, images) = recent_releases(&index, &read, 5);
        assert_eq!(
            packages.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["tool", "alpha"]
        );
        assert_eq!(images.len(), 1);
        let (packages, images) = recent_releases(&index, &scope(&[]), 5);
        assert!(packages.is_empty() && images.is_empty());
    }

    #[test]
    fn the_index_groups_files_and_tags_into_packages() {
        let index = sample();
        let names: Vec<(&str, &str)> = index
            .pkgs
            .iter()
            .map(|p| (p.kind.as_str(), p.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("docker", "lvmit/app"),
                ("generic", "secret"),
                ("generic", "tool")
            ]
        );
        let app = &index.pkgs[0];
        assert_eq!(
            app.versions.keys().collect::<Vec<_>>(),
            ["1.0"],
            "a digest reference is no version"
        );
        let m = &app.versions["1.0"][0];
        assert_eq!(m.path, "lvmit/app/1.0/manifest.json");
        assert_eq!(m.size, 700);

        let body = list_body(&index, &everyone(), &ListQuery::default());
        assert_eq!(body.total, 3);
        assert_eq!(
            body.types,
            [
                TypeFacet {
                    kind: "docker".into(),
                    label: "Docker".into()
                },
                TypeFacet {
                    kind: "generic".into(),
                    label: "Generic".into()
                }
            ]
        );
        assert_eq!(body.repositories, ["docker", "libs", "team"]);
        let tool = &body.packages[2];
        assert_eq!(
            (
                tool.latest.as_str(),
                tool.version_count,
                tool.repos.clone(),
                tool.modified,
                tool.skill
            ),
            (
                "2.0",
                3,
                vec!["libs".to_string(), "team".to_string()],
                Some(at(9)),
                true
            )
        );
        let json = serde_json::to_value(&body.packages[0]).unwrap();
        assert_eq!(json["type"], "docker");
        assert_eq!(json["typeLabel"], "Docker");
        assert_eq!(json["versionCount"], 1);
        assert!(json.get("skill").is_none(), "false is left out");
    }

    #[test]
    fn filters_and_pages_narrow_the_rows_not_the_choices() {
        let index = sample();
        let q =
            |q: Option<&str>, kind: Option<&str>, repo: Option<&str>, offset, limit| ListQuery {
                q: q.map(String::from),
                kind: kind.map(String::from),
                repo: repo.map(String::from),
                offset,
                limit,
                ..Default::default()
            };
        let names = |b: &ListBody| {
            b.packages
                .iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>()
        };
        let all = everyone();
        let b = list_body(&index, &all, &q(Some("T*L"), None, None, None, None));
        assert_eq!(names(&b), ["tool"]);
        assert_eq!(
            (b.all, b.total),
            (3, 1),
            "all counts every visible package, total only the matches"
        );
        let json = serde_json::to_value(&b).unwrap();
        assert_eq!(
            (json["all"].as_u64(), json["total"].as_u64()),
            (Some(3), Some(1)),
            "the web reads `all` for its empty state"
        );
        assert_eq!(b.types.len(), 2, "the choices cover every visible package");
        assert_eq!(
            names(&list_body(
                &index,
                &all,
                &q(None, Some("docker"), None, None, None)
            )),
            ["lvmit/app"]
        );
        assert_eq!(
            names(&list_body(
                &index,
                &all,
                &q(None, Some(""), Some("team"), None, None)
            )),
            ["secret", "tool"]
        );
        let page = list_body(&index, &all, &q(None, None, None, Some(1), Some(1)));
        assert_eq!(
            (page.total, page.offset, page.limit, names(&page)),
            (3, 1, 1, vec!["secret".to_string()])
        );
        let past = list_body(&index, &all, &q(None, None, None, Some(99), Some(0)));
        assert_eq!((past.offset, past.limit, past.packages.len()), (3, 1, 0));
        let big = list_body(&index, &all, &q(None, None, None, None, Some(10_000)));
        assert_eq!(big.limit, MAX_LIMIT);
    }

    #[test]
    fn a_caller_sees_only_what_it_reads() {
        let index = sample();
        let only_libs = scope(&[(LIBS, "libs", RepoScope::Whole)]);
        let b = list_body(&index, &only_libs, &ListQuery::default());
        assert_eq!(b.repositories, ["libs"]);
        assert_eq!(b.packages[0].name, "tool");
        assert_eq!(
            (b.packages[0].latest.as_str(), b.packages[0].version_count),
            ("1.10", 2)
        );

        // A path-scoped grant: only its paths, and never a container repository.
        let section = crate::compat::security::permissions::Section {
            repositories: vec!["team".into()],
            include: vec!["tool/**".into()],
            exclude: vec![],
            users: [("u".to_string(), vec!["r".to_string()])]
                .into_iter()
                .collect(),
            groups: Default::default(),
        };
        let paths = scope(&[
            (SCOPED, "team", RepoScope::Paths(vec![section.clone()])),
            (DOCKER, "docker", RepoScope::Paths(vec![section])),
        ]);
        let b = list_body(&index, &paths, &ListQuery::default());
        let (recent, images) = recent_releases(&index, &paths, 5);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].name, "tool");
        assert!(images.is_empty());
        assert_eq!(
            b.packages
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["tool"]
        );
        assert_eq!(b.repositories, ["team"]);
    }

    #[test]
    fn a_package_view_lists_versions_newest_first() {
        let index = sample();
        let (view, refs) = package_view(&index, &everyone(), "generic", "tool").unwrap();
        assert_eq!(
            view.versions
                .iter()
                .map(|v| v.version.as_str())
                .collect::<Vec<_>>(),
            ["2.0", "1.10", "1.0"]
        );
        let v110 = &view.versions[1];
        assert_eq!(
            v110.files
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>(),
            ["SKILL.md", "tool.zip"]
        );
        assert_eq!(
            (v110.size, v110.skill, v110.modified),
            (21, true, Some(at(3)))
        );
        assert_eq!(refs.len(), 4);
        assert_eq!(refs[0].path, "tool/2.0/tool.zip");
        assert!(package_view(&index, &everyone(), "generic", "nope").is_none());
        let only_docker = scope(&[(DOCKER, "docker", RepoScope::Whole)]);
        assert!(package_view(&index, &only_docker, "generic", "tool").is_none());
        let (app, _) = package_view(&index, &only_docker, "docker", "lvmit/app").unwrap();
        assert_eq!(
            (app.latest.as_str(), app.versions[0].files[0].repo.as_str()),
            ("1.0", "docker")
        );
    }
}
