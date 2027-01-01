//! OneModel `storedPackages` (REQ-INTEGRATIONS-022..027): packages, their
//! versions, the repositories holding each version and the stored files,
//! read from the fork's `packages` / `package_versions` / `artifacts`.
//!
//! A OneModel package is one `(name, type)`; the fork keeps one `packages`
//! row per repository, so the rows of every repository the caller can read
//! ([`crate::compat::auth::readable_repo_ids`]) are merged into it and each
//! repository becomes a version location. Rows in repositories the caller
//! cannot read are dropped before anything is counted, so an unreadable
//! package is simply not found (REQ-INTEGRATIONS-027).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use arsenal_store::Row;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::exec::{arg_object, arg_str, arg_strs, group_by, FieldError};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::repos::model::PackageType;
use crate::models::repository::{RepositoryFormat, RepositoryVisibility};

/// Service named in the `extensions` of a stored-packages error (observed).
pub const SERVICE: &str = "jfmd";

/// Upper bound of rows a search reads before paging.
const SEARCH_CAP: i64 = 10_000;

/// Allowed keys of the package filter (`StoredPackageWhereInput`).
pub const PACKAGE_WHERE: [&str; 4] = ["name", "nameHasPrefix", "nameContains", "typeIn"];
/// Allowed keys of the version filter (`StoredPackageVersionWhereInput`).
pub const VERSION_WHERE: [&str; 4] = [
    "hasPackageWith",
    "version",
    "versionHasPrefix",
    "versionContains",
];
/// Allowed keys of the artifact filter (`StoredPackageArtifactWhereInput`).
pub const ARTIFACT_WHERE: [&str; 2] = ["sha256", "name"];

// ------------------------------------------------------------ pure model ----

/// The OneModel `type` of a fork format (`npm`, `maven`, `docker`, ...).
pub fn type_of(format: &RepositoryFormat) -> &'static str {
    PackageType::of(format).name
}

/// The fork format keys a `typeIn` list selects; unknown names select
/// nothing.
pub fn formats_of(types: &[String]) -> Vec<String> {
    types
        .iter()
        .filter_map(|t| PackageType::parse(t))
        .map(|p| p.format.as_key().to_string())
        .collect()
}

/// The `repositoryPackageType` of a type: `npm` → `NPM`.
pub fn repository_package_type(ty: &str) -> String {
    ty.to_ascii_uppercase()
}

/// The error of `getPackage` for a package that does not exist (or that the
/// caller cannot read), as observed.
pub fn missing_package(name: &str, ty: Option<&str>, rpt: Option<&str>) -> FieldError {
    FieldError::new(format!(
        "no packages found for name: {name}, type: {}, repositoryPackageType: {}",
        ty.unwrap_or("<nil>"),
        rpt.unwrap_or("<nil>")
    ))
    .service(SERVICE)
}

/// The Artifactory path of a stored file: npm tarballs move from the fork's
/// `<name>/<version>/<file>` to `<name>/-/<file>`.
pub fn artifactory_path(format: &RepositoryFormat, stored: &str) -> String {
    if crate::compat::npm::is_npm(format.as_key()) {
        crate::compat::npm::artifactory_from_stored(stored)
    } else {
        stored.to_string()
    }
}

/// Last segment of a path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A name filter: exact name, prefix or substring.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameFilter {
    pub name: Option<String>,
    pub prefix: Option<String>,
    pub contains: Option<String>,
    /// `None`: any type; `Some(formats)`: these fork format keys only.
    pub formats: Option<Vec<String>>,
}

impl NameFilter {
    /// The filter of a `StoredPackageWhereInput` object.
    pub fn of(w: &Map<String, Value>) -> Self {
        let s = |k: &str| w.get(k).and_then(Value::as_str).map(str::to_string);
        Self {
            name: s("name"),
            prefix: s("nameHasPrefix"),
            contains: s("nameContains"),
            formats: arg_strs(w, "typeIn").map(|t| formats_of(&t)),
        }
    }
}

/// A version filter of a `StoredPackageVersionWhereInput`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionFilter {
    pub version: Option<String>,
    pub prefix: Option<String>,
    pub contains: Option<String>,
}

impl VersionFilter {
    pub fn of(w: &Map<String, Value>) -> Self {
        let s = |k: &str| w.get(k).and_then(Value::as_str).map(str::to_string);
        Self {
            version: s("version"),
            prefix: s("versionHasPrefix"),
            contains: s("versionContains"),
        }
    }

    pub fn admits(&self, v: &str) -> bool {
        self.version.as_deref().is_none_or(|x| x == v)
            && self.prefix.as_deref().is_none_or(|x| v.starts_with(x))
            && self.contains.as_deref().is_none_or(|x| v.contains(x))
    }
}

/// One `packages` row in a readable repository.
#[derive(Debug, Clone)]
pub struct PkgRow {
    pub package_id: Uuid,
    pub repo_id: Uuid,
    pub repo_key: String,
    pub repo_type: String,
    pub format: RepositoryFormat,
    pub description: Option<String>,
    pub created: DateTime<Utc>,
    pub modified: DateTime<Utc>,
}

/// A OneModel package: one `(name, type)` over its readable repositories.
#[derive(Debug, Clone)]
pub struct Pkg {
    pub name: String,
    pub ty: &'static str,
    pub rows: Vec<PkgRow>,
}

impl Pkg {
    pub fn description(&self) -> Option<&str> {
        self.rows.iter().find_map(|r| r.description.as_deref())
    }

    pub fn created(&self) -> Option<DateTime<Utc>> {
        self.rows.iter().map(|r| r.created).min()
    }

    pub fn modified(&self) -> Option<DateTime<Utc>> {
        self.rows.iter().map(|r| r.modified).max()
    }
}

/// Merge readable rows `(name, row)` into packages, ordered by name, then type.
pub fn merge_packages(rows: Vec<(String, PkgRow)>) -> Vec<Arc<Pkg>> {
    let mut pkgs: Vec<Arc<Pkg>> = group_by(rows, |(n, r)| (n.clone(), type_of(&r.format)))
        .into_iter()
        .map(|((name, ty), rows)| {
            Arc::new(Pkg {
                name,
                ty,
                rows: rows.into_iter().map(|(_, r)| r).collect(),
            })
        })
        .collect();
    pkgs.sort_by(|a, b| a.name.cmp(&b.name).then(a.ty.cmp(b.ty)));
    pkgs
}

/// One `package_versions` row.
#[derive(Debug, Clone)]
pub struct VerRow {
    pub package_id: Uuid,
    pub version: String,
    pub size: i64,
    pub sha256: String,
    pub created: DateTime<Utc>,
}

/// One version of a package: its rows, one per repository holding it.
#[derive(Debug, Clone)]
pub struct Ver {
    pub pkg: Arc<Pkg>,
    pub version: String,
    pub rows: Vec<VerRow>,
}

impl Ver {
    pub fn created(&self) -> Option<DateTime<Utc>> {
        self.rows.iter().map(|r| r.created).min()
    }

    pub fn modified(&self) -> Option<DateTime<Utc>> {
        self.rows.iter().map(|r| r.created).max()
    }

    pub fn size(&self) -> i64 {
        self.rows.first().map_or(0, |r| r.size)
    }

    /// The locations (repositories) of this version, by repository key.
    pub fn locations(&self) -> Vec<Loc> {
        let mut out: Vec<Loc> = self
            .rows
            .iter()
            .filter_map(|v| {
                let row = self
                    .pkg
                    .rows
                    .iter()
                    .find(|r| r.package_id == v.package_id)?;
                Some(Loc {
                    pkg_name: self.pkg.name.clone(),
                    version: self.version.clone(),
                    repo_id: row.repo_id,
                    repo_key: row.repo_key.clone(),
                    repo_type: row.repo_type.clone(),
                    format: row.format.clone(),
                    sha256: v.sha256.clone(),
                })
            })
            .collect();
        out.sort_by(|a, b| a.repo_key.cmp(&b.repo_key));
        out
    }
}

/// The versions of `pkg` from its version rows (newest first, as given).
pub fn merge_versions(pkg: &Arc<Pkg>, rows: Vec<VerRow>) -> Vec<Ver> {
    let ids: HashSet<Uuid> = pkg.rows.iter().map(|r| r.package_id).collect();
    let mine: Vec<VerRow> = rows
        .into_iter()
        .filter(|r| ids.contains(&r.package_id))
        .collect();
    group_by(mine, |r| r.version.clone())
        .into_iter()
        .map(|(version, rows)| Ver {
            pkg: pkg.clone(),
            version,
            rows,
        })
        .collect()
}

/// The latest version: the most recently published one (ties: the higher
/// version string).
pub fn latest(versions: &[Ver]) -> Option<&Ver> {
    versions.iter().max_by(|a, b| {
        a.modified()
            .cmp(&b.modified())
            .then(a.version.cmp(&b.version))
    })
}

/// One repository holding a package version.
#[derive(Debug, Clone)]
pub struct Loc {
    pub pkg_name: String,
    pub version: String,
    pub repo_id: Uuid,
    pub repo_key: String,
    pub repo_type: String,
    pub format: RepositoryFormat,
    pub sha256: String,
}

/// One stored file.
#[derive(Debug, Clone)]
pub struct Art {
    pub path: String,
    pub sha256: String,
    pub sha1: Option<String>,
    pub md5: Option<String>,
    pub size: i64,
    pub mime: String,
}

impl Art {
    pub fn name(&self) -> &str {
        file_name(&self.path)
    }
}

// --------------------------------------------------------------- queries ----

fn db_err(e: arsenal_store::Error) -> FieldError {
    tracing::warn!(error = %e, "onemodel query failed");
    FieldError::new("internal error").service(SERVICE)
}

/// Data access for one caller.
pub struct Store {
    pub state: SharedState,
    pub user: AuthExtension,
}

impl Store {
    /// Of `(repo_id, visibility)` pairs, the ids the caller may read.
    async fn readable(
        &self,
        repos: impl IntoIterator<Item = (Uuid, RepositoryVisibility)>,
    ) -> Result<HashSet<Uuid>, FieldError> {
        let mut seen = HashSet::new();
        let candidates: Vec<_> = repos
            .into_iter()
            .filter(|(id, _)| seen.insert(*id))
            .collect();
        crate::compat::auth::readable_repo_ids(&self.state, Some(&self.user), &candidates)
            .await
            .map(|ids| ids.into_iter().collect())
            .map_err(|e| {
                tracing::warn!(error = %e, "onemodel read check failed");
                FieldError::new("internal error").service(SERVICE)
            })
    }

    /// Whether the repository `key` exists and the caller may read it.
    pub async fn repository_readable(&self, key: &str) -> Result<bool, FieldError> {
        let row: Option<(Uuid, RepositoryVisibility)> = arsenal_store::query_as(
            "SELECT id, visibility FROM repositories \
             WHERE key = $1 AND key NOT LIKE '~deleting~%'",
        )
        .bind(key)
        .fetch_optional(&self.state.db)
        .await
        .map_err(db_err)?;
        Ok(match row {
            Some(r) => !self.readable([r]).await?.is_empty(),
            None => false,
        })
    }

    /// The readable packages matching `filter`.
    pub async fn packages(&self, filter: &NameFilter) -> Result<Vec<Arc<Pkg>>, FieldError> {
        if filter.formats.as_ref().is_some_and(Vec::is_empty) {
            return Ok(Vec::new());
        }
        // The readable repositories are decided first and filtered inside the
        // query, so the row cap never drops readable packages in favour of
        // unreadable ones (review 2026-12-06, finding 19).
        let repos: Vec<(Uuid, RepositoryVisibility)> = arsenal_store::query_as(
            "SELECT id, visibility FROM repositories WHERE key NOT LIKE '~deleting~%'",
        )
        .fetch_all(&self.state.db)
        .await
        .map_err(db_err)?;
        let readable: Vec<Uuid> = self.readable(repos).await?.into_iter().collect();
        if readable.is_empty() {
            return Ok(Vec::new());
        }
        let rows = arsenal_store::query(
            "SELECT p.id, p.name, p.description, p.created_at, p.updated_at, \
                    r.id AS repo_id, r.key, r.repo_type::text AS repo_type, r.format, r.visibility \
             FROM packages p JOIN repositories r ON r.id = p.repository_id \
             WHERE ($1::text IS NULL OR p.name = $1) \
               AND ($2::text IS NULL OR starts_with(p.name, $2)) \
               AND ($3::text IS NULL OR strpos(p.name, $3) > 0) \
               AND ($4::text[] IS NULL OR r.format::text = ANY($4)) \
               AND r.key NOT LIKE '~deleting~%' \
               AND r.id = ANY($6) \
             ORDER BY p.name, r.key LIMIT $5",
        )
        .bind(&filter.name)
        .bind(&filter.prefix)
        .bind(&filter.contains)
        .bind(&filter.formats)
        .bind(SEARCH_CAP)
        .bind(&readable)
        .fetch_all(&self.state.db)
        .await
        .map_err(db_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let repo_id: Uuid = r.try_get("repo_id").map_err(db_err)?;
            out.push((
                r.try_get::<String, _>("name").map_err(db_err)?,
                PkgRow {
                    package_id: r.try_get("id").map_err(db_err)?,
                    repo_id,
                    repo_key: r.try_get("key").map_err(db_err)?,
                    repo_type: r.try_get("repo_type").map_err(db_err)?,
                    format: r.try_get("format").map_err(db_err)?,
                    description: r.try_get("description").map_err(db_err)?,
                    created: r.try_get("created_at").map_err(db_err)?,
                    modified: r.try_get("updated_at").map_err(db_err)?,
                },
            ));
        }
        Ok(merge_packages(out))
    }

    /// The versions of `pkgs`, newest first per package.
    pub async fn versions(&self, pkgs: &[Arc<Pkg>]) -> Result<Vec<Ver>, FieldError> {
        let ids: Vec<Uuid> = pkgs
            .iter()
            .flat_map(|p| p.rows.iter().map(|r| r.package_id))
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = arsenal_store::query(
            "SELECT package_id, version, size_bytes, checksum_sha256, created_at \
             FROM package_versions WHERE package_id = ANY($1) \
             ORDER BY created_at DESC, version DESC LIMIT $2",
        )
        .bind(&ids)
        .bind(SEARCH_CAP)
        .fetch_all(&self.state.db)
        .await
        .map_err(db_err)?;
        let mut vrows = Vec::with_capacity(rows.len());
        for r in rows {
            vrows.push(VerRow {
                package_id: r.try_get("package_id").map_err(db_err)?,
                version: r.try_get("version").map_err(db_err)?,
                size: r.try_get("size_bytes").map_err(db_err)?,
                sha256: r.try_get("checksum_sha256").map_err(db_err)?,
                created: r.try_get("created_at").map_err(db_err)?,
            });
        }
        Ok(pkgs
            .iter()
            .flat_map(|p| merge_versions(p, vrows.clone()))
            .collect())
    }

    /// The lead file of a version in one repository: the stored file with
    /// the version's checksum, else the largest file of that name/version.
    pub async fn lead_artifact(&self, loc: &Loc) -> Result<Option<Art>, FieldError> {
        let row = arsenal_store::query(
            "SELECT path, checksum_sha256, checksum_sha1, checksum_md5, size_bytes, content_type \
             FROM artifacts \
             WHERE repository_id = $1 AND NOT is_deleted \
               AND (checksum_sha256 = $2 OR (version = $3 AND name = $4)) \
             ORDER BY (checksum_sha256 = $2) DESC, size_bytes DESC, path LIMIT 1",
        )
        .bind(loc.repo_id)
        .bind(&loc.sha256)
        .bind(&loc.version)
        .bind(&loc.pkg_name)
        .fetch_optional(&self.state.db)
        .await
        .map_err(db_err)?;
        row.map(|r| art_of(&r, &loc.format)).transpose()
    }

    /// Readable stored files by checksum and/or file name.
    pub async fn artifacts(
        &self,
        sha256: Option<&str>,
        name: Option<&str>,
    ) -> Result<Vec<Art>, FieldError> {
        if sha256.is_none() && name.is_none() {
            return Err(FieldError::invalid("where: sha256 or name is required"));
        }
        let rows = arsenal_store::query(
            "SELECT a.repository_id, r.visibility, r.format, a.path, a.checksum_sha256, \
                    a.checksum_sha1, a.checksum_md5, a.size_bytes, a.content_type \
             FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
             WHERE NOT a.is_deleted AND r.key NOT LIKE '~deleting~%' \
               AND ($1::text IS NULL OR a.checksum_sha256 = $1) \
               AND ($2::text IS NULL OR a.path = $2 OR a.path LIKE '%/' || $4 ESCAPE '\\' \
                    OR a.name = $2) \
             ORDER BY r.key, a.path LIMIT $3",
        )
        .bind(sha256.map(str::to_ascii_lowercase))
        .bind(name)
        .bind(SEARCH_CAP)
        // $4: the same name as a literal LIKE suffix (`_` and `%` are ordinary characters);
        // only read when $2 is not NULL, so the empty default never matches anything.
        .bind(crate::api::handlers::escape_like_literal(
            name.unwrap_or_default(),
        ))
        .fetch_all(&self.state.db)
        .await
        .map_err(db_err)?;
        let mut found = Vec::with_capacity(rows.len());
        for r in &rows {
            let repo: Uuid = r.try_get("repository_id").map_err(db_err)?;
            let vis: RepositoryVisibility = r.try_get("visibility").map_err(db_err)?;
            let format: RepositoryFormat = r.try_get("format").map_err(db_err)?;
            found.push((repo, vis, art_of(r, &format)?));
        }
        let readable = self
            .readable(found.iter().map(|(id, v, _)| (*id, *v)))
            .await?;
        let mut seen = HashSet::new();
        Ok(found
            .into_iter()
            .filter(|(id, _, _)| readable.contains(id))
            .map(|(_, _, a)| a)
            .filter(|a| name.is_none_or(|n| a.name() == n || a.path == n))
            .filter(|a| seen.insert((a.sha256.clone(), a.name().to_string())))
            .collect())
    }
}

fn art_of(r: &arsenal_store::driver::Record, format: &RepositoryFormat) -> Result<Art, FieldError> {
    let stored: String = r.try_get("path").map_err(db_err)?;
    let sha: String = r.try_get("checksum_sha256").map_err(db_err)?;
    let trim = |s: Option<String>| s.map(|s| s.trim().to_string());
    Ok(Art {
        path: artifactory_path(format, &stored),
        sha256: sha.trim().to_string(),
        sha1: trim(r.try_get("checksum_sha1").map_err(db_err)?),
        md5: trim(r.try_get("checksum_md5").map_err(db_err)?),
        size: r.try_get("size_bytes").map_err(db_err)?,
        mime: r.try_get("content_type").map_err(db_err)?,
    })
}

/// The package filter of a field's `where` (required by the schema).
pub fn package_where(args: &Map<String, Value>) -> Result<NameFilter, FieldError> {
    Ok(
        arg_object(args, "where", "StoredPackageWhereInput", &PACKAGE_WHERE)?
            .map(NameFilter::of)
            .unwrap_or_default(),
    )
}

/// The `(package filter, version filter)` of `searchPackageVersions`.
pub fn version_where(args: &Map<String, Value>) -> Result<(NameFilter, VersionFilter), FieldError> {
    let Some(w) = arg_object(
        args,
        "where",
        "StoredPackageVersionWhereInput",
        &VERSION_WHERE,
    )?
    else {
        return Ok(Default::default());
    };
    let wrapped: Map<String, Value> = w
        .get("hasPackageWith")
        .map(|v| [("where".to_string(), v.clone())].into_iter().collect())
        .unwrap_or_default();
    Ok((package_where(&wrapped)?, VersionFilter::of(w)))
}

/// The exact-name filter of `getPackage`-style arguments (`name`, `type`).
pub fn exact(args: &Map<String, Value>) -> NameFilter {
    let ty = arg_str(args, "type")
        .or_else(|| arg_str(args, "repositoryPackageType"))
        .map(|t| vec![t.to_string()]);
    NameFilter {
        name: arg_str(args, "name").map(str::to_string),
        formats: ty.map(|t| formats_of(&t)),
        ..Default::default()
    }
}

/// Group versions by package for lookups.
pub fn by_package(versions: Vec<Ver>) -> HashMap<(String, &'static str), Vec<Ver>> {
    let mut out: HashMap<(String, &'static str), Vec<Ver>> = HashMap::new();
    for v in versions {
        out.entry((v.pkg.name.clone(), v.pkg.ty))
            .or_default()
            .push(v);
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(repo: &str, format: RepositoryFormat) -> PkgRow {
        PkgRow {
            package_id: Uuid::new_v4(),
            repo_id: Uuid::new_v4(),
            repo_key: repo.into(),
            repo_type: "local".into(),
            format,
            description: None,
            created: Utc::now(),
            modified: Utc::now(),
        }
    }

    #[test]
    fn types_and_formats() {
        assert_eq!(type_of(&RepositoryFormat::Npm), "npm");
        assert_eq!(type_of(&RepositoryFormat::Maven), "maven");
        assert_eq!(
            formats_of(&["NPM".into(), "nope".into()]),
            vec!["npm".to_string()]
        );
        assert!(formats_of(&["nope".into()]).is_empty());
        assert_eq!(repository_package_type("npm"), "NPM");
    }

    #[test]
    fn missing_package_message_is_the_observed_one() {
        let e = missing_package("x", Some("npm"), None);
        assert_eq!(
            e.message,
            "no packages found for name: x, type: npm, repositoryPackageType: <nil>"
        );
        assert_eq!(e.extensions, Some(json!({"serviceName": "jfmd"})));
        assert!(!e.fatal);
    }

    #[test]
    fn npm_lead_paths_use_the_artifactory_layout() {
        assert_eq!(
            artifactory_path(&RepositoryFormat::Npm, "omp/1.0.0/omp-1.0.0.tgz"),
            "omp/-/omp-1.0.0.tgz"
        );
        assert_eq!(
            artifactory_path(&RepositoryFormat::Generic, "a/b/c.bin"),
            "a/b/c.bin"
        );
        assert_eq!(file_name("omp/-/omp-1.0.0.tgz"), "omp-1.0.0.tgz");
    }

    #[test]
    fn packages_merge_across_repositories_by_name_and_type() {
        let pkgs = merge_packages(vec![
            ("b".into(), row("r1", RepositoryFormat::Npm)),
            ("a".into(), row("r1", RepositoryFormat::Npm)),
            ("b".into(), row("r2", RepositoryFormat::Npm)),
            ("b".into(), row("r3", RepositoryFormat::Maven)),
        ]);
        let shape: Vec<_> = pkgs
            .iter()
            .map(|p| (p.name.as_str(), p.ty, p.rows.len()))
            .collect();
        assert_eq!(
            shape,
            vec![("a", "npm", 1), ("b", "maven", 1), ("b", "npm", 2)]
        );
    }

    #[test]
    fn versions_group_by_version_with_one_location_per_repository() {
        let pkg = merge_packages(vec![
            ("p".into(), row("r2", RepositoryFormat::Npm)),
            ("p".into(), row("r1", RepositoryFormat::Npm)),
        ])
        .remove(0);
        let t0 = Utc::now();
        let vr = |i: usize, v: &str, secs: i64| VerRow {
            package_id: pkg.rows[i].package_id,
            version: v.into(),
            size: 10,
            sha256: "s".into(),
            created: t0 + chrono::Duration::seconds(secs),
        };
        let other = VerRow {
            package_id: Uuid::new_v4(),
            ..vr(0, "9.9.9", 99)
        };
        let vs = merge_versions(
            &pkg,
            vec![
                vr(0, "2.0.0", 5),
                vr(1, "1.0.0", 1),
                vr(0, "1.0.0", 2),
                other,
            ],
        );
        assert_eq!(vs.len(), 2);
        assert_eq!(vs[1].version, "1.0.0");
        let keys: Vec<_> = vs[1].locations().into_iter().map(|l| l.repo_key).collect();
        assert_eq!(keys, vec!["r1", "r2"]);
        assert_eq!(latest(&vs).unwrap().version, "2.0.0");
        assert_eq!(by_package(vs).len(), 1);
    }

    #[test]
    fn filters_from_where_arguments() {
        let args: Map<String, Value> = json!({"where": {"nameHasPrefix": "a", "typeIn": ["npm"]}})
            .as_object()
            .unwrap()
            .clone();
        let f = package_where(&args).unwrap();
        assert_eq!(f.prefix.as_deref(), Some("a"));
        assert_eq!(f.formats, Some(vec!["npm".to_string()]));
        let bad: Map<String, Value> = json!({"where": {"bogus": 1}}).as_object().unwrap().clone();
        assert!(package_where(&bad).unwrap_err().fatal);
        let args: Map<String, Value> =
            json!({"where": {"hasPackageWith": {"name": "p"}, "versionHasPrefix": "1."}})
                .as_object()
                .unwrap()
                .clone();
        let (p, v) = version_where(&args).unwrap();
        assert_eq!(p.name.as_deref(), Some("p"));
        assert!(v.admits("1.2") && !v.admits("2.0"));
        let args: Map<String, Value> = json!({"name": "p", "type": "npm"})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(exact(&args).formats, Some(vec!["npm".to_string()]));
    }
}
