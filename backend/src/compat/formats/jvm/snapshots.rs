//! Maven snapshot naming modes (plan J3, REQ-AF-FORMATS-JVM-005).
//!
//! A maven-family local repository stores `-SNAPSHOT` files according to its
//! `snapshotVersionBehavior`:
//! - `unique` (the default): a non-unique name (`a-1.0-SNAPSHOT.jar`) is
//!   stored under a timestamped one (`a-1.0-20260101.101010-3.jar`). The
//!   files of one build (jar, pom, classifiers, checksums) share the
//!   timestamp and build number; a unique name is stored as given.
//! - `non-unique`: a timestamped name collapses onto `-SNAPSHOT`.
//! - `deployer`: names are kept as deployed and no snapshot
//!   `maven-metadata.xml` is served.
//!
//! The rename runs in [`super::MavenHooks::before_deploy`] (H10); the
//! version-level metadata itself comes from the native Maven handler.

use axum::response::{IntoResponse, Response};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::FmtRepo;

/// Files scanned in one snapshot folder when picking a build number.
const FOLDER_CAP: i64 = 10_000;

/// Checksum sidecars: they join the build of the file they describe.
const CHECKSUM_EXTS: [&str; 4] = [".sha1", ".md5", ".sha256", ".sha512"];

/// How a repository names deployed snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behavior {
    Unique,
    NonUnique,
    Deployer,
}

impl Behavior {
    /// The behavior of a repository (`unique` when unset or unknown).
    pub fn of(repo: &FmtRepo) -> Self {
        match repo
            .config
            .get("snapshotVersionBehavior")
            .and_then(|v| v.as_str())
        {
            Some("non-unique") => Self::NonUnique,
            Some("deployer") => Self::Deployer,
            _ => Self::Unique,
        }
    }
}

/// The version token of a snapshot file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Version {
    /// `-SNAPSHOT`.
    NonUnique,
    /// `-<yyyyMMdd.HHmmss>-<build>`.
    Unique { ts: String, build: u32 },
}

/// A file inside a `<base>-SNAPSHOT/` folder, split around its version token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapFile {
    /// The folder, `g/a/<base>-SNAPSHOT`.
    pub dir: String,
    /// `<artifactId>-<base>-`, the name up to the version token.
    pub stem: String,
    pub version: Version,
    /// What follows the version token: `.jar`, `-sources.jar`, `.pom.sha1`.
    pub suffix: String,
}

impl SnapFile {
    /// The path with `version` in place of the current token.
    fn with(&self, version: &Version) -> String {
        let token = match version {
            Version::NonUnique => "SNAPSHOT".to_string(),
            Version::Unique { ts, build } => format!("{ts}-{build}"),
        };
        format!("{}/{}{token}{}", self.dir, self.stem, self.suffix)
    }
}

fn is_timestamp(s: &str) -> bool {
    s.len() == 15
        && s.bytes().enumerate().all(|(i, b)| {
            if i == 8 {
                b == b'.'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// Split a repository path of a maven-2 snapshot file; `None` for anything
/// else (release paths, `maven-metadata.xml`, files of another artifact).
pub fn parse(path: &str) -> Option<SnapFile> {
    let (dir, file) = path.rsplit_once('/')?;
    let (parent, version_dir) = dir.rsplit_once('/')?;
    let artifact = parent.rsplit('/').next()?;
    let base = version_dir.strip_suffix("-SNAPSHOT")?;
    if artifact.is_empty() || base.is_empty() || file.starts_with("maven-metadata.xml") {
        return None;
    }
    let stem = format!("{artifact}-{base}-");
    let rest = file.strip_prefix(&stem)?;
    let (version, suffix) = if let Some(suffix) = rest.strip_prefix("SNAPSHOT") {
        (Version::NonUnique, suffix)
    } else {
        let (ts, after) = rest.split_once('-')?;
        if !is_timestamp(ts) {
            return None;
        }
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let build = after[..digits].parse().ok()?;
        (
            Version::Unique {
                ts: ts.into(),
                build,
            },
            &after[digits..],
        )
    };
    if !(suffix.starts_with('.') || suffix.starts_with('-')) {
        return None;
    }
    Some(SnapFile {
        dir: dir.into(),
        stem,
        version,
        suffix: suffix.into(),
    })
}

/// `path` renamed to the unique build `ts`/`build` (`None` when it is not a
/// non-unique snapshot file).
pub fn unique_name(path: &str, ts: &str, build: u32) -> Option<String> {
    let f = parse(path).filter(|f| f.version == Version::NonUnique)?;
    Some(f.with(&Version::Unique {
        ts: ts.into(),
        build,
    }))
}

/// `path` collapsed onto its `-SNAPSHOT` name (`None` when it is not a
/// timestamped snapshot file).
pub fn non_unique_name(path: &str) -> Option<String> {
    let f = parse(path).filter(|f| f.version != Version::NonUnique)?;
    Some(f.with(&Version::NonUnique))
}

/// A build already stored in the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Build {
    ts: String,
    build: u32,
    suffixes: Vec<String>,
}

/// The builds of `file`'s artifact among the folder's stored `paths`, the
/// newest (highest build number, then timestamp) last.
fn builds<'a>(file: &SnapFile, paths: impl IntoIterator<Item = &'a str>) -> Vec<Build> {
    let mut out: Vec<Build> = Vec::new();
    for f in paths.into_iter().filter_map(parse) {
        let Version::Unique { ts, build } = f.version else {
            continue;
        };
        if f.dir != file.dir || f.stem != file.stem {
            continue;
        }
        match out.iter_mut().find(|b| b.ts == ts && b.build == build) {
            Some(b) => b.suffixes.push(f.suffix),
            None => out.push(Build {
                ts,
                build,
                suffixes: vec![f.suffix],
            }),
        }
    }
    out.sort_by(|a, b| (a.build, &a.ts).cmp(&(b.build, &b.ts)));
    out
}

/// The build a non-unique deploy of `file` joins, given the folder's stored
/// `paths` and the current timestamp:
/// - a checksum joins the newest build holding the file it describes (else
///   the newest build);
/// - any other file joins the newest build unless that build already holds
///   a file with the same suffix, in which case it opens build max+1 at
///   `now`.
pub fn choose_build<'a>(
    file: &SnapFile,
    paths: impl IntoIterator<Item = &'a str>,
    now: &str,
) -> (String, u32) {
    let builds = builds(file, paths);
    let pick = |b: &Build| (b.ts.clone(), b.build);
    let fresh = || {
        let next = builds.last().map_or(1, |b| b.build + 1);
        (now.to_string(), next)
    };
    let described = CHECKSUM_EXTS
        .iter()
        .find_map(|ext| file.suffix.strip_suffix(ext));
    if let Some(target) = described {
        return builds
            .iter()
            .rev()
            .find(|b| b.suffixes.iter().any(|s| s == target))
            .or(builds.last())
            .map_or_else(fresh, pick);
    }
    match builds.last() {
        Some(b) if !b.suffixes.contains(&file.suffix) => pick(b),
        _ => fresh(),
    }
}

/// The current UTC time as a snapshot timestamp.
fn now_timestamp() -> String {
    chrono::Utc::now().format("%Y%m%d.%H%M%S").to_string()
}

/// Paths stored in the folder `dir` of a repository.
async fn folder_paths(state: &SharedState, repo: &FmtRepo, dir: &str) -> Vec<String> {
    let prefix = format!("{dir}/");
    arsenal_store::query_scalar(
        "SELECT path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
         AND starts_with(path, $2) LIMIT $3",
    )
    .bind(repo.id)
    .bind(&prefix)
    .bind(FOLDER_CAP)
    .fetch_all(&state.db)
    .await
    .unwrap_or_else(|e| {
        tracing::warn!(error = %e, repo = %repo.key, "Snapshot folder could not be listed");
        Vec::new()
    })
}

/// The path a deploy into `repo` stores `path` under.
pub async fn rewrite(state: &SharedState, repo: &FmtRepo, path: &str) -> Option<String> {
    let file = parse(path)?;
    match (Behavior::of(repo), &file.version) {
        (Behavior::NonUnique, Version::Unique { .. }) => Some(file.with(&Version::NonUnique)),
        (Behavior::Unique, Version::NonUnique) => {
            let paths = folder_paths(state, repo, &file.dir).await;
            let (ts, build) =
                choose_build(&file, paths.iter().map(String::as_str), &now_timestamp());
            Some(file.with(&Version::Unique { ts, build }))
        }
        _ => None,
    }
}

/// Whether `path` is the version-level metadata of a snapshot folder.
pub fn is_snapshot_metadata(path: &str) -> bool {
    path.strip_suffix("/maven-metadata.xml")
        .and_then(|dir| dir.rsplit('/').next())
        .is_some_and(|v| v.len() > "-SNAPSHOT".len() && v.ends_with("-SNAPSHOT"))
}

/// A `deployer` repository generates no snapshot metadata.
pub fn read_refusal(repo: &FmtRepo, path: &str) -> Option<Response> {
    (Behavior::of(repo) == Behavior::Deployer && is_snapshot_metadata(path)).then(|| {
        ArtifactoryError::not_found(format!("Could not find resource {path}")).into_response()
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use uuid::Uuid;

    const DIR: &str = "org/ep/snap/1.0-SNAPSHOT";

    fn p(name: &str) -> String {
        format!("{DIR}/{name}")
    }

    fn repo(behavior: Option<&str>) -> FmtRepo {
        let config = match behavior {
            Some(b) => serde_json::json!({ "snapshotVersionBehavior": b }),
            None => serde_json::json!({}),
        };
        FmtRepo {
            id: Uuid::nil(),
            key: "r".into(),
            rclass: "local".into(),
            package_type: "maven".into(),
            config,
        }
    }

    #[test]
    fn parses_both_name_forms() {
        let f = parse(&p("snap-1.0-SNAPSHOT-sources.jar")).unwrap();
        assert_eq!(f.version, Version::NonUnique);
        assert_eq!(f.suffix, "-sources.jar");
        assert_eq!(f.stem, "snap-1.0-");
        let f = parse(&p("snap-1.0-20260101.101010-12.pom.sha1")).unwrap();
        assert_eq!(
            f.version,
            Version::Unique {
                ts: "20260101.101010".into(),
                build: 12
            }
        );
        assert_eq!(f.suffix, ".pom.sha1");
    }

    #[test]
    fn ignores_what_is_not_a_snapshot_file() {
        for path in [
            "org/ep/snap/1.0/snap-1.0.jar",
            &p("maven-metadata.xml"),
            &p("maven-metadata.xml.sha1"),
            &p("other-1.0-SNAPSHOT.jar"),
            &p("snap-1.0-2026.jar"),
            &p("snap-1.0-SNAPSHOTX.jar"),
            &p("snap-1.0-20260101.101010-x.jar"),
            "snap-1.0-SNAPSHOT.jar",
            "1.0-SNAPSHOT/snap-1.0-SNAPSHOT.jar",
        ] {
            assert_eq!(parse(path), None, "{path}");
        }
    }

    #[test]
    fn renames_between_the_forms() {
        assert_eq!(
            unique_name(&p("snap-1.0-SNAPSHOT.jar"), "20261123.101010", 3).as_deref(),
            Some(p("snap-1.0-20261123.101010-3.jar").as_str())
        );
        assert_eq!(
            unique_name(&p("snap-1.0-20261123.101010-3.jar"), "x", 1),
            None
        );
        assert_eq!(
            non_unique_name(&p("snap-1.0-20260101.101010-1-tests.jar")).as_deref(),
            Some(p("snap-1.0-SNAPSHOT-tests.jar").as_str())
        );
        assert_eq!(non_unique_name(&p("snap-1.0-SNAPSHOT.jar")), None);
    }

    #[test]
    fn a_first_deploy_opens_build_one() {
        let f = parse(&p("snap-1.0-SNAPSHOT.jar")).unwrap();
        assert_eq!(
            choose_build(&f, [], "20261123.000000"),
            ("20261123.000000".into(), 1)
        );
    }

    #[test]
    fn files_of_one_build_share_its_number() {
        let stored = [p("snap-1.0-20261120.101010-4.jar"), p("unrelated.txt")];
        let stored = stored.iter().map(String::as_str);
        let pom = parse(&p("snap-1.0-SNAPSHOT.pom")).unwrap();
        assert_eq!(
            choose_build(&pom, stored.clone(), "20261123.000000"),
            ("20261120.101010".into(), 4)
        );
        let jar = parse(&p("snap-1.0-SNAPSHOT.jar")).unwrap();
        assert_eq!(
            choose_build(&jar, stored, "20261123.000000"),
            ("20261123.000000".into(), 5)
        );
    }

    #[test]
    fn the_newest_build_wins_on_number_then_time() {
        let stored = [
            p("snap-1.0-20261120.101010-1.jar"),
            p("snap-1.0-20260101.101010-1.jar"),
            p("snap-1.0-20250101.101010-2.jar"),
            p("snap-1.0-20250101.101010-2.pom"),
        ];
        let jar = parse(&p("snap-1.0-SNAPSHOT-sources.jar")).unwrap();
        assert_eq!(
            choose_build(&jar, stored.iter().map(String::as_str), "now"),
            ("20250101.101010".into(), 2)
        );
        let stored = &stored[..2];
        let pom = parse(&p("snap-1.0-SNAPSHOT.pom")).unwrap();
        assert_eq!(
            choose_build(&pom, stored.iter().map(String::as_str), "now"),
            ("20261120.101010".into(), 1)
        );
    }

    #[test]
    fn a_checksum_joins_the_build_of_its_file() {
        let stored = [
            p("snap-1.0-20261120.101010-1.jar"),
            p("snap-1.0-20261121.101010-2.pom"),
        ];
        let sha = parse(&p("snap-1.0-SNAPSHOT.jar.sha1")).unwrap();
        assert_eq!(
            choose_build(&sha, stored.iter().map(String::as_str), "now"),
            ("20261120.101010".into(), 1)
        );
        let md5 = parse(&p("snap-1.0-SNAPSHOT-tests.jar.md5")).unwrap();
        assert_eq!(
            choose_build(&md5, stored.iter().map(String::as_str), "now"),
            ("20261121.101010".into(), 2)
        );
        assert_eq!(choose_build(&md5, [], "now"), ("now".into(), 1));
    }

    #[test]
    fn behavior_defaults_to_unique() {
        assert_eq!(Behavior::of(&repo(None)), Behavior::Unique);
        assert_eq!(Behavior::of(&repo(Some("bogus"))), Behavior::Unique);
        assert_eq!(Behavior::of(&repo(Some("non-unique"))), Behavior::NonUnique);
        assert_eq!(Behavior::of(&repo(Some("deployer"))), Behavior::Deployer);
    }

    #[test]
    fn snapshot_metadata_paths() {
        assert!(is_snapshot_metadata(&p("maven-metadata.xml")));
        assert!(!is_snapshot_metadata("org/ep/snap/maven-metadata.xml"));
        assert!(!is_snapshot_metadata("org/ep/snap/1.0/maven-metadata.xml"));
        assert!(!is_snapshot_metadata("-SNAPSHOT/maven-metadata.xml"));
        assert!(!is_snapshot_metadata(&p("snap-1.0-SNAPSHOT.jar")));
    }

    #[test]
    fn only_deployer_refuses_snapshot_metadata() {
        let meta = p("maven-metadata.xml");
        let refusal = read_refusal(&repo(Some("deployer")), &meta).unwrap();
        assert_eq!(refusal.status(), StatusCode::NOT_FOUND);
        assert!(read_refusal(&repo(Some("deployer")), "org/ep/snap/maven-metadata.xml").is_none());
        assert!(read_refusal(&repo(None), &meta).is_none());
        assert!(read_refusal(&repo(Some("non-unique")), &meta).is_none());
    }

    #[tokio::test]
    async fn rewrite_needs_no_folder_lookup_outside_unique() {
        let state = crate::compat::tests::test_state();
        let nu = repo(Some("non-unique"));
        assert_eq!(
            rewrite(&state, &nu, &p("snap-1.0-20260101.101010-1.jar")).await,
            Some(p("snap-1.0-SNAPSHOT.jar"))
        );
        assert_eq!(
            rewrite(&state, &nu, &p("snap-1.0-SNAPSHOT.jar")).await,
            None
        );
        let dep = repo(Some("deployer"));
        assert_eq!(
            rewrite(&state, &dep, &p("snap-1.0-SNAPSHOT.jar")).await,
            None
        );
        let unique = repo(None);
        assert_eq!(
            rewrite(&state, &unique, &p("snap-1.0-20260101.101010-1.jar")).await,
            None
        );
        assert_eq!(
            rewrite(&state, &unique, "org/ep/snap/1.0/snap-1.0.jar").await,
            None
        );
    }
}
