//! `POST api/search/buildArtifacts` and `POST api/archive/buildArtifacts`
//! (plan 5.6, REQ-AF-BUILDS-012, REQ-AF-SEARCH-032).
//!
//! Both pick one run of a build (a number, `LATEST`, or the latest run that
//! carries a `buildStatus`), find the readable files its artifacts point to
//! (by checksum, confined to `originalDeploymentRepo` when recorded), keep
//! those an optional `mappings[{input}]` regex accepts and an optional
//! `repos` list holds. The search lists their `downloadUri`s; the archive
//! returns them as a zip under their repository paths.

use std::collections::BTreeSet;
use std::io::Write;

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    Extension,
};
use futures::StreamExt;
use regex::Regex;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::storage::StorageLocation;

use super::access_tokens::presented_secret;
use super::auth::{CompatAuthState, CompatUser};
use super::builds::{self, StoredRun};
use super::error::ArtifactoryError;
use super::items::{full_path, ItemFilter};
use super::search::{results, ApiResult, Ctx};

/// How many build artifacts one request resolves at most.
const MAX_ARTIFACTS: usize = 1000;
/// The largest archive this instance assembles in memory (1 GiB).
const MAX_ARCHIVE_BYTES: i64 = 1 << 30;

/// Which run of the build a request names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    /// A literal build number.
    Number(String),
    /// `LATEST`: the newest run.
    Latest,
    /// The newest run with a promotion to this status.
    Status(String),
}

/// One `mappings[]` entry: `input` regex, optional `output` replacement.
#[derive(Debug, Clone)]
pub struct Mapping {
    pub input: Regex,
    pub output: Option<String>,
}

/// A parsed request body.
#[derive(Debug, Clone)]
pub struct Request {
    pub name: String,
    pub selector: Selector,
    pub repos: Vec<String>,
    pub mappings: Vec<Mapping>,
    pub archive_type: Option<String>,
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Parse the body: `buildName` is mandatory, `buildNumber` and
/// `buildStatus` exclude each other, one of them is required.
pub fn parse(body: &[u8]) -> Result<Request, String> {
    let req: Value =
        serde_json::from_slice(body).map_err(|e| format!("Invalid request body: {e}"))?;
    let name = text_of(&req["buildName"]).ok_or("Build name is mandatory")?;
    let number = text_of(&req["buildNumber"]);
    let status = text_of(&req["buildStatus"]);
    let selector = match (number, status) {
        (Some(_), Some(_)) => {
            return Err("Build number and build status cannot be specified together".into())
        }
        (Some(n), None) if n.eq_ignore_ascii_case("LATEST") => Selector::Latest,
        (Some(n), None) => Selector::Number(n),
        (None, Some(s)) => Selector::Status(s),
        (None, None) => return Err("Build number or build status is mandatory".into()),
    };
    let repos = req["repos"]
        .as_array()
        .map(|a| a.iter().filter_map(text_of).collect())
        .unwrap_or_default();
    let mut mappings = Vec::new();
    for m in req["mappings"].as_array().into_iter().flatten() {
        let Some(input) = text_of(&m["input"]) else {
            continue;
        };
        let input = Regex::new(&format!("^(?:{input})$"))
            .map_err(|e| format!("Invalid mapping input '{input}': {e}"))?;
        mappings.push(Mapping {
            input,
            output: text_of(&m["output"]),
        });
    }
    Ok(Request {
        name,
        selector,
        repos,
        mappings,
        archive_type: text_of(&req["archiveType"]),
    })
}

/// Whether `run` carries a promotion to `status` (case-insensitive).
pub fn has_status(run: &Value, status: &str) -> bool {
    run["statuses"].as_array().is_some_and(|s| {
        s.iter().any(|e| {
            e["status"]
                .as_str()
                .is_some_and(|x| x.eq_ignore_ascii_case(status))
        })
    })
}

/// The run `selector` names among `runs` (newest first).
pub(crate) fn pick<'r>(runs: &'r [StoredRun], selector: &Selector) -> Option<&'r StoredRun> {
    match selector {
        Selector::Latest => runs.first(),
        Selector::Number(n) => runs.iter().find(|r| &r.number == n),
        Selector::Status(s) => runs.iter().find(|r| has_status(&r.body, s)),
    }
}

/// The archive entry name of `repo`/`path` under `mappings`: `None` when
/// mappings are given and none accepts it (matched against the path, then
/// `repo/path`); a matching `output` renames the entry.
pub fn mapped(mappings: &[Mapping], repo: &str, path: &str) -> Option<String> {
    if mappings.is_empty() {
        return safe_entry(path).then(|| path.to_string());
    }
    let qualified = format!("{repo}/{path}");
    mappings
        .iter()
        .find_map(|m| {
            let subject = [path, qualified.as_str()]
                .into_iter()
                .find(|s| m.input.is_match(s))?;
            Some(match &m.output {
                Some(out) => m.input.replace(subject, out.as_str()).into_owned(),
                None => path.to_string(),
            })
        })
        .filter(|entry| safe_entry(entry))
}

/// Whether `entry` is a relative zip entry name that stays inside the
/// archive's root: no absolute path, no `..` segment, no backslash
/// (minor finding of the wave-core review; an `output` mapping renames
/// entries freely).
fn safe_entry(entry: &str) -> bool {
    !entry.is_empty()
        && !entry.starts_with('/')
        && !entry.contains('\\')
        && entry.split('/').all(|seg| seg != "..")
}

/// The `404` of a request that resolves no artifact.
pub fn not_found(req: &Request) -> ArtifactoryError {
    let which = match &req.selector {
        Selector::Number(n) => format!("number '{n}'"),
        Selector::Latest => "number 'LATEST'".to_string(),
        Selector::Status(s) => format!("status '{s}'"),
    };
    ArtifactoryError::not_found(format!(
        "Could not find any build artifacts for build '{}' {which}.",
        req.name
    ))
}

/// One resolved file.
struct Found {
    repo: String,
    repo_id: Uuid,
    path: String,
    entry: String,
}

async fn resolve(ctx: &Ctx<'_>, req: &Request, secret: Option<String>) -> ApiResult<Vec<Found>> {
    let viewer = builds::viewer(ctx.state, ctx.auth, ctx.user, secret)
        .await
        .map_err(|_| not_found(req))?;
    let runs = builds::visible_runs(ctx.state, &viewer, &req.name, None)
        .await
        .map_err(|_| not_found(req))?;
    let Some(run) = pick(&runs, &req.selector) else {
        return Err(not_found(req));
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for a in builds::artifacts(&run.body).into_iter().take(MAX_ARTIFACTS) {
        let filter = ItemFilter {
            sha1: a.sha1.clone(),
            sha256: a.sha1.is_none().then(|| a.sha256.clone()).flatten(),
            ..Default::default()
        };
        if filter.sha1.is_none() && filter.sha256.is_none() {
            continue;
        }
        for i in ctx.items(&req.repos, &filter, false).await? {
            if a.repo.as_deref().is_some_and(|r| r != i.item.repo) {
                continue;
            }
            let path = full_path(&i.item);
            let Some(entry) = mapped(&req.mappings, &i.item.repo, &path) else {
                continue;
            };
            if seen.insert((i.item.repo.clone(), path.clone())) {
                out.push(Found {
                    repo: i.item.repo.clone(),
                    repo_id: i.repo_id,
                    path,
                    entry,
                });
            }
        }
    }
    if out.is_empty() {
        return Err(not_found(req));
    }
    Ok(out)
}

/// `POST api/search/buildArtifacts`.
pub async fn search(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let req = parse(&body).map_err(ArtifactoryError::bad_request)?;
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let found = resolve(&ctx, &req, presented_secret(&headers)).await?;
    let rows = found
        .iter()
        .map(|f| {
            let mut row = Map::new();
            row.insert(
                "downloadUri".into(),
                json!(format!("{}/{}/{}", ctx.base, f.repo, f.path)),
            );
            row
        })
        .collect();
    Ok(results(rows))
}

/// `POST api/archive/buildArtifacts`: the resolved files as a zip.
pub async fn archive(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let req = parse(&body).map_err(ArtifactoryError::bad_request)?;
    let kind = req.archive_type.as_deref().unwrap_or("zip");
    if !kind.eq_ignore_ascii_case("zip") {
        return Err(ArtifactoryError::bad_request(format!(
            "Unsupported archive type: '{kind}'. Supported: zip"
        )));
    }
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let found = resolve(&ctx, &req, presented_secret(&headers)).await?;
    let zip = assemble(&state, &found).await?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}.zip\"", req.name.replace('"', "")),
            ),
        ],
        Body::from(zip),
    )
        .into_response())
}

#[derive(arsenal_store::FromRow)]
struct Blob {
    storage_key: String,
    size_bytes: i64,
    backend: String,
    storage_path: String,
}

fn internal(e: impl std::fmt::Display) -> ArtifactoryError {
    ArtifactoryError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("Could not build the archive: {e}"),
    )
}

async fn assemble(state: &SharedState, found: &[Found]) -> ApiResult<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    let mut total: i64 = 0;
    let mut entries = BTreeSet::new();
    for f in found {
        if !entries.insert(f.entry.clone()) {
            continue;
        }
        let blob: Option<Blob> = arsenal_store::query_as(
            "SELECT a.storage_key, a.size_bytes, r.storage_backend AS backend, r.storage_path \
             FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
             WHERE a.repository_id = $1 AND a.path = $2 AND a.is_deleted = false",
        )
        .bind(f.repo_id)
        .bind(&f.path)
        .fetch_optional(&state.db)
        .await
        .map_err(internal)?;
        let Some(blob) = blob else { continue };
        total += blob.size_bytes;
        if total > MAX_ARCHIVE_BYTES {
            return Err(ArtifactoryError::bad_request(
                "The build artifacts exceed the archive size limit",
            ));
        }
        let storage = state
            .storage_registry
            .backend_for(&StorageLocation {
                backend: blob.backend,
                path: blob.storage_path,
            })
            .map_err(internal)?;
        let mut stream = storage
            .get_stream(&blob.storage_key)
            .await
            .map_err(internal)?;
        zip.start_file(f.entry.as_str(), options)
            .map_err(internal)?;
        while let Some(chunk) = stream.next().await {
            zip.write_all(&chunk.map_err(internal)?).map_err(internal)?;
        }
    }
    Ok(zip.finish().map_err(internal)?.into_inner())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn run(number: &str, statuses: &[&str]) -> StoredRun {
        StoredRun {
            number: number.into(),
            started: Utc.timestamp_opt(0, 0).unwrap(),
            body: json!({"statuses": statuses.iter().map(|s| json!({"status": s})).collect::<Vec<_>>()}),
            owner: None,
        }
    }

    #[test]
    fn parse_selectors_and_conflicts() {
        let p = |v: Value| parse(v.to_string().as_bytes());
        assert_eq!(
            p(json!({"buildName":"b","buildNumber":"LATEST"}))
                .unwrap()
                .selector,
            Selector::Latest
        );
        assert_eq!(
            p(json!({"buildName":"b","buildNumber":7}))
                .unwrap()
                .selector,
            Selector::Number("7".into())
        );
        assert_eq!(
            p(json!({"buildName":"b","buildStatus":"Released"}))
                .unwrap()
                .selector,
            Selector::Status("Released".into())
        );
        assert!(p(json!({"buildName":"b","buildNumber":"1","buildStatus":"R"})).is_err());
        assert!(p(json!({"buildName":"b"})).is_err());
        assert!(p(json!({"buildNumber":"1"})).is_err());
        assert!(parse(b"{").is_err());
        assert!(p(json!({"buildName":"b","buildNumber":"1","mappings":[{"input":"("}]})).is_err());
        let r = p(json!({"buildName":"b","buildNumber":"1","repos":["x","y"],
            "mappings":[{"input":"a/(.+)","output":"z/$1"},{}],"archiveType":"zip"}))
        .unwrap();
        assert_eq!(r.repos, vec!["x", "y"]);
        assert_eq!(r.mappings.len(), 1);
        assert_eq!(r.archive_type.as_deref(), Some("zip"));
    }

    #[test]
    fn pick_by_number_latest_and_status() {
        let runs = vec![
            run("3", &[]),
            run("2", &["Released"]),
            run("1", &["released"]),
        ];
        assert_eq!(pick(&runs, &Selector::Latest).unwrap().number, "3");
        assert_eq!(
            pick(&runs, &Selector::Number("1".into())).unwrap().number,
            "1"
        );
        assert!(pick(&runs, &Selector::Number("9".into())).is_none());
        assert_eq!(
            pick(&runs, &Selector::Status("Released".into()))
                .unwrap()
                .number,
            "2"
        );
        assert!(pick(&runs, &Selector::Status("Nope".into())).is_none());
        assert!(pick(&[], &Selector::Latest).is_none());
    }

    #[test]
    fn mappings_filter_and_rename() {
        let req = parse(
            json!({"buildName":"b","buildNumber":"1",
                "mappings":[{"input":"b/1/(.+)"},{"input":"r2/c/(.+)","output":"out/$1"}]})
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(mapped(&[], "r", "x/y").as_deref(), Some("x/y"));
        assert_eq!(mapped(&[], "r", "../x"), None);
        assert!(!safe_entry("/etc/x") && !safe_entry("a/../../b") && !safe_entry("a\\b"));
        assert!(safe_entry("a/..b/c"));
        assert_eq!(
            mapped(&req.mappings, "r", "b/1/a.txt").as_deref(),
            Some("b/1/a.txt")
        );
        assert_eq!(mapped(&req.mappings, "r", "b/2/a.txt"), None);
        assert_eq!(
            mapped(&req.mappings, "r2", "c/d.txt").as_deref(),
            Some("out/d.txt")
        );
    }

    #[test]
    fn not_found_names_the_selector() {
        let mut req = parse(br#"{"buildName":"b","buildNumber":"1"}"#).unwrap();
        let msg = |r: &Request| not_found(r).body()["errors"][0]["message"].clone();
        assert_eq!(
            msg(&req),
            "Could not find any build artifacts for build 'b' number '1'."
        );
        assert_eq!(not_found(&req).status, StatusCode::NOT_FOUND);
        req.selector = Selector::Status("Released".into());
        assert!(msg(&req).as_str().unwrap().contains("status 'Released'"));
        req.selector = Selector::Latest;
        assert!(msg(&req).as_str().unwrap().contains("LATEST"));
    }
}
