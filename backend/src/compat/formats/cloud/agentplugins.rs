//! Agent Plugins (plan C11) at `$AF/api/agentplugins/<key>/...`, over the
//! fork's native handler (`api::handlers::agent_plugins`).
//!
//! - **Indexing:** a zip stored by path (`PUT`, copy/move) at the canonical
//!   `<name>/<version>/<name>-<version>.zip` of a hosted repository is
//!   analysed like a native publish (`formats::agent_plugins::analyze_zip`)
//!   and registered as a native row (`agentplugins` metadata), so the native
//!   documents and downloads serve it; it gets the `agentplugins.name`,
//!   `agentplugins.version` and `agentplugins.type` (one per harness)
//!   properties. The metadata also records `git_commit`, the commit of the
//!   zip as a git repository (below).
//! - **Documents:** the native `claude-marketplace.json` lists `archive`
//!   sources. The original lists a `url` source: a git repository at the
//!   download URL, pinned with `sha`; `marketplace.json` lists `zip`
//!   sources. [`after_forward`] rewrites both, with URLs under `api/agentplugins`.
//! - **Git:** `<download URL>/info/refs?service=git-upload-pack` and
//!   `POST <download URL>/git-upload-pack` serve the zip's files (below the
//!   plugin root) as a read-only one-commit repository ([`super::gitpack`]).

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use super::chef;
use super::gitpack::{self, Object};
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};
use crate::compat::formats::lang::{body_text, readable};
use crate::formats::agent_plugins as ap;

const FORMAT: &str = "agentplugins";
/// Largest upload-pack request read (a clone sends a few lines).
const MAX_REQUEST: usize = 1 << 20;

/// `(name, version)` of a canonical archive path.
pub fn coordinates(path: &str) -> Option<(String, String)> {
    let path = path.trim_matches('/');
    let (name, rest) = path.split_once('/')?;
    let (version, file) = rest.split_once('/')?;
    (ap::artifact_path(name, version) == path && file == ap::archive_filename(name, version))
        .then(|| (name.to_string(), version.to_string()))
}

/// The `agentplugins.*` properties of an analysed bundle.
pub fn properties(m: &ap::PluginMetadata) -> Properties {
    let mut p: Properties = vec![
        ("agentplugins.name".into(), vec![m.name.clone()]),
        ("agentplugins.version".into(), vec![m.version.clone()]),
        ("agentplugins.type".into(), m.harnesses.clone()),
    ];
    // H9 (REQ-JF-CLI-LATER-028): Artifactory also stamps the plugin.json description.
    p.extend(
        m.description
            .clone()
            .map(|d| ("agentplugins.description".into(), vec![d])),
    );
    p
}

/// The git objects of a bundle: its files below the plugin root.
pub fn git_objects(bytes: &[u8], m: &ap::PluginMetadata) -> Result<Vec<Object>, String> {
    let max = crate::util::bounded_archive::max_ingest_decompressed_bytes();
    let files = gitpack::zip_files(bytes, &m.root_prefix, max)?;
    Ok(gitpack::repository(
        &files,
        &format!("{} {}", m.name, m.version),
    ))
}

/// Analyse a stored bundle: its metadata (with `sha256`, `size_bytes` and
/// `git_commit`) and git objects.
fn analyse(
    bytes: &[u8],
    name: &str,
    version: &str,
) -> Result<(ap::PluginMetadata, Value, Vec<Object>), String> {
    let mut m = ap::analyze_zip(std::io::Cursor::new(bytes), name, version)?;
    m.sha256 = crate::services::artifact_service::ArtifactService::calculate_sha256(bytes);
    m.size_bytes = bytes.len() as i64;
    let objects = git_objects(bytes, &m)?;
    let mut doc = serde_json::to_value(&m).map_err(|e| e.to_string())?;
    doc["git_commit"] = json!(objects[0].hex());
    Ok((m, doc, objects))
}

async fn load(
    state: &SharedState,
    key: &str,
    name: &str,
    version: &str,
) -> Result<Option<(ap::PluginMetadata, Value, Vec<Object>)>, String> {
    let path = ap::artifact_path(name, version);
    let Some(bytes) = store::read(state, key, &path).await? else {
        return Ok(None);
    };
    let (name, version) = (name.to_string(), version.to_string());
    tokio::task::spawn_blocking(move || analyse(&bytes, &name, &version).map(Some))
        .await
        .map_err(|e| e.to_string())?
}

async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<(), String> {
    if !chef::hosted(&repo.rclass) {
        return Ok(());
    }
    let Some((name, version)) = coordinates(path) else {
        return Ok(());
    };
    let Some((m, doc, _)) = load(state, &repo.key, &name, &version).await? else {
        return Ok(());
    };
    store::register(state, repo.id, path, &name, &version, FORMAT, &doc).await?;
    let mut all = props::get(state, repo.id, path).await?;
    all.retain(|(k, _)| !k.starts_with("agentplugins."));
    all.extend(properties(&m));
    props::set(state, &repo.key, path, &all).await
}

/// Hooks of `agentplugins` repositories.
pub struct AgentPluginsHooks;

#[async_trait]
impl FormatHooks for AgentPluginsHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Agent plugin not indexed");
        }
    }
}

// --------------------------------------------------------------------- git ----

/// A git request below the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitRoute {
    Refs { name: String, version: String },
    UploadPack { name: String, version: String },
}

/// The git route of `rest` (decoded, below the key).
pub fn git_route(method: &Method, rest: &str, query: Option<&str>) -> Option<GitRoute> {
    let rest = rest.trim_matches('/');
    let (archive, op) = rest
        .strip_suffix("/info/refs")
        .map(|a| (a, "refs"))
        .or_else(|| rest.strip_suffix("/git-upload-pack").map(|a| (a, "pack")))?;
    let (name, version) = coordinates(archive)?;
    match (op, method) {
        ("refs", &Method::GET | &Method::HEAD)
            if query.is_some_and(|q| q.split('&').any(|p| p == "service=git-upload-pack")) =>
        {
            Some(GitRoute::Refs { name, version })
        }
        ("pack", &Method::POST) => Some(GitRoute::UploadPack { name, version }),
        _ => None,
    }
}

fn git_response(content_type: &str, body: Vec<u8>) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[allow(clippy::disallowed_methods)] // bounded by MAX_REQUEST
async fn request_body(request: Request) -> Option<Vec<u8>> {
    let gzip = request
        .headers()
        .get(header::CONTENT_ENCODING)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"gzip"));
    // STREAMING-EXEMPT: a git upload-pack request (want/have lines), capped at MAX_REQUEST (1 MiB),
    // its gunzip at the same cap; not an artifact body (#1608)
    let bytes = axum::body::to_bytes(request.into_body(), MAX_REQUEST)
        .await
        .ok()?;
    if !gzip {
        return Some(bytes.to_vec());
    }
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(&bytes[..])
        .take(MAX_REQUEST as u64)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

async fn serve_git(
    state: &SharedState,
    repo: &FmtRepo,
    route: GitRoute,
    request: Request,
) -> Response {
    if let Err(resp) = readable(request.headers(), &repo.key).await {
        return resp;
    }
    let (GitRoute::Refs { name, version } | GitRoute::UploadPack { name, version }) = &route;
    let objects = match load(state, &repo.key, name, version).await {
        Ok(Some((_, _, objects))) => objects,
        Ok(None) => {
            return ArtifactoryError::not_found(format!("Plugin {name} {version} not found"))
                .into_response()
        }
        Err(e) => return ArtifactoryError::bad_request(e).into_response(),
    };
    match route {
        GitRoute::Refs { .. } => git_response(
            "application/x-git-upload-pack-advertisement",
            gitpack::advertisement(&objects[0].hex()),
        ),
        GitRoute::UploadPack { .. } => {
            let answer = request_body(request)
                .await
                .and_then(|b| gitpack::parse_request(&b))
                .and_then(|w| gitpack::upload_pack(&w, &objects));
            match answer {
                Some(body) => git_response("application/x-git-upload-pack-result", body),
                None => {
                    ArtifactoryError::bad_request("Invalid upload-pack request").into_response()
                }
            }
        }
    }
}

/// The git endpoints of a hosted agent plugins repository; `Err` hands
/// anything else on (to the native handler).
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == FORMAT && chef::hosted(&r.rclass))
    else {
        return Err(Box::new(request));
    };
    let decoded = urlencoding::decode(rest)
        .map(|r| r.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    match git_route(request.method(), &decoded, request.uri().query()) {
        Some(route) => Ok(serve_git(state, &repo, route, request).await),
        None => Err(Box::new(request)),
    }
}

// --------------------------------------------------------------- documents ----

/// The kind of source a document lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// `claude-marketplace.json`: a git `url` pinned with `sha`.
    Git,
    /// `marketplace.json`: a `zip`.
    Zip,
}

/// The documents [`after_forward`] rewrites.
pub fn source_kind(method: &Method, rest: &str) -> Option<SourceKind> {
    if *method != Method::GET {
        return None;
    }
    match rest.trim_matches('/') {
        "claude-marketplace.json" => Some(SourceKind::Git),
        "marketplace.json" => Some(SourceKind::Zip),
        _ => None,
    }
}

/// Rewrite the `archive` sources of a native document; `commit` gives the
/// git commit of a plugin version (`None` leaves a git entry unchanged).
pub fn rewrite_document(
    doc: &mut Value,
    kind: SourceKind,
    base: &str,
    commit: &dyn Fn(&str, &str) -> Option<String>,
) {
    let Some(plugins) = doc.get_mut("plugins").and_then(Value::as_array_mut) else {
        return;
    };
    for p in plugins {
        let (Some(name), Some(version)) = (
            p.get("name").and_then(Value::as_str).map(str::to_string),
            p.get("version").and_then(Value::as_str).map(str::to_string),
        ) else {
            continue;
        };
        let Some(source) = p.get_mut("source").filter(|s| s["source"] == "archive") else {
            continue;
        };
        let url = format!("{base}/{}", ap::artifact_path(&name, &version));
        let sha256 = source.get("sha256").cloned().unwrap_or(Value::Null);
        *source = match kind {
            SourceKind::Zip => json!({ "source": "zip", "url": url, "sha256": sha256 }),
            SourceKind::Git => match commit(&name, &version) {
                Some(sha) => json!({ "source": "url", "url": url, "sha": sha }),
                None => continue,
            },
        };
    }
}

/// The recorded git commits of the indexed versions of a repository.
async fn commits(state: &SharedState, repo_id: Uuid) -> Vec<(String, String, Option<String>)> {
    arsenal_store::query_as(
        "SELECT a.name, a.version, am.metadata->>'git_commit' \
         FROM artifacts a JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = $1 AND a.is_deleted = false AND am.format = 'agentplugins' \
           AND a.version IS NOT NULL",
    )
    .bind(repo_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default()
}

/// The git commit of a version: recorded at indexing, else computed (and
/// recorded) from the stored zip (a natively published version).
async fn commit_of(
    state: &SharedState,
    repo: &FmtRepo,
    known: &[(String, String, Option<String>)],
    name: &str,
    version: &str,
) -> Option<String> {
    if let Some(sha) = known
        .iter()
        .find(|(n, v, _)| n == name && v == version)
        .and_then(|(_, _, c)| c.clone())
    {
        return Some(sha);
    }
    let (_, _, objects) = load(state, &repo.key, name, version).await.ok()??;
    let sha = objects[0].hex();
    let block = json!({ "git_commit": sha });
    let path = ap::artifact_path(name, version);
    if let Err(e) = store::merge_metadata(state, repo.id, &path, FORMAT, &block).await {
        tracing::debug!(error = %e, "git commit not recorded");
    }
    Some(sha)
}

/// Rewrite the native marketplace documents of a hosted repository (see the
/// module docs); `af` is the Artifactory base URL of the request.
pub async fn after_forward(
    state: &SharedState,
    key: &str,
    method: &Method,
    rest: &str,
    af: &str,
    resp: Response,
) -> Response {
    let Some(kind) = source_kind(method, rest) else {
        return resp;
    };
    if resp.status() != StatusCode::OK {
        return resp;
    }
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == FORMAT && chef::hosted(&r.rclass))
    else {
        return resp;
    };
    let Ok(mut doc) = serde_json::from_str::<Value>(&body_text(resp).await) else {
        return ArtifactoryError::new(StatusCode::BAD_GATEWAY, "Invalid marketplace document")
            .into_response();
    };
    let base = format!("{af}/api/agentplugins/{key}");
    let mut resolved = Vec::new();
    if kind == SourceKind::Git {
        let known = commits(state, repo.id).await;
        for p in doc["plugins"].as_array().cloned().unwrap_or_default() {
            let (Some(n), Some(v)) = (p["name"].as_str(), p["version"].as_str()) else {
                continue;
            };
            if let Some(sha) = commit_of(state, &repo, &known, n, v).await {
                resolved.push((n.to_string(), v.to_string(), sha));
            }
        }
    }
    let lookup = |n: &str, v: &str| {
        resolved
            .iter()
            .find(|(rn, rv, _)| rn == n && rv == v)
            .map(|(_, _, s)| s.clone())
    };
    rewrite_document(&mut doc, kind, &base, &lookup);
    let mut out = axum::Json(doc).into_response();
    out.headers_mut()
        .insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn bundle() -> Vec<u8> {
        super::super::skills::tests::zip_of(&[
            (
                ".claude-plugin/plugin.json",
                r#"{"name":"fcplug","version":"1.0.0","description":"entrepot plugin"}"#,
            ),
            ("README.md", "hi"),
        ])
    }

    #[test]
    fn canonical_coordinates() {
        assert_eq!(
            coordinates("fcplug/1.0.0/fcplug-1.0.0.zip"),
            Some(("fcplug".into(), "1.0.0".into()))
        );
        assert_eq!(coordinates("fcplug/1.0.0/other-1.0.0.zip"), None);
        assert_eq!(coordinates("fcplug/fcplug-1.0.0.zip"), None);
        assert_eq!(coordinates("a/1/x/a-1.zip"), None);
    }

    #[test]
    fn bundles_are_analysed_with_a_git_commit() {
        let (m, doc, objects) = analyse(&bundle(), "fcplug", "1.0.0").unwrap();
        assert_eq!(m.harnesses, vec!["claude".to_string()]);
        assert_eq!(doc["git_commit"], json!(objects[0].hex()));
        assert_eq!(doc["sha256"].as_str().unwrap().len(), 64);
        let p = properties(&m);
        assert_eq!(p[0], ("agentplugins.name".into(), vec!["fcplug".into()]));
        assert_eq!(p[2], ("agentplugins.type".into(), vec!["claude".into()]));
        assert_eq!(
            p[3],
            (
                "agentplugins.description".into(),
                vec!["entrepot plugin".into()]
            )
        );
        let mut bare = m.clone();
        bare.description = None;
        assert_eq!(properties(&bare).len(), 3);
        // the commit depends on the files only, not on the zip's timestamps
        let again = analyse(&bundle(), "fcplug", "1.0.0").unwrap().1;
        assert_eq!(again["git_commit"], doc["git_commit"]);
        assert!(analyse(b"nope", "fcplug", "1.0.0").is_err());
    }

    #[test]
    fn git_routes() {
        let q = Some("service=git-upload-pack");
        let refs = GitRoute::Refs {
            name: "p".into(),
            version: "1".into(),
        };
        assert_eq!(
            git_route(&Method::GET, "p/1/p-1.zip/info/refs", q),
            Some(refs)
        );
        assert_eq!(git_route(&Method::GET, "p/1/p-1.zip/info/refs", None), None);
        assert_eq!(
            git_route(&Method::POST, "/p/1/p-1.zip/git-upload-pack", None),
            Some(GitRoute::UploadPack {
                name: "p".into(),
                version: "1".into()
            })
        );
        assert_eq!(
            git_route(&Method::GET, "p/1/p-1.zip/git-upload-pack", None),
            None
        );
        assert_eq!(git_route(&Method::GET, "p/1/p-1.zip", q), None);
        assert_eq!(git_route(&Method::GET, "x/info/refs", q), None);
    }

    #[test]
    fn documents_are_rewritten() {
        assert_eq!(
            source_kind(&Method::GET, "claude-marketplace.json"),
            Some(SourceKind::Git)
        );
        assert_eq!(
            source_kind(&Method::GET, "marketplace.json"),
            Some(SourceKind::Zip)
        );
        assert_eq!(source_kind(&Method::GET, "vscode-marketplace.json"), None);
        assert_eq!(source_kind(&Method::HEAD, "marketplace.json"), None);

        let native = json!({"plugins": [
            {"name": "p", "version": "1", "source": {"source": "archive", "url": "x", "sha256": "ab"}},
            {"name": "q", "version": "2", "source": {"source": "archive", "url": "y", "sha256": "cd"}},
            {"name": "r", "source": {"source": "archive"}}
        ]});
        let base = "http://h/artifactory/api/agentplugins/k";
        let commit = |n: &str, _: &str| (n == "p").then(|| "c".repeat(40));
        let mut git = native.clone();
        rewrite_document(&mut git, SourceKind::Git, base, &commit);
        assert_eq!(
            git["plugins"][0]["source"],
            json!({"source": "url", "url": format!("{base}/p/1/p-1.zip"), "sha": "c".repeat(40)})
        );
        assert_eq!(git["plugins"][1]["source"]["source"], "archive");
        let mut zip = native;
        rewrite_document(&mut zip, SourceKind::Zip, base, &commit);
        assert_eq!(
            zip["plugins"][1]["source"],
            json!({"source": "zip", "url": format!("{base}/q/2/q-2.zip"), "sha256": "cd"})
        );
        assert_eq!(zip["plugins"][2]["source"]["source"], "archive");
        let mut empty = json!({});
        rewrite_document(&mut empty, SourceKind::Zip, base, &commit);
        assert_eq!(empty, json!({}));
    }
}
