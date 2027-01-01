//! `POST $RB`: create a release bundle version from its sources
//! (task 2.2; REQ-LIFECYCLE-001, 002, 005, 006, 022, 023).
//!
//! - Each `source.artifacts[].path` (`repo/path`) must name a live file of a
//!   local repository the caller can read; a missing one answers `404`
//!   naming it.
//! - An existing live `(bundle repository, name, version)` answers `409`.
//! - `?project=<key>` selects `<key>-release-bundles-v2`.
//! - `dry_run=true` answers `200` with the resolved files and persists
//!   nothing.
//! - Otherwise the file bytes are copied into the bundle repository under a
//!   content-addressed key (so the version keeps its content when a source
//!   file is deleted, REQ-002), the signed manifest (a DSSE envelope, see
//!   [`super::sign`]) is stored as `<n>/<v>/release-bundle.json.evd`, and the
//!   rows are inserted in one transaction. The answer is `201`.
//!
//! The file list comes from [`super::sources`] (one resolver per
//! `source_type`).

use axum::http::StatusCode;
use bytes::Bytes;
use chrono::{TimeZone, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use super::model::ValidCreate;
use super::query::FileRow;
use super::sign;
use super::store::{self, Inserted, NewFile, NewManifest, NewVersion, SourceFile};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::repo;
use crate::models::repository::Repository;

/// Name of the stored manifest of a version.
pub const MANIFEST_FILE: &str = "release-bundle.json.evd";

/// Query parameters of `POST $RB` that matter here.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CreateQuery {
    pub project: Option<String>,
    pub dry_run: bool,
}

impl CreateQuery {
    pub fn parse(query: Option<&str>) -> Self {
        let mut q = Self::default();
        for (k, v) in url::form_urlencoded::parse(query.unwrap_or("").as_bytes()) {
            match k.as_ref() {
                "project" if !v.is_empty() => q.project = Some(v.into_owned()),
                "dry_run" => q.dry_run = v.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
        q
    }
}

fn bad(message: impl Into<String>) -> ArtifactoryError {
    ArtifactoryError::bad_request(message)
}

fn internal(e: impl std::fmt::Display) -> ArtifactoryError {
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

/// `repo/path` → `(repo, path)`; a leading `/` is ignored.
pub fn split_repo_path(full: &str) -> Option<(String, String)> {
    let full = full.trim_start_matches('/');
    let (repo, path) = full.split_once('/')?;
    let path = path.trim_matches('/');
    (!repo.is_empty() && !path.is_empty()).then(|| (repo.to_string(), path.to_string()))
}

/// The distinct `source.artifacts[].path` values, in request order.
pub fn artifact_paths(source: &Value) -> Result<Vec<String>, ArtifactoryError> {
    let list = source
        .get("artifacts")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| bad("source.artifacts must list at least one artifact"))?;
    let mut paths: Vec<String> = Vec::with_capacity(list.len());
    for item in list {
        let path = item
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| bad("Every source artifact needs a 'path' (repo/path)"))?;
        if split_repo_path(path).is_none() {
            return Err(bad(format!(
                "Invalid artifact path '{path}': expected <repository>/<path>"
            )));
        }
        let path = path.trim_start_matches('/').to_string();
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// Path of a file's copy in the bundle repository.
pub fn bundle_file_path(name: &str, version: &str, package_type: &str, path: &str) -> String {
    format!("{name}/{version}/artifacts/{package_type}/{path}")
}

/// Path of a version's manifest in the bundle repository.
pub fn manifest_path(name: &str, version: &str) -> String {
    format!("{name}/{version}/{MANIFEST_FILE}")
}

/// Content-addressed storage key in the bundle repository `repo_id`.
pub fn content_key(repo_id: Uuid, sha256: &str) -> String {
    format!("releasebundles/{repo_id}/{sha256}")
}

/// Millisecond epoch → ISO-8601 UTC with milliseconds.
pub fn iso(millis: i64) -> String {
    Utc.timestamp_millis_opt(millis)
        .single()
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// `(sha256, sha1, md5)` of `bytes`, lowercase hex.
pub fn digests(bytes: &[u8]) -> (String, String, String) {
    use md5::Digest as _;
    (
        hex::encode(sha2::Sha256::digest(bytes)),
        hex::encode(sha1::Sha1::digest(bytes)),
        hex::encode(md5::Md5::digest(bytes)),
    )
}

/// The `200` answer of a dry run.
pub fn dry_run_body(create: &ValidCreate, repo_key: &str, files: &[SourceFile]) -> Value {
    let artifacts: Vec<Value> = files
        .iter()
        .map(|f| {
            json!({
                "path": format!("{}/{}", f.repository_key, f.path),
                "sha256": f.sha256,
                "size": f.size,
                "package_type": f.package_type,
            })
        })
        .collect();
    json!({
        "repository_key": repo_key,
        "release_bundle_name": create.name,
        "release_bundle_version": create.version,
        "artifacts": artifacts,
        "summary": {
            "artifact_count": files.len(),
            "total_size": files.iter().map(|f| f.size).sum::<i64>(),
        },
    })
}

/// The `201` answer of a create.
pub fn created_body(repo_key: &str, create: &ValidCreate, millis: i64) -> Value {
    json!({
        "repository_key": repo_key,
        "release_bundle_name": create.name,
        "release_bundle_version": create.version,
        "draft": create.draft,
        "created": iso(millis),
        "created_millis": millis,
    })
}

/// One file of a version as its manifest and signature describe it; built
/// from a new file ([`NewFile`]) or a stored one ([`FileRow`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    pub repository_key: String,
    pub path: String,
    pub sha256: String,
    pub size: i64,
    pub package_type: String,
    /// Path of the copy in the bundle repository.
    pub bundle_path: String,
}

impl From<&NewFile> for ManifestEntry {
    fn from(f: &NewFile) -> Self {
        Self {
            repository_key: f.source.repository_key.clone(),
            path: f.source.path.clone(),
            sha256: f.source.sha256.clone(),
            size: f.source.size,
            package_type: f.source.package_type.clone(),
            bundle_path: f.bundle_path.clone(),
        }
    }
}

impl ManifestEntry {
    /// The entry of a stored file of version `name`/`version`.
    pub fn from_row(name: &str, version: &str, f: &FileRow) -> Self {
        Self {
            repository_key: f.source_repository_key.clone(),
            path: f.source_path.clone(),
            sha256: f.sha256.clone(),
            size: f.size,
            package_type: f.package_type.clone(),
            bundle_path: bundle_file_path(name, version, &f.package_type, &f.source_path),
        }
    }
}

/// Who and what a manifest describes, besides its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestHead<'a> {
    pub repository_key: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    pub source_type: &'a str,
    pub created_by: &'a str,
    pub created_millis: i64,
}

/// The stored manifest of a version: what it contains and where each file
/// came from.
pub fn manifest_document(head: &ManifestHead<'_>, entries: &[ManifestEntry]) -> Value {
    let artifacts: Vec<Value> = entries
        .iter()
        .map(|f| {
            json!({
                "path": f.bundle_path,
                "source_repository_key": f.repository_key,
                "source_path": f.path,
                "sha256": f.sha256,
                "size": f.size,
                "package_type": f.package_type,
            })
        })
        .collect();
    json!({
        "repository_key": head.repository_key,
        "release_bundle_name": head.name,
        "release_bundle_version": head.version,
        "source_type": head.source_type,
        "created": iso(head.created_millis),
        "created_millis": head.created_millis,
        "created_by": head.created_by,
        "artifacts": artifacts,
    })
}

/// Sign the manifest of `entries` and store the DSSE envelope in the bundle
/// repository (content-addressed); answers what [`store`] records of it.
pub async fn signed_manifest(
    state: &SharedState,
    bundle_repo: &Repository,
    head: &ManifestHead<'_>,
    entries: &[ManifestEntry],
) -> Result<NewManifest, ArtifactoryError> {
    let document = manifest_document(head, entries);
    let dsse = sign::sign_version(&state.db, &state.config.jwt_secret, entries, &document).await?;
    let bytes = Bytes::from(serde_json::to_vec(&dsse).map_err(internal)?);
    let (sha256, sha1, md5) = digests(&bytes);
    let storage_key = content_key(bundle_repo.id, &sha256);
    state
        .storage_for_repo(&bundle_repo.storage_location())
        .map_err(internal)?
        .put(&storage_key, bytes.clone())
        .await
        .map_err(internal)?;
    Ok(NewManifest {
        path: manifest_path(head.name, head.version),
        storage_key,
        sha256,
        sha1,
        md5,
        size: bytes.len() as i64,
        document,
        dsse,
        signing_key_name: sign::DEFAULT_KEY.to_string(),
    })
}

/// Whether `user` may read `file`: the native read rule of its repository.
async fn may_read(state: &SharedState, user: &AuthExtension, file: &SourceFile) -> bool {
    super::sources::may_read_repo(state, user, file.repository_id, &file.visibility).await
}

/// Resolve every source path to a live file the caller can read.
pub async fn resolve(
    state: &SharedState,
    user: &AuthExtension,
    paths: &[String],
) -> Result<Vec<SourceFile>, ArtifactoryError> {
    let mut files = Vec::with_capacity(paths.len());
    for full in paths {
        let (key, path) =
            split_repo_path(full).ok_or_else(|| bad(format!("Invalid path {full}")))?;
        let not_found = || ArtifactoryError::not_found(format!("Artifact not found: {full}"));
        let file = store::source_file(&state.db, &key, &path)
            .await
            .map_err(ArtifactoryError::from)?
            .ok_or_else(not_found)?;
        if !may_read(state, user, &file).await {
            return Err(not_found());
        }
        if file.repo_type == "remote" || file.repo_type == "virtual" {
            return Err(bad(format!(
                "Artifact {full} must come from a local repository"
            )));
        }
        files.push(file);
    }
    Ok(files)
}

/// The project of `?project=`, which must exist.
async fn check_project(state: &SharedState, project: &str) -> Result<(), ArtifactoryError> {
    let exists: bool =
        arsenal_store::query_scalar("SELECT EXISTS (SELECT 1 FROM projects WHERE key = $1)")
            .bind(project)
            .fetch_one(&state.db)
            .await
            .map_err(internal)?;
    if exists {
        Ok(())
    } else {
        Err(ArtifactoryError::not_found(format!(
            "Project '{project}' not found"
        )))
    }
}

/// Copy `file`'s bytes into the bundle repository under `key`.
async fn copy_bytes(
    state: &SharedState,
    target: &crate::storage::StorageLocation,
    file: &SourceFile,
    key: &str,
) -> Result<(), ArtifactoryError> {
    let source = state.storage_for_repo(&file.storage).map_err(internal)?;
    let dest = state.storage_for_repo(target).map_err(internal)?;
    let stream = source.get_stream(&file.storage_key).await.map_err(|e| {
        internal(format!(
            "Reading {}/{}: {e}",
            file.repository_key, file.path
        ))
    })?;
    dest.put_stream(key, stream).await.map_err(internal)?;
    Ok(())
}

/// Copy the resolved `sources` (in `resolved.paths` order) into the bundle
/// repository as files of version `create.name`/`create.version`.
pub async fn copy_files(
    state: &SharedState,
    bundle_repo: &Repository,
    create: &ValidCreate,
    resolved: &super::sources::Resolved,
    sources: Vec<SourceFile>,
) -> Result<Vec<NewFile>, ArtifactoryError> {
    let location = bundle_repo.storage_location();
    let mut files = Vec::with_capacity(sources.len());
    for (full, source) in resolved.paths.iter().zip(sources) {
        let key = content_key(bundle_repo.id, &source.sha256);
        copy_bytes(state, &location, &source, &key).await?;
        files.push(NewFile {
            bundle_path: bundle_file_path(
                &create.name,
                &create.version,
                &source.package_type,
                &source.path,
            ),
            bundle_storage_key: key,
            build_refs: resolved.refs_of(full),
            source,
        });
    }
    Ok(files)
}

/// Create a version from any implemented source type; answers the JSON
/// body and its status.
pub async fn create_version(
    state: &SharedState,
    user: &AuthExtension,
    create: &ValidCreate,
    query: &CreateQuery,
) -> Result<(StatusCode, Value), ArtifactoryError> {
    let resolved = super::sources::resolve_paths(state, user, create).await?;
    let paths = &resolved.paths;
    let project = repo::real_project(query.project.as_deref());
    if let Some(p) = project {
        check_project(state, p).await?;
    }
    crate::compat::lifecycle::authz::require_bundles(state, user, project, "write").await?;
    let repo_key = repo::bundle_repo_key(project);
    let duplicate = || {
        ArtifactoryError::new(
            StatusCode::CONFLICT,
            format!(
                "Release bundle {}/{} already exists in {repo_key}",
                create.name, create.version
            ),
        )
    };
    if store::version_exists(&state.db, &repo_key, &create.name, &create.version).await? {
        return Err(duplicate());
    }
    let sources = resolve(state, user, paths).await?;
    if query.dry_run {
        return Ok((StatusCode::OK, dry_run_body(create, &repo_key, &sources)));
    }

    let bundle_repo = repo::ensure_bundle_repo(state, project).await?;
    let files = copy_files(state, &bundle_repo, create, &resolved, sources).await?;
    let millis = Utc::now().timestamp_millis();
    let manifest = if create.draft {
        None
    } else {
        let head = ManifestHead {
            repository_key: &repo_key,
            name: &create.name,
            version: &create.version,
            source_type: &create.source_type,
            created_by: &user.username,
            created_millis: millis,
        };
        let entries: Vec<ManifestEntry> = files.iter().map(ManifestEntry::from).collect();
        Some(signed_manifest(state, &bundle_repo, &head, &entries).await?)
    };
    let version = NewVersion {
        id: Uuid::new_v4(),
        repository_id: bundle_repo.id,
        repository_key: repo_key.clone(),
        project_key: project.map(str::to_string),
        name: create.name.clone(),
        version: create.version.clone(),
        tag: create.tag.clone(),
        draft: create.draft,
        source_type: create.source_type.clone(),
        sources: create.source.clone(),
        created_by: user.username.clone(),
        created_by_id: user.user_id,
        created_millis: millis,
        files,
        manifest,
    };
    match store::insert_version(&state.db, &version).await? {
        Inserted::Created => Ok((StatusCode::CREATED, created_body(&repo_key, create, millis))),
        Inserted::Duplicate => Err(duplicate()),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn create() -> ValidCreate {
        ValidCreate {
            name: "rb".into(),
            version: "1.0.0".into(),
            tag: None,
            source_type: "artifacts".into(),
            source: json!({}),
            parts: vec![],
            filters: Default::default(),
            draft: false,
        }
    }

    fn source(repo: &str, path: &str, size: i64) -> SourceFile {
        SourceFile {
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
            name: path.rsplit('/').next().unwrap().into(),
            version: None,
            sha256: "a".repeat(64),
            sha1: None,
            md5: None,
            size,
            content_type: "text/plain".into(),
            storage_key: path.into(),
        }
    }

    #[test]
    fn query_parsing() {
        assert_eq!(CreateQuery::parse(None), CreateQuery::default());
        let q = CreateQuery::parse(Some("async=false&project=abc&dry_run=true"));
        assert_eq!(q.project.as_deref(), Some("abc"));
        assert!(q.dry_run);
        let q = CreateQuery::parse(Some("project=&dry_run=false"));
        assert_eq!(q, CreateQuery::default());
    }

    #[test]
    fn repo_paths_split_on_the_first_slash() {
        assert_eq!(
            split_repo_path("r/a/b.txt"),
            Some(("r".into(), "a/b.txt".into()))
        );
        assert_eq!(split_repo_path("/r/x"), Some(("r".into(), "x".into())));
        assert_eq!(split_repo_path("r"), None);
        assert_eq!(split_repo_path("r/"), None);
        assert_eq!(split_repo_path("/x"), None);
    }

    #[test]
    fn artifact_paths_are_validated_and_deduplicated() {
        let ok = json!({"artifacts": [{"path": "r/a"}, {"path": "/r/a"}, {"path": "s/b"}]});
        assert_eq!(artifact_paths(&ok).unwrap(), vec!["r/a", "s/b"]);
        for bad in [
            json!({}),
            json!({"artifacts": []}),
            json!({"artifacts": [{}]}),
            json!({"artifacts": [{"path": "noslash"}]}),
        ] {
            let e = artifact_paths(&bad).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn bundle_repo_layout() {
        assert_eq!(
            bundle_file_path("rb", "1", "generic", "a/one.txt"),
            "rb/1/artifacts/generic/a/one.txt"
        );
        assert_eq!(manifest_path("rb", "1"), "rb/1/release-bundle.json.evd");
        assert_eq!(
            content_key(Uuid::nil(), "ab"),
            format!("releasebundles/{}/ab", Uuid::nil())
        );
    }

    #[test]
    fn iso_has_milliseconds() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn digests_are_hex() {
        let (s256, s1, m5) = digests(b"abc");
        assert_eq!(
            s256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(s1, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(m5, "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn dry_run_lists_full_paths_and_totals() {
        let body = dry_run_body(
            &create(),
            "release-bundles-v2",
            &[source("r", "a/x.txt", 3), source("s", "b.txt", 4)],
        );
        assert_eq!(body["artifacts"][0]["path"], "r/a/x.txt");
        assert_eq!(body["artifacts"][1]["sha256"], "a".repeat(64));
        assert_eq!(body["summary"]["artifact_count"], 2);
        assert_eq!(body["summary"]["total_size"], 7);
    }

    #[test]
    fn created_and_manifest_bodies() {
        let c = create();
        let body = created_body("p-release-bundles-v2", &c, 0);
        assert_eq!(body["repository_key"], "p-release-bundles-v2");
        assert_eq!(body["draft"], false);
        assert_eq!(body["created"], "1970-01-01T00:00:00.000Z");
        let files = [NewFile {
            source: source("r", "a/x.txt", 3),
            bundle_path: bundle_file_path("rb", "1.0.0", "generic", "a/x.txt"),
            bundle_storage_key: "k".into(),
            build_refs: serde_json::json!([]),
        }];
        let head = ManifestHead {
            repository_key: "release-bundles-v2",
            name: &c.name,
            version: &c.version,
            source_type: &c.source_type,
            created_by: "admin",
            created_millis: 5,
        };
        let entries: Vec<ManifestEntry> = files.iter().map(ManifestEntry::from).collect();
        let m = manifest_document(&head, &entries);
        assert_eq!(m["created_by"], "admin");
        assert_eq!(m["artifacts"][0]["source_repository_key"], "r");
        assert_eq!(
            m["artifacts"][0]["path"],
            "rb/1.0.0/artifacts/generic/a/x.txt"
        );
    }

    #[test]
    fn stored_rows_describe_the_same_entry_as_new_files() {
        let row = FileRow {
            source_repository_key: "r".into(),
            source_path: "a/x.txt".into(),
            sha256: "a".repeat(64),
            size: 3,
            package_type: "generic".into(),
            package_name: None,
            package_version: None,
        };
        let new = NewFile {
            source: source("r", "a/x.txt", 3),
            bundle_path: bundle_file_path("rb", "1.0.0", "generic", "a/x.txt"),
            bundle_storage_key: "k".into(),
            build_refs: json!([]),
        };
        assert_eq!(
            ManifestEntry::from_row("rb", "1.0.0", &row),
            ManifestEntry::from(&new)
        );
        let mut c = create();
        c.draft = true;
        assert_eq!(created_body("r", &c, 0)["draft"], true);
    }
}
