//! Maven REST extras (plan J8): `POST api/maven` (index refresh, JVM-017)
//! and `POST api/maven/generatePom/<repo>/<jar path>` (JVM-018).
//!
//! Both are exact routes: `api/maven/...` is shared with the MVP
//! (`calculateMetadata`), so no catch-all is registered here.
//!
//! - The index refresh answers at once with a plain-text acknowledgement and
//!   builds a Nexus index (`.index/nexus-maven-repository-index.gz` and
//!   `.properties`) in the background, written as generated files.
//! - `generatePom` derives `artifactId`/`version` from the jar file name and
//!   guesses the `groupId` from the name too, like the original. When those
//!   coordinates do not match the jar's folder, the POM consistency check
//!   refuses with `409`.

use std::collections::HashMap;
use std::io::Write;

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
    routing::post,
    Router,
};
use bytes::Bytes;
use flate2::{write::GzEncoder, Compression};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo};
use crate::compat::formats::index::store;
use crate::compat::security::{db_err, text_ok, ApiResult};

use super::{is_maven_family, layout, stores_maven_paths};

/// Index refresh endpoint.
pub const INDEX_PATH: &str = "/artifactory/api/maven";
/// POM generation endpoint.
pub const GENERATE_POM_PATH: &str = "/artifactory/api/maven/generatePom/{*path}";

/// Where the Nexus index lives in a repository.
const INDEX_GZ: &str = ".index/nexus-maven-repository-index.gz";
const INDEX_PROPS: &str = ".index/nexus-maven-repository-index.properties";

/// Upper bound on artifacts listed in one index.
const INDEX_CAP: i64 = 100_000;

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new().route(INDEX_PATH, post(index)).route(
        GENERATE_POM_PATH,
        post(generate_pom).get(method_not_allowed),
    )
}

fn split_keys(raw: Option<&String>) -> Vec<String> {
    raw.map(|r| {
        r.split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(String::from)
            .collect()
    })
    .unwrap_or_default()
}

/// Whether the index refresh applies to `repo`.
fn indexable(repo: &FmtRepo) -> bool {
    is_maven_family(&repo.package_type) && stores_maven_paths(repo)
}

async fn all_maven_locals(state: &SharedState) -> ApiResult<Vec<String>> {
    arsenal_store::query_scalar(
        "SELECT r.key FROM repositories r \
         LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.repo_type::text = 'local' AND r.key NOT LIKE '~deleting~%' \
         AND COALESCE(c.package_type, r.format::text) IN ('maven','gradle','sbt','ivy') \
         ORDER BY r.key",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db_err)
}

/// `POST api/maven?repos=<k1,k2>&force=0|1` (admin).
async fn index(
    CompatAdmin(_): CompatAdmin,
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let mut keys = split_keys(q.get("repos"));
    if keys.is_empty() {
        keys = all_maven_locals(&state).await?;
    }
    let mut repos = Vec::new();
    for key in &keys {
        match hooks::repo(&state, key).await {
            Some(r) if indexable(&r) => repos.push(r),
            Some(_) => {
                return Err(ArtifactoryError::bad_request(format!(
                    "Repository '{key}' is not a local Maven repository"
                )))
            }
            None => {
                return Err(ArtifactoryError::not_found(format!(
                    "Repository '{key}' does not exist"
                )))
            }
        }
    }
    let names: Vec<String> = repos.iter().map(|r| r.key.clone()).collect();
    tokio::spawn(async move {
        for repo in repos {
            if let Err(e) = build_index(&state, &repo).await {
                tracing::warn!(repo = %repo.key, "maven index build failed: {e}");
            }
        }
    });
    Ok(text_ok(StatusCode::OK, ack(&names)))
}

fn ack(keys: &[String]) -> String {
    format!(
        "Maven index refresh was scheduled to run for repositories: {}",
        keys.join(", ")
    )
}

/// One artifact entry of the Nexus index.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexEntry {
    pub group: String,
    pub artifact: String,
    pub version: String,
    pub classifier: Option<String>,
    pub extension: String,
    pub size: i64,
    pub modified_ms: i64,
    pub sha1: Option<String>,
}

/// The index entry of a stored maven-2 path; `None` for metadata,
/// checksums, signatures and paths outside the layout.
pub fn entry_of(
    path: &str,
    size: i64,
    modified_ms: i64,
    sha1: Option<String>,
) -> Option<IndexEntry> {
    let coords = layout::parse("maven-2-default", path)?;
    let file = store::file_name(path);
    if [".sha1", ".md5", ".sha256", ".sha512", ".asc"]
        .iter()
        .any(|s| file.ends_with(s))
    {
        return None;
    }
    let (stem, extension) = file.rsplit_once('.')?;
    let rest = stem.strip_prefix(&format!("{}-", coords.module))?;
    let classifier = split_version_classifier(rest, &coords.revision);
    Some(IndexEntry {
        group: coords.org,
        artifact: coords.module,
        version: coords.revision,
        classifier,
        extension: extension.to_string(),
        size,
        modified_ms,
        sha1: sha1.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
    })
}

/// The classifier of `<version>[-<classifier>]` (unique snapshot files carry
/// a timestamp in place of `SNAPSHOT`, which is not a classifier).
fn split_version_classifier(rest: &str, version: &str) -> Option<String> {
    if let Some(c) = rest.strip_prefix(version).and_then(|r| r.strip_prefix('-')) {
        return Some(c.to_string()).filter(|c| !c.is_empty());
    }
    let base = version.strip_suffix("-SNAPSHOT")?;
    // `<base>-<yyyyMMdd.HHmmss>-<n>[-<classifier>]`
    let tail = rest.strip_prefix(base)?.strip_prefix('-')?;
    let mut parts = tail.splitn(3, '-');
    let (_ts, _build) = (parts.next()?, parts.next()?);
    parts.next().map(String::from).filter(|c| !c.is_empty())
}

/// Nexus index data writer (`IndexDataWriter`, format version 1).
struct IndexWriter {
    out: Vec<u8>,
}

/// Field flags: indexed | stored.
const FLAG_INDEXED_STORED: u8 = 0x01 | 0x04;

impl IndexWriter {
    fn new(timestamp_ms: i64) -> Self {
        let mut out = vec![1u8];
        out.extend_from_slice(&timestamp_ms.to_be_bytes());
        Self { out }
    }

    fn document(&mut self, fields: &[(&str, String)]) {
        self.out
            .extend_from_slice(&(fields.len() as i32).to_be_bytes());
        for (name, value) in fields {
            self.out.push(FLAG_INDEXED_STORED);
            self.out
                .extend_from_slice(&(name.len() as u16).to_be_bytes());
            self.out.extend_from_slice(name.as_bytes());
            self.out
                .extend_from_slice(&(value.len() as i32).to_be_bytes());
            self.out.extend_from_slice(value.as_bytes());
        }
    }
}

/// The uncompressed index data of `repo_key` holding `entries`.
pub fn index_data(repo_key: &str, timestamp_ms: i64, entries: &[IndexEntry]) -> Vec<u8> {
    let mut w = IndexWriter::new(timestamp_ms);
    w.document(&[
        ("DESCRIPTOR", "NexusIndex".to_string()),
        ("IDXINFO", format!("1.0|{repo_key}")),
    ]);
    for e in entries {
        let classifier = e.classifier.as_deref().unwrap_or("NA");
        let mut fields = vec![
            (
                "u",
                format!(
                    "{}|{}|{}|{}|{}",
                    e.group, e.artifact, e.version, classifier, e.extension
                ),
            ),
            (
                "i",
                format!(
                    "{}|{}|{}|0|0|0|{}",
                    e.extension, e.modified_ms, e.size, e.extension
                ),
            ),
            ("m", e.modified_ms.to_string()),
        ];
        if let Some(sha1) = &e.sha1 {
            fields.push(("1", sha1.clone()));
        }
        w.document(&fields);
    }
    let mut groups: Vec<&str> = entries.iter().map(|e| e.group.as_str()).collect();
    groups.sort_unstable();
    groups.dedup();
    let mut roots: Vec<&str> = groups
        .iter()
        .map(|g| g.split('.').next().unwrap_or(g))
        .collect();
    roots.dedup();
    w.document(&[
        ("allGroups", "allGroups".to_string()),
        ("allGroupsList", groups.join("|")),
    ]);
    w.document(&[
        ("rootGroups", "rootGroups".to_string()),
        ("rootGroupsList", roots.join("|")),
    ]);
    w.out
}

fn gzip(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).map_err(|e| e.to_string())?;
    enc.finish().map_err(|e| e.to_string())
}

/// The `.properties` companion of the index.
pub fn index_properties(repo_key: &str, chain_id: &str, timestamp: &str) -> String {
    format!(
        "nexus.index.id={repo_key}\n\
         nexus.index.chain-id={chain_id}\n\
         nexus.index.timestamp={timestamp}\n\
         nexus.index.time={timestamp}\n"
    )
}

async fn build_index(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    type Row = (String, i64, chrono::DateTime<chrono::Utc>, Option<String>);
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT path, size_bytes, updated_at, checksum_sha1::text FROM artifacts \
         WHERE repository_id = $1 AND is_deleted = false \
         AND NOT starts_with(path, '.index/') ORDER BY path LIMIT $2",
    )
    .bind(repo.id)
    .bind(INDEX_CAP)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let entries: Vec<IndexEntry> = rows
        .into_iter()
        .filter_map(|(p, size, at, sha1)| entry_of(&p, size, at.timestamp_millis(), sha1))
        .collect();
    let now = chrono::Utc::now();
    let data = gzip(&index_data(&repo.key, now.timestamp_millis(), &entries))?;
    store::write(
        state,
        &repo.key,
        INDEX_GZ,
        Bytes::from(data),
        "application/x-gzip",
    )
    .await?;
    let stamp = now.format("%Y%m%d%H%M%S%.3f +0000").to_string();
    let props = index_properties(&repo.key, &Uuid::new_v4().to_string(), &stamp);
    store::write(
        state,
        &repo.key,
        INDEX_PROPS,
        Bytes::from(props),
        "text/plain",
    )
    .await
}

/// Coordinates `generatePom` derives for a jar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PomCoords {
    pub group: String,
    pub artifact: String,
    pub version: String,
}

impl PomCoords {
    /// The folder the coordinates belong in.
    fn folder(&self) -> String {
        format!(
            "{}/{}/{}",
            self.group.replace('.', "/"),
            self.artifact,
            self.version
        )
    }

    /// The minimal POM.
    pub fn pom(&self) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <project xmlns=\"http://maven.apache.org/POM/4.0.0\" \
             xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
             xsi:schemaLocation=\"http://maven.apache.org/POM/4.0.0 \
             http://maven.apache.org/xsd/maven-4.0.0.xsd\">\n\
             \x20 <modelVersion>4.0.0</modelVersion>\n\
             \x20 <groupId>{}</groupId>\n\
             \x20 <artifactId>{}</artifactId>\n\
             \x20 <version>{}</version>\n\
             \x20 <description>Artifactory auto generated POM</description>\n\
             </project>\n",
            self.group, self.artifact, self.version
        )
    }
}

/// Derive coordinates from a jar file name `<artifactId>-<version>.jar`: the
/// version starts at the first `-` followed by a digit; the groupId is
/// guessed from the artifactId.
pub fn coords_from_jar_name(file: &str) -> Option<PomCoords> {
    let stem = file.strip_suffix(".jar")?;
    let at = stem
        .char_indices()
        .find(|&(i, c)| {
            c == '-'
                && stem[i + 1..]
                    .chars()
                    .next()
                    .is_some_and(|d| d.is_ascii_digit())
        })
        .map(|(i, _)| i)?;
    let (artifact, version) = (&stem[..at], &stem[at + 1..]);
    if artifact.is_empty() || version.is_empty() {
        return None;
    }
    Some(PomCoords {
        group: artifact.to_string(),
        artifact: artifact.to_string(),
        version: version.to_string(),
    })
}

/// What `generatePom` does with a jar at `path` (repository relative).
#[derive(Debug, PartialEq, Eq)]
pub enum PomPlan {
    /// Write the POM at `pom_path`.
    Write { pom_path: String, coords: PomCoords },
    /// The path is not a jar or names no coordinates (`400`).
    NotAJar,
    /// The derived coordinates do not match the folder (`409`).
    Conflict(String),
}

/// Plan `generatePom` for `path`.
pub fn plan_pom(path: &str) -> PomPlan {
    let path = path.trim_matches('/');
    let Some((folder, file)) = path.rsplit_once('/') else {
        return PomPlan::NotAJar;
    };
    let Some(coords) = coords_from_jar_name(file) else {
        return PomPlan::NotAJar;
    };
    if coords.folder() != folder {
        return PomPlan::Conflict(format!(
            "The target deployment path '{path}' does not match the POM's expected path \
             prefix '{}'. Please verify your POM content for correctness and make sure the \
             source path is a valid Maven repository root path.",
            coords.folder()
        ));
    }
    let stem = &path[..path.len() - ".jar".len()];
    PomPlan::Write {
        pom_path: format!("{stem}.pom"),
        coords,
    }
}

async fn stored(state: &SharedState, repo_id: Uuid, path: &str) -> ApiResult<bool> {
    arsenal_store::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM artifacts WHERE repository_id = $1 AND path = $2 \
         AND is_deleted = false)",
    )
    .bind(repo_id)
    .bind(path)
    .fetch_one(&state.db)
    .await
    .map_err(db_err)
}

/// `POST api/maven/generatePom/<repo>/<jar path>`.
async fn generate_pom(
    CompatUser(user): CompatUser,
    State(state): State<SharedState>,
    Path(full): Path<String>,
) -> ApiResult<Response> {
    let full = full.trim_matches('/');
    let (key, path) = full.split_once('/').unwrap_or((full, ""));
    let repo = hooks::repo(&state, key)
        .await
        .ok_or_else(|| ArtifactoryError::not_found(format!("Repository '{key}' not found")))?;
    if !crate::compat::auth::may_access_repo(&state, &user, repo.id, "write").await? {
        return Err(ArtifactoryError::forbidden(format!(
            "Not enough permissions to deploy to '{key}'"
        )));
    }
    if !indexable(&repo) {
        return Err(ArtifactoryError::bad_request(format!(
            "Repository '{key}' is not a local Maven repository"
        )));
    }
    match plan_pom(path) {
        PomPlan::NotAJar => Err(ArtifactoryError::bad_request(format!(
            "'{path}' is not a jar file"
        ))),
        PomPlan::Conflict(msg) => Err(ArtifactoryError::new(StatusCode::CONFLICT, msg)),
        PomPlan::Write { pom_path, coords } => {
            if !stored(&state, repo.id, path).await? {
                return Err(ArtifactoryError::not_found(format!(
                    "Could not find '{key}/{path}'"
                )));
            }
            store::put(
                &state,
                key,
                &pom_path,
                Bytes::from(coords.pom()),
                "application/x-maven-pom+xml",
            )
            .await
            .map_err(|e| ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
            hooks::after_deploy(&state, key, &pom_path);
            Ok(text_ok(
                StatusCode::OK,
                format!("POM generated at '{key}/{pom_path}'"),
            ))
        }
    }
}

async fn method_not_allowed() -> ApiResult<Response> {
    Err(ArtifactoryError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "Method Not Allowed",
    ))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use std::io::Read;

    #[test]
    fn jar_names_give_coordinates() {
        let c = coords_from_jar_name("gpx-1.0.jar").unwrap();
        assert_eq!(
            c,
            PomCoords {
                group: "gpx".into(),
                artifact: "gpx".into(),
                version: "1.0".into()
            }
        );
        let c = coords_from_jar_name("my-lib-2.3-SNAPSHOT.jar").unwrap();
        assert_eq!(
            (c.artifact.as_str(), c.version.as_str()),
            ("my-lib", "2.3-SNAPSHOT")
        );
        assert!(coords_from_jar_name("noversion.jar").is_none());
        assert!(coords_from_jar_name("x-1.0.pom").is_none());
        assert!(coords_from_jar_name("-1.0.jar").is_none());
    }

    #[test]
    fn pom_plans() {
        match plan_pom("gpx/gpx/1.0/gpx-1.0.jar") {
            PomPlan::Write { pom_path, coords } => {
                assert_eq!(pom_path, "gpx/gpx/1.0/gpx-1.0.pom");
                let pom = coords.pom();
                assert!(pom.contains("<artifactId>gpx</artifactId>"));
                assert!(pom.contains("<version>1.0</version>"));
                assert!(pom.contains("<groupId>gpx</groupId>"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            plan_pom("org/ep/gpy/1.0/gpy-1.0.jar"),
            PomPlan::Conflict(m) if m.contains("gpy/gpy/1.0")
        ));
        assert_eq!(plan_pom("gpx-1.0.jar"), PomPlan::NotAJar);
        assert_eq!(plan_pom("a/b/1.0/readme.txt"), PomPlan::NotAJar);
    }

    #[test]
    fn index_entries_skip_metadata_and_checksums() {
        let e = entry_of("org/ep/ix/1.0/ix-1.0.jar", 12, 1000, Some("abc ".into())).unwrap();
        assert_eq!(
            (e.group.as_str(), e.artifact.as_str(), e.version.as_str()),
            ("org.ep", "ix", "1.0")
        );
        assert_eq!(e.extension, "jar");
        assert_eq!(e.classifier, None);
        assert_eq!(e.sha1.as_deref(), Some("abc"));
        let s = entry_of("org/ep/ix/1.0/ix-1.0-sources.jar", 1, 1, None).unwrap();
        assert_eq!(s.classifier.as_deref(), Some("sources"));
        let u = entry_of(
            "org/ep/ix/1.0-SNAPSHOT/ix-1.0-20260101.101010-3-tests.jar",
            1,
            1,
            None,
        )
        .unwrap();
        assert_eq!(u.classifier.as_deref(), Some("tests"));
        let u = entry_of(
            "org/ep/ix/1.0-SNAPSHOT/ix-1.0-20260101.101010-3.jar",
            1,
            1,
            Some(String::new()),
        )
        .unwrap();
        assert_eq!((u.classifier, u.sha1), (None, None));
        assert!(entry_of("org/ep/ix/1.0/ix-1.0.jar.sha1", 1, 1, None).is_none());
        assert!(entry_of("org/ep/ix/maven-metadata.xml", 1, 1, None).is_none());
        assert!(entry_of("readme.txt", 1, 1, None).is_none());
    }

    #[test]
    fn index_data_is_a_nexus_v1_stream() {
        let e = entry_of("org/ep/ix/1.0/ix-1.0.jar", 12, 1000, Some("ff".into())).unwrap();
        let data = index_data("k", 42, &[e]);
        assert_eq!(data[0], 1);
        assert_eq!(i64::from_be_bytes(data[1..9].try_into().unwrap()), 42);
        // descriptor: 2 fields
        assert_eq!(i32::from_be_bytes(data[9..13].try_into().unwrap()), 2);
        let text = String::from_utf8_lossy(&data);
        assert!(text.contains("NexusIndex"));
        assert!(text.contains("1.0|k"));
        assert!(text.contains("org.ep|ix|1.0|NA|jar"));
        assert!(text.contains("jar|1000|12|0|0|0|jar"));
        assert!(text.contains("allGroupsList"));
        let gz = gzip(&data).unwrap();
        let mut back = Vec::new();
        GzDecoder::new(&gz[..]).read_to_end(&mut back).unwrap();
        assert_eq!(back, data);
    }

    #[test]
    fn acknowledgement_and_properties_name_the_repository() {
        assert!(ack(&["a".into(), "b".into()]).ends_with("a, b"));
        let p = index_properties("k", "c", "t");
        assert!(p.contains("nexus.index.id=k\n"));
        assert!(p.contains("nexus.index.chain-id=c\n"));
        assert_eq!(split_keys(Some(&" a, ,b".to_string())), vec!["a", "b"]);
        assert!(split_keys(None).is_empty());
    }

    #[test]
    fn indexable_only_maven_locals() {
        let repo = |rclass: &str, pkg: &str| FmtRepo {
            id: Uuid::nil(),
            key: "r".into(),
            rclass: rclass.into(),
            package_type: pkg.into(),
            config: serde_json::json!({}),
        };
        assert!(indexable(&repo("local", "maven")));
        assert!(indexable(&repo("federated", "gradle")));
        assert!(!indexable(&repo("remote", "maven")));
        assert!(!indexable(&repo("local", "npm")));
    }

    #[tokio::test]
    async fn generate_pom_refuses_get() {
        let resp = method_not_allowed().await.unwrap_err();
        let resp = axum::response::IntoResponse::into_response(resp);
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
    }
}
