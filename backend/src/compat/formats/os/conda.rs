//! Conda (plan O5): per-folder `repodata.json` / `current_repodata.json`
//! for locals, `conda.*` properties and the `api/conda/<key>/...` reads.
//!
//! A `.tar.bz2` / `.conda` deployed to `<subdir>/` or `<channel>/<subdir>/`
//! of a local (or federated) repository is parsed after the deploy
//! ([`CondaHooks`]): the native extractor reads `info/index.json` (and the
//! rest of `info/`), and the native metadata document goes into
//! `artifact_metadata` (format `conda`), so native virtual merges see the
//! package like one uploaded through the native API. The item gets
//! `conda.name` and `conda.version`.
//!
//! The index queue then rewrites the folder's `repodata.json` and
//! `current_repodata.json` (generated files, entries from the native
//! builder, `info.subdir` = the folder's last segment). `api/conda/<key>/`
//! reads of a hosted repository are answered from storage, like the plain
//! repository path. Sharded repodata is off: its index and shards answer
//! `404` on every class, so clients fall back to `repodata.json`. Remotes
//! and virtuals are otherwise native.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::Method;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};

use crate::api::handlers::conda as native;
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::lang::{content_uri, stored};
use crate::formats::conda_native::CondaNativeHandler;
use crate::services::conda_identity::{self, CondaIdentity};

use super::debian::hosted;

pub const REPODATA: &str = "repodata.json";
pub const CURRENT_REPODATA: &str = "current_repodata.json";

/// The coordinates of a parsed package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coords {
    pub name: String,
    pub version: String,
    pub build: String,
}

/// `(folder, file)` of a path (`""` = the repository root).
pub fn split(path: &str) -> (&str, &str) {
    let path = path.trim_matches('/');
    path.rsplit_once('/').unwrap_or(("", path))
}

/// A package the index lists: a conda file inside a (sub)dir folder.
pub fn is_package(path: &str) -> bool {
    let (folder, file) = split(path);
    !folder.is_empty() && native::is_conda_package(file)
}

/// The conda subdir of a folder (`main/linux-64` → `linux-64`).
pub fn subdir_of(folder: &str) -> &str {
    folder.rsplit('/').next().unwrap_or(folder)
}

/// Sharded repodata (CEP-16): the shard index and the shards themselves.
pub fn is_shard_path(rest: &str) -> bool {
    let rest = rest.trim_matches('/');
    let (folder, file) = split(rest);
    file == "repodata_shards.msgpack.zst"
        || (subdir_of(folder) == "shards" && file.ends_with(".msgpack.zst"))
        || (!folder.is_empty()
            && file.len() == 64 + ".msgpack.zst".len()
            && file.ends_with(".msgpack.zst")
            && file[..64].bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The coordinates of a package: `info/index.json` first, the file name
/// (`<name>-<version>-<build>`) for anything it lacks.
pub fn coords(file: &str, extracted: Option<&Value>) -> Option<Coords> {
    let from_name = CondaNativeHandler::parse_package_filename(file).ok();
    let pick = |key: &str, fallback: Option<&String>| {
        extracted
            .and_then(|m| m.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| fallback.cloned())
    };
    let c = Coords {
        name: pick("name", from_name.as_ref().map(|t| &t.0))?,
        version: pick("version", from_name.as_ref().map(|t| &t.1))?,
        build: pick("build", from_name.as_ref().map(|t| &t.2)).unwrap_or_else(|| "0".into()),
    };
    Some(c)
}

/// The `conda.*` properties.
pub fn properties(c: &Coords) -> Properties {
    vec![
        ("conda.name".to_string(), vec![c.name.clone()]),
        ("conda.version".to_string(), vec![c.version.clone()]),
    ]
}

/// The native `artifact_metadata` document of a package stored at `path`.
pub fn metadata(repo_key: &str, path: &str, data: &[u8]) -> Option<(Coords, Value)> {
    use md5::{Digest, Md5};
    let (folder, file) = split(path);
    let subdir = subdir_of(folder);
    let extracted = native::extract_conda_metadata(data, file);
    let c = coords(file, extracted.as_ref())?;
    let identity = CondaIdentity::resolve(
        native::conda_identity_input(
            &c.name,
            &c.version,
            &c.build,
            subdir,
            file,
            repo_key,
            extracted.as_ref(),
        ),
        conda_identity::process_alias_map(),
    );
    let doc = native::build_conda_metadata(
        &c.name,
        &c.version,
        &c.build,
        subdir,
        native::conda_package_format(file),
        &hex::encode(Md5::digest(data)),
        extracted.as_ref(),
        identity.to_document(),
    );
    Some((c, doc))
}

/// `repodata.json` and `current_repodata.json` of one folder from its
/// packages (newest first). `current_repodata.json` keeps the newest record
/// of each name.
pub(crate) fn repodata_docs(folder: &str, packages: &[native::CondaArtifact]) -> (Value, Value) {
    let subdir = subdir_of(folder);
    let doc = |latest_only: bool| {
        let mut seen = BTreeSet::new();
        let (mut v1, mut v2) = (Map::new(), Map::new());
        for a in packages {
            let file = split(&a.path).1;
            if !native::is_conda_package(file) {
                continue;
            }
            let entry = native::build_artifact_entry(a, file, subdir);
            let name = entry["name"].as_str().unwrap_or_default().to_string();
            if latest_only && !seen.insert(name) {
                continue;
            }
            if native::is_conda_v2(file) {
                v2.insert(file.to_string(), entry);
            } else {
                v1.insert(file.to_string(), entry);
            }
        }
        json!({
            "info": { "subdir": subdir },
            "packages": v1,
            "packages.conda": v2,
            "removed": [],
            "repodata_version": 1,
        })
    };
    (doc(false), doc(true))
}

fn child(folder: &str, file: &str) -> String {
    format!("{folder}/{file}")
}

// ---------------------------------------------------------------- local ----

/// Parse the package stored at `path`, record its metadata and properties.
async fn record(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Some((c, doc)) = metadata(&repo.key, path, &bytes) else {
        return Ok(false);
    };
    store::merge_metadata(state, repo.id, path, "conda", &doc).await?;
    props::set(state, &repo.key, path, &properties(&c)).await?;
    Ok(true)
}

type Row = (
    uuid::Uuid,
    String,
    String,
    Option<String>,
    i64,
    String,
    String,
    Option<Value>,
    chrono::DateTime<chrono::Utc>,
);

/// Rewrite the repodata of one folder (`Some`) or of every folder (`None`).
async fn build_local(
    state: &SharedState,
    repo: &FmtRepo,
    scope: Option<&str>,
) -> Result<(), String> {
    let in_scope = |p: &str| is_package(p) && scope.is_none_or(|s| split(p).0 == s);
    let rows: Vec<Row> = arsenal_store::query_as(
        "SELECT a.id, a.path, a.name, a.version, a.size_bytes, a.checksum_sha256, \
                a.storage_key, m.metadata, a.created_at \
         FROM artifacts a LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false \
           AND (a.path LIKE '%.tar.bz2' OR a.path LIKE '%.conda') \
         ORDER BY a.created_at DESC, a.path",
    )
    .bind(repo.id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let mut folders: BTreeMap<String, Vec<native::CondaArtifact>> = BTreeMap::new();
    for row in rows.into_iter().filter(|r| in_scope(&r.1)) {
        let (id, path, name, version, size_bytes, checksum_sha256, storage_key, meta, at) = row;
        let mut meta = meta.filter(|m| m.get("subdir").is_some());
        if meta.is_none() {
            if record(state, repo, &path).await.unwrap_or(false) {
                meta = arsenal_store::query_scalar(
                    "SELECT metadata FROM artifact_metadata WHERE artifact_id = $1",
                )
                .bind(id)
                .fetch_optional(&state.db)
                .await
                .map_err(|e| e.to_string())?;
            } else {
                continue;
            }
        }
        folders
            .entry(split(&path).0.to_string())
            .or_default()
            .push(native::CondaArtifact {
                id,
                path,
                name,
                version,
                size_bytes,
                checksum_sha256,
                storage_key,
                metadata: meta,
                indexed_at: Some(at),
            });
    }
    let mut keep = BTreeSet::new();
    for (folder, packages) in &folders {
        let (all, current) = repodata_docs(folder, packages);
        for (name, doc) in [(REPODATA, all), (CURRENT_REPODATA, current)] {
            let path = child(folder, name);
            let data = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
            store::write(
                state,
                &repo.key,
                &path,
                Bytes::from(data),
                "application/json",
            )
            .await?;
            keep.insert(path);
        }
    }
    let prefix = scope.map(|s| format!("{s}/")).unwrap_or_default();
    let generated: Vec<String> = props::generated_under(state, repo.id, &prefix)
        .await?
        .into_iter()
        .filter(|g| scope.is_none_or(|s| split(g).0 == s))
        .collect();
    let keep: Vec<String> = keep.into_iter().collect();
    for path in store::stale(&generated, &keep) {
        store::remove(state, &repo.key, path).await?;
    }
    Ok(())
}

// ------------------------------------------------------------------ api ----

/// Answer an `api/conda/<key>/...` request this module owns; `Err` hands it
/// on (reindex calls, native routes).
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    if let Some(route) = service_route(request.method(), rest) {
        return Ok(service(state, key, route, request).await);
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return Err(Box::new(request));
    }
    if is_shard_path(rest) {
        return Ok(ArtifactoryError::not_found("Not Found").into_response());
    }
    let rest = rest.trim_matches('/');
    if !rest.contains('/') {
        return Err(Box::new(request));
    }
    match hooks::repo(state, key).await {
        Some(r) if r.package_type == "conda" && hosted(&r.rclass) => {
            Ok(stored(request, &content_uri(key, rest)).await)
        }
        _ => Err(Box::new(request)),
    }
}

/// A channel service route (OS-031).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceRoute {
    /// `GET ping`.
    Ping,
    /// `POST <channel>/create` (the channel may be nested).
    Create(String),
}

/// The service route `rest` names, if any.
pub fn service_route(method: &Method, rest: &str) -> Option<ServiceRoute> {
    let rest = rest.trim_matches('/');
    if rest == "ping" && matches!(*method, Method::GET | Method::HEAD) {
        return Some(ServiceRoute::Ping);
    }
    let channel = rest.strip_suffix("/create")?;
    (*method == Method::POST
        && !channel.is_empty()
        && channel
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != ".." && !s.contains('\\')))
    .then(|| ServiceRoute::Create(channel.to_string()))
}

/// Answer a channel service route: `404` unless `key` is a Conda
/// repository, `401` anonymous.
async fn service(
    state: &SharedState,
    key: &str,
    route: ServiceRoute,
    request: Request,
) -> Response {
    let not_found = || ArtifactoryError::not_found("Not Found").into_response();
    let repo = match hooks::repo(state, key).await {
        Some(r) if r.package_type == "conda" => r,
        _ => return not_found(),
    };
    let (action, path) = match &route {
        ServiceRoute::Ping => ("read", String::new()),
        ServiceRoute::Create(channel) => ("write", child(&format!("{channel}/noarch"), REPODATA)),
    };
    match crate::compat::formats::authz::permit(request.headers(), key, action, &path, not_found)
        .await
    {
        Ok(p) if p.user_id.is_none() => {
            return ArtifactoryError::unauthorized("Unauthorized").into_response()
        }
        Ok(_) => {}
        Err(resp) => return resp,
    }
    match route {
        ServiceRoute::Ping => axum::http::StatusCode::OK.into_response(),
        ServiceRoute::Create(channel) => {
            if !hosted(&repo.rclass) {
                return ArtifactoryError::bad_request(
                    "Channels can only be created in a local Conda repository",
                )
                .into_response();
            }
            let folder = format!("{channel}/noarch");
            let path = child(&folder, REPODATA);
            match store::read(state, key, &path).await {
                Ok(Some(_)) => {
                    return ArtifactoryError::new(
                        axum::http::StatusCode::CONFLICT,
                        format!("Channel {key}:{channel} already exists"),
                    )
                    .into_response()
                }
                Ok(None) => {}
                Err(e) => {
                    return ArtifactoryError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e)
                        .into_response()
                }
            }
            let (empty, _) = repodata_docs(&folder, &[]);
            let bytes = Bytes::from(serde_json::to_vec(&empty).unwrap_or_default());
            if let Err(resp) =
                crate::compat::formats::lang::deploy_bytes(request.headers(), key, &path, bytes)
                    .await
            {
                return resp;
            }
            (
                axum::http::StatusCode::CREATED,
                [(axum::http::header::CONTENT_TYPE, "text/plain")],
                format!("Channel {key}:{channel} was created successfully"),
            )
                .into_response()
        }
    }
}

// ---------------------------------------------------------------- hooks ----

/// Whole-repository scope marker; a folder scope is the folder path.
const ALL: &str = "";

/// Hooks of `conda` repositories.
pub struct CondaHooks;

#[async_trait]
impl FormatHooks for CondaHooks {
    async fn after_deploy(&self, state: &SharedState, repo: &FmtRepo, path: &str, _: &Declared) {
        if !hosted(&repo.rclass) || !is_package(path) {
            return;
        }
        if let Err(e) = record(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Conda package not parsed");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        if is_package(path) {
            return Some(split(path).0.to_string());
        }
        // A deleted folder: rebuild everything.
        let (_, last) = split(path);
        (!last.contains('.')).then(|| ALL.to_string())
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
        build_local(state, repo, (scope != ALL).then_some(scope)).await
    }

    async fn before_read(
        &self,
        _state: &SharedState,
        _repo: &FmtRepo,
        _method: &Method,
        path: &str,
    ) -> Option<Response> {
        is_shard_path(path).then(|| ArtifactoryError::not_found("Not Found").into_response())
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn tbz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let bz = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
        let mut t = tar::Builder::new(bz);
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            t.append_data(&mut h, name, *data).unwrap();
        }
        t.into_inner().unwrap().finish().unwrap()
    }

    fn pkg(name: &str, version: &str, subdir: &str) -> Vec<u8> {
        let idx = json!({"name": name, "version": version, "build": "0", "build_number": 0,
            "depends": ["python"], "subdir": subdir, "license": "MIT"});
        tbz(&[
            ("info/index.json", idx.to_string().as_bytes()),
            ("info/files", b"share/ep.txt\n"),
            ("share/ep.txt", b"ep\n"),
        ])
    }

    fn artifact(path: &str, data: &[u8]) -> native::CondaArtifact {
        let (_, doc) = metadata("k", path, data).unwrap();
        native::CondaArtifact {
            id: Uuid::nil(),
            path: path.into(),
            name: split(path).1.into(),
            version: None,
            size_bytes: data.len() as i64,
            checksum_sha256: "ab".repeat(32),
            storage_key: String::new(),
            metadata: Some(doc),
            indexed_at: None,
        }
    }

    #[test]
    fn service_routes() {
        assert_eq!(
            service_route(&Method::GET, "ping"),
            Some(ServiceRoute::Ping)
        );
        assert_eq!(service_route(&Method::POST, "ping"), None);
        assert_eq!(
            service_route(&Method::POST, "a/b/create"),
            Some(ServiceRoute::Create("a/b".into()))
        );
        assert_eq!(
            service_route(&Method::POST, "/epchan/create/"),
            Some(ServiceRoute::Create("epchan".into()))
        );
        assert_eq!(service_route(&Method::GET, "epchan/create"), None);
        assert_eq!(service_route(&Method::POST, "create"), None);
        assert_eq!(service_route(&Method::POST, "a/../create"), None);
        let (empty, _) = repodata_docs("a/b/noarch", &[]);
        assert_eq!(empty["info"]["subdir"], "noarch");
        assert_eq!(empty["packages"], json!({}));
        assert_eq!(empty["packages.conda"], json!({}));
    }

    #[test]
    fn paths() {
        assert!(is_package("noarch/a-1-0.tar.bz2"));
        assert!(is_package("main/linux-64/a-1-0.conda"));
        assert!(!is_package("a-1-0.tar.bz2"));
        assert!(!is_package("noarch/repodata.json"));
        assert_eq!(subdir_of("main/linux-64"), "linux-64");
        assert_eq!(subdir_of("noarch"), "noarch");
        assert!(is_shard_path("noarch/repodata_shards.msgpack.zst"));
        assert!(is_shard_path(&format!(
            "noarch/{}.msgpack.zst",
            "0".repeat(64)
        )));
        assert!(is_shard_path(&format!(
            "noarch/shards/{}.msgpack.zst",
            "a".repeat(64)
        )));
        assert!(!is_shard_path("noarch/repodata.json"));
        assert!(!is_shard_path("x.msgpack.zst"));
        let h = CondaHooks;
        assert_eq!(
            h.index_scope("main/linux-64/a-1-0.conda"),
            Some("main/linux-64".into())
        );
        assert_eq!(h.index_scope("noarch"), Some(ALL.into()));
        assert_eq!(h.index_scope("noarch/repodata.json"), None);
        assert_eq!(child("noarch", REPODATA), "noarch/repodata.json");
    }

    #[test]
    fn coordinates_prefer_index_json() {
        let c = coords(
            "x-9-1.tar.bz2",
            Some(&json!({"name": "ep", "version": "1.0"})),
        )
        .unwrap();
        assert_eq!(
            c,
            Coords {
                name: "ep".into(),
                version: "1.0".into(),
                build: "1".into()
            }
        );
        let f = coords("ep-2.0-py_0.conda", None).unwrap();
        assert_eq!(
            (f.name.as_str(), f.version.as_str(), f.build.as_str()),
            ("ep", "2.0", "py_0")
        );
        assert!(coords("bad.tar.bz2", None).is_none());
        let p = properties(&f);
        assert_eq!(p[0], ("conda.name".into(), vec!["ep".into()]));
        assert_eq!(p[1], ("conda.version".into(), vec!["2.0".into()]));
    }

    #[test]
    fn metadata_comes_from_the_package() {
        let data = pkg("epconda", "1.0", "noarch");
        let (c, doc) = metadata("k", "noarch/epconda-1.0-0.tar.bz2", &data).unwrap();
        assert_eq!(c.name, "epconda");
        assert_eq!(doc["subdir"], "noarch");
        assert_eq!(doc["package_format"], "v1");
        assert_eq!(doc["md5"].as_str().unwrap().len(), 32);
        assert_eq!(doc["depends"], json!(["python"]));
        // A file that is no readable package still has filename coordinates.
        let (c, _) = metadata("k", "noarch/a-3-0.tar.bz2", b"junk").unwrap();
        assert_eq!(c.version, "3");
    }

    #[test]
    fn repodata_lists_every_and_the_newest_record() {
        let new = pkg("epconda", "2.0", "linux-64");
        let old = pkg("epconda", "1.0", "linux-64");
        let other = pkg("other", "1.0", "linux-64");
        let packages = vec![
            artifact("main/linux-64/epconda-2.0-0.conda", &new),
            artifact("main/linux-64/epconda-1.0-0.tar.bz2", &old),
            artifact("main/linux-64/other-1.0-0.tar.bz2", &other),
        ];
        let (all, current) = repodata_docs("main/linux-64", &packages);
        assert_eq!(all["info"]["subdir"], "linux-64");
        assert_eq!(all["repodata_version"], 1);
        let e = &all["packages"]["epconda-1.0-0.tar.bz2"];
        assert_eq!(e["name"], "epconda");
        assert_eq!(e["version"], "1.0");
        assert_eq!(e["sha256"], "ab".repeat(32));
        assert_eq!(e["size"], old.len());
        assert!(all["packages.conda"]["epconda-2.0-0.conda"].is_object());
        assert!(current["packages.conda"]["epconda-2.0-0.conda"].is_object());
        assert!(current["packages"].get("epconda-1.0-0.tar.bz2").is_none());
        assert!(current["packages"]["other-1.0-0.tar.bz2"].is_object());
    }

    #[tokio::test]
    async fn remote_repositories_are_not_indexed() {
        let state = crate::compat::tests::test_state();
        let repo = FmtRepo {
            id: Uuid::nil(),
            key: "c".into(),
            rclass: "remote".into(),
            package_type: "conda".into(),
            config: json!({}),
        };
        assert_eq!(CondaHooks.build_index(&state, &repo, "").await, Ok(()));
        CondaHooks
            .after_deploy(&state, &repo, "noarch/a-1-0.tar.bz2", &Declared::default())
            .await;
        let shard = CondaHooks
            .before_read(
                &state,
                &repo,
                &Method::GET,
                "noarch/repodata_shards.msgpack.zst",
            )
            .await
            .unwrap();
        assert_eq!(shard.status(), axum::http::StatusCode::NOT_FOUND);
        assert!(CondaHooks
            .before_read(&state, &repo, &Method::GET, "noarch/repodata.json")
            .await
            .is_none());
    }
}
