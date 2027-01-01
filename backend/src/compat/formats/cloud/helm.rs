//! Helm path deploys (plan C1/C2): a chart `.tgz` stored through the content
//! layer — a path `PUT`, or the target of a copy or move — is registered
//! where the native `index.yaml` query reads it (`artifacts.name/version`
//! and `helm` metadata) and gets the `chart.*` properties.
//!
//! `api/helm/<key>/...` (plan C2): `index.yaml` is the native one with every
//! chart URL made absolute, `$AF/api/helm/<key>/<stored path>` (the original
//! never serves relative URLs, CLOUD-040 [LATER]); charts of a hosted
//! repository (and the nested paths of a virtual) are read through the
//! content path, byte-identical; a remote with `chartsBaseUrl` fetches
//! `<chartsBaseUrl>/<rel-path>` into its cache. The enforce-layout flags
//! (`forceMetadataNameVersion`, `forceNonDuplicateChart`) refuse a stored
//! chart with `403`.
//!
//! `_external/<protocol>/<url>` (CLOUD-058): a remote fetches
//! `<protocol>://<url>` when `externalDependenciesEnabled` is set and the URL
//! matches one of `externalDependenciesPatterns` (else `400`), caching it at
//! `_external/<protocol>/<url>`; a virtual tries its remote members in order
//! (`404` when none serves it); a hosted repository answers `501`.

use std::collections::HashMap;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use uuid::Uuid;

use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::formats::helm::{ChartYaml, HelmHandler};
use crate::models::repository::{RepositoryFormat, RepositoryType};

use super::super::hooks::{self, FmtRepo, FormatHooks};
use super::super::index::{props, store};
use super::super::lang::{content_uri, readable, stored};

/// Largest `index.yaml` rewritten (charts.bitnami.com's is ~26 MiB).
const INDEX_CAP: usize = 64 << 20;

pub struct HelmHooks;

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

/// Whether a stored path is a chart package (not a provenance file).
pub fn is_chart_path(path: &str) -> bool {
    let name = store::file_name(path);
    name.ends_with(".tgz") && name.len() > ".tgz".len()
}

/// The `chart.*` properties of a parsed `Chart.yaml`.
pub fn chart_properties(chart: &ChartYaml) -> Properties {
    let mut out: Properties = vec![
        ("chart.name".into(), vec![chart.name.clone()]),
        ("chart.version".into(), vec![chart.version.clone()]),
        ("chart.apiVersion".into(), vec![chart.api_version.clone()]),
    ];
    if let Some(d) = chart.description.as_deref().filter(|d| !d.is_empty()) {
        out.push(("chart.description".into(), vec![d.to_string()]));
    }
    if let Some(v) = chart.app_version.as_deref().filter(|v| !v.is_empty()) {
        out.push(("chart.appVersion".into(), vec![v.to_string()]));
    }
    out
}

/// The `artifact_metadata` document the native index reads its entry from.
pub fn chart_metadata(chart: &ChartYaml) -> serde_json::Value {
    json!({
        "name": chart.name,
        "version": chart.version,
        "chart": serde_json::to_value(chart).unwrap_or_default(),
    })
}

/// Whether a request path below `api/helm/<key>/` names a chart or its
/// provenance.
pub fn is_chart_file(rest: &str) -> bool {
    let name = store::file_name(rest);
    let chart = name.strip_suffix(".prov").unwrap_or(name);
    chart.ends_with(".tgz") && chart.len() > ".tgz".len()
}

/// The `chartsBaseUrl` of a remote's configuration, when set.
pub fn charts_base(config: &serde_json::Value) -> Option<&str> {
    config
        .get("chartsBaseUrl")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| !s.is_empty())
}

fn flag(config: &serde_json::Value, name: &str) -> bool {
    config.get(name).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// The refusal of `forceMetadataNameVersion` for a chart stored as `file`.
pub fn layout_violation(file: &str, chart: &ChartYaml) -> Option<String> {
    let expected = format!("{}-{}.tgz", chart.name, chart.version);
    (file != expected).then(|| {
        format!(
            "Chart name/version in Chart.yaml ({}/{}) do not match the file name '{file}': \
             the deploy violates the Enforce Layout policy of the repository",
            chart.name, chart.version
        )
    })
}

/// `index.yaml` with every relative chart URL made absolute under `base`
/// (`$AF/api/helm/<key>`). A URL resolves to the stored path of the chart
/// with that file name and digest among `stored` (`(path, sha256)`), else
/// to the file name (the native `charts/<file>` download). Absolute URLs
/// (remote upstreams) are kept. `None` when the document does not parse.
pub fn absolute_index(yaml: &str, base: &str, stored: &[(String, String)]) -> Option<String> {
    let mut doc: serde_yaml::Value = serde_yaml::from_str(yaml).ok()?;
    let mut by_file: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for (path, sha) in stored {
        by_file
            .entry(store::file_name(path))
            .or_default()
            .push((path.as_str(), sha.as_str()));
    }
    let entries = doc.get_mut("entries").and_then(|e| e.as_mapping_mut());
    for (_, versions) in entries.into_iter().flat_map(|m| m.iter_mut()) {
        let Some(versions) = versions.as_sequence_mut() else {
            continue;
        };
        for entry in versions {
            let digest = entry
                .get("digest")
                .and_then(|d| d.as_str())
                .unwrap_or_default()
                .to_string();
            let Some(urls) = entry.get_mut("urls").and_then(|u| u.as_sequence_mut()) else {
                continue;
            };
            for url in urls {
                let Some(u) = url.as_str() else { continue };
                if u.starts_with("http://") || u.starts_with("https://") {
                    continue;
                }
                let rel = u.trim_start_matches('/');
                let rel = rel.strip_prefix("charts/").unwrap_or(rel);
                let file = store::file_name(rel);
                let candidates = by_file.get(file).map(Vec::as_slice).unwrap_or_default();
                let path = candidates
                    .iter()
                    .find(|(_, sha)| *sha == digest)
                    .or_else(|| candidates.first())
                    .map(|(p, _)| *p)
                    .unwrap_or(rel);
                *url = serde_yaml::Value::String(format!("{base}/{path}"));
            }
        }
    }
    serde_yaml::to_string(&doc).ok()
}

/// `api/helm/<key>/<rest>` answered here: chart reads of a hosted
/// repository, nested chart paths of a virtual, and chart reads of a remote
/// with `chartsBaseUrl`. `Err` gives the request back for the native route.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let read = matches!(*request.method(), Method::GET | Method::HEAD);
    let external = read && external_path(rest.trim_matches('/')).is_some();
    if !read || (!is_chart_file(rest) && !external) {
        return Err(Box::new(request));
    }
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "helm")
    else {
        return Err(Box::new(request));
    };
    if external {
        let rest = urlencoding::decode(rest.trim_matches('/'))
            .map(|r| r.into_owned())
            .unwrap_or_else(|_| rest.trim_matches('/').to_string());
        let headers = request.headers().clone();
        let is_head = request.method() == Method::HEAD;
        drop(request);
        return Ok(serve_external(state, &repo, &rest, &headers, is_head).await);
    }
    let rest = urlencoding::decode(rest.trim_matches('/'))
        .map(|r| r.into_owned())
        .unwrap_or_else(|_| rest.trim_matches('/').to_string());
    match repo.rclass.as_str() {
        "local" | "federated" => Ok(stored(request, &content_uri(key, &rest)).await),
        "virtual" if rest.contains('/') => Ok(stored(request, &content_uri(key, &rest)).await),
        "remote" => match charts_base(&repo.config) {
            Some(base) => {
                let url = format!("{base}/{rest}");
                let headers = request.headers().clone();
                let is_head = request.method() == Method::HEAD;
                Ok(remote_chart(state, &repo, &url, &rest, &headers, is_head).await)
            }
            None => Err(Box::new(request)),
        },
        _ => Err(Box::new(request)),
    }
}

/// `(protocol, rest)` of an `_external/<protocol>/<url>` path.
pub fn external_path(rest: &str) -> Option<(&str, &str)> {
    let (protocol, url) = rest.strip_prefix("_external/")?.split_once('/')?;
    (!protocol.is_empty() && !url.is_empty()).then_some((protocol, url))
}

/// Whether `text` matches the Ant-style `pattern` (`**` any characters,
/// `*` any characters but `/`, `?` one character but `/`).
pub fn ant_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // memo[i][j]: pattern[i..] matches text[j..]
    let mut memo = vec![vec![None::<bool>; t.len() + 1]; p.len() + 1];
    fn go(p: &[char], t: &[char], i: usize, j: usize, memo: &mut Vec<Vec<Option<bool>>>) -> bool {
        if let Some(r) = memo[i][j] {
            return r;
        }
        let r = if i == p.len() {
            j == t.len()
        } else if p[i] == '*' && p.get(i + 1) == Some(&'*') {
            (j..=t.len()).any(|k| go(p, t, i + 2, k, memo))
        } else if p[i] == '*' {
            let mut k = j;
            loop {
                if go(p, t, i + 1, k, memo) {
                    break true;
                }
                if k == t.len() || t[k] == '/' {
                    break false;
                }
                k += 1;
            }
        } else if j < t.len() && (p[i] == t[j] || (p[i] == '?' && t[j] != '/')) {
            go(p, t, i + 1, j + 1, memo)
        } else {
            false
        };
        memo[i][j] = Some(r);
        r
    }
    go(&p, &t, 0, 0, &mut memo)
}

/// Whether a remote's configuration allows the external `url`.
pub fn external_allowed(config: &serde_json::Value, url: &str) -> bool {
    if !flag(config, "externalDependenciesEnabled") {
        return false;
    }
    let patterns: Vec<&str> = config
        .get("externalDependenciesPatterns")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|p| p.as_str()).collect())
        .unwrap_or_default();
    // No pattern list allows every origin, as `**` would.
    patterns.is_empty() || patterns.iter().any(|p| ant_match(p, url))
}

/// `_external/<protocol>/<url>` on any class of repository.
async fn serve_external(
    state: &SharedState,
    repo: &FmtRepo,
    rest: &str,
    headers: &HeaderMap,
    is_head: bool,
) -> Response {
    let Some((protocol, path)) = external_path(rest) else {
        return ArtifactoryError::not_found("Not Found").into_response();
    };
    if !matches!(protocol, "http" | "https") {
        return ArtifactoryError::bad_request(format!("Unsupported protocol {protocol}"))
            .into_response();
    }
    let url = format!("{protocol}://{path}");
    match repo.rclass.as_str() {
        "remote" => {
            if !external_allowed(&repo.config, &url) {
                return ArtifactoryError::bad_request(format!(
                    "URL {url} is not configured as an external dependency"
                ))
                .into_response();
            }
            remote_chart(state, repo, &url, rest, headers, is_head).await
        }
        "virtual" => {
            if let Err(refusal) = readable(headers, &repo.key).await {
                return refusal;
            }
            let members = match proxy_helpers::fetch_virtual_members(&state.db, repo.id).await {
                Ok(m) => m,
                Err(resp) => return resp,
            };
            for m in members {
                if m.repo_type != RepositoryType::Remote {
                    continue;
                }
                let Some(member) = hooks::repo(state, &m.key)
                    .await
                    .filter(|r| r.package_type == "helm" && r.rclass == "remote")
                else {
                    continue;
                };
                if !external_allowed(&member.config, &url) {
                    continue;
                }
                let resp = remote_chart(state, &member, &url, rest, headers, is_head).await;
                if resp.status().is_success() {
                    return resp;
                }
            }
            ArtifactoryError::not_found(format!("Could not find {url} in any member"))
                .into_response()
        }
        _ => ArtifactoryError::new(
            StatusCode::NOT_IMPLEMENTED,
            "External dependencies are served by remote and virtual Helm repositories",
        )
        .into_response(),
    }
}

/// A remote's chart fetched from `url` (under `chartsBaseUrl`, or an
/// external dependency) and cached at `rest`.
async fn remote_chart(
    state: &SharedState,
    repo: &FmtRepo,
    url: &str,
    rest: &str,
    headers: &HeaderMap,
    is_head: bool,
) -> Response {
    if let Err(refusal) = readable(headers, &repo.key).await {
        return refusal;
    }
    let Some(proxy) = state.proxy_service.as_deref() else {
        return ArtifactoryError::not_found("Not Found").into_response();
    };
    let upstream: Option<Option<String>> =
        arsenal_store::query_scalar("SELECT upstream_url FROM repositories WHERE id = $1")
            .bind(repo.id)
            .fetch_optional(&state.db)
            .await
            .unwrap_or_default();
    let upstream = upstream.flatten().unwrap_or_else(|| url.to_string());
    let fetched = proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.id,
        &repo.key,
        &upstream,
        url,
        rest,
        RepositoryFormat::Helm,
        is_head,
    )
    .await
    .and_then(|r| {
        proxy_helpers::stream_fetch_result(r, "application/gzip", Some(store::file_name(rest)))
    });
    match fetched {
        Ok(resp) => resp,
        Err(resp) => crate::compat::content::translate(&Method::GET, resp).await,
    }
}

/// The native `index.yaml` of `key` with absolute chart URLs.
pub async fn after_forward(
    state: &SharedState,
    key: &str,
    method: &Method,
    rest: &str,
    af: &str,
    resp: Response,
) -> Response {
    if *method != Method::GET
        || rest.trim_matches('/') != "index.yaml"
        || resp.status() != StatusCode::OK
    {
        return resp;
    }
    let Some(repo) = hooks::repo(state, key).await else {
        return resp;
    };
    let (mut parts, body) = resp.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: the native index.yaml (metadata), capped at INDEX_CAP (64 MiB); over-cap is
    // 502 (#1608)
    let Ok(bytes) = axum::body::to_bytes(body, INDEX_CAP).await
    else {
        return ArtifactoryError::new(StatusCode::BAD_GATEWAY, "index.yaml too large")
            .into_response();
    };
    let charts = stored_charts(state, &repo).await;
    let base = format!("{af}/api/helm/{key}");
    let Some(text) = absolute_index(&String::from_utf8_lossy(&bytes), &base, &charts) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(text))
}

/// `(path, sha256)` of the live charts the index of `repo` can list: its
/// own, or its hosted members' for a virtual.
async fn stored_charts(state: &SharedState, repo: &FmtRepo) -> Vec<(String, String)> {
    let ids: Vec<Uuid> = match repo.rclass.as_str() {
        "virtual" => proxy_helpers::fetch_virtual_members(&state.db, repo.id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.repo_type != RepositoryType::Remote)
            .map(|m| m.id)
            .collect(),
        "remote" => return Vec::new(),
        _ => vec![repo.id],
    };
    arsenal_store::query_as(
        "SELECT path, checksum_sha256 FROM artifacts \
         WHERE repository_id = ANY($1) AND is_deleted = false AND path LIKE '%.tgz' \
         ORDER BY created_at DESC",
    )
    .bind(&ids)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default()
}

/// The enforce-layout refusal of a stored chart, if any.
async fn enforce_layout(
    state: &SharedState,
    repo: &FmtRepo,
    path: &str,
) -> Result<Option<String>, String> {
    let names = flag(&repo.config, "forceMetadataNameVersion");
    let unique = flag(&repo.config, "forceNonDuplicateChart");
    if !names && !unique {
        return Ok(None);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(None);
    };
    let Ok(Ok(chart)) =
        tokio::task::spawn_blocking(move || HelmHandler::extract_chart_yaml(&bytes)).await
    else {
        return Ok(None);
    };
    if names {
        if let Some(m) = layout_violation(store::file_name(path), &chart) {
            return Ok(Some(m));
        }
    }
    if unique {
        let other: Option<String> = arsenal_store::query_scalar(
            "SELECT path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
             AND name = $2 AND version = $3 AND path <> $4 AND path LIKE '%.tgz' LIMIT 1",
        )
        .bind(repo.id)
        .bind(&chart.name)
        .bind(&chart.version)
        .bind(path)
        .fetch_optional(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        if let Some(other) = other {
            return Ok(Some(format!(
                "Chart {}-{} already exists in repository '{}' at '{other}'",
                chart.name, chart.version, repo.key
            )));
        }
    }
    Ok(None)
}

#[async_trait]
impl FormatHooks for HelmHooks {
    async fn refuse_stored(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
    ) -> Option<Response> {
        let path = path.trim_start_matches('/');
        if !hosted(&repo.rclass) || !is_chart_path(path) {
            return None;
        }
        match enforce_layout(state, repo, path).await {
            Ok(Some(message)) => {
                if let Err(e) = store::remove(state, &repo.key, path).await {
                    tracing::warn!(error = %e, key = %repo.key, path, "Refused chart not removed");
                }
                Some(ArtifactoryError::forbidden(message).into_response())
            }
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(error = %e, key = %repo.key, path, "Helm enforce layout not checked");
                None
            }
        }
    }

    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if !hosted(&repo.rclass) || !is_chart_path(path) {
            return;
        }
        if let Err(e) = record(state, repo, path.trim_start_matches('/')).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Helm chart not indexed");
        }
    }
}

async fn record(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<(), String> {
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(());
    };
    let chart = match tokio::task::spawn_blocking(move || HelmHandler::extract_chart_yaml(&bytes))
        .await
        .map_err(|e| e.to_string())?
    {
        Ok(c) => c,
        // Not a chart: stays a plain file, as on the original.
        Err(_) => return Ok(()),
    };
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo.id)
    .bind(path)
    .bind(&chart.name)
    .bind(&chart.version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id,)) = row else {
        return Err(format!("{path} is not stored"));
    };
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'helm', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET format = 'helm', metadata = $2",
    )
    .bind(artifact_id)
    .bind(chart_metadata(&chart))
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    props::set(state, &repo.key, path, &chart_properties(&chart)).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn chart() -> ChartYaml {
        serde_json::from_value(json!({
            "apiVersion": "v2", "name": "demo", "version": "1.2.3",
            "description": "a chart", "appVersion": "9"
        }))
        .unwrap()
    }

    #[test]
    fn external_paths_and_patterns() {
        assert_eq!(
            external_path("_external/https/github.com/a/c-1.tgz"),
            Some(("https", "github.com/a/c-1.tgz"))
        );
        assert_eq!(external_path("_external/https"), None);
        assert_eq!(external_path("charts/c-1.tgz"), None);
        let u = "https://github.com/helm/examples/releases/download/x/x-0.1.0.tgz";
        assert!(ant_match("**/github.com/helm/**", u));
        assert!(ant_match("**/github.com/**", u));
        assert!(!ant_match("**/example.org/**", u));
        assert!(ant_match("https://github.com/*/examples/**", u));
        assert!(!ant_match("https://github.com/*/releases/**", u));
        assert!(ant_match("https://github.co?/**", u));
        let cfg = json!({"externalDependenciesEnabled": true,
            "externalDependenciesPatterns": ["**/github.com/helm/**"]});
        assert!(external_allowed(&cfg, u));
        assert!(!external_allowed(&cfg, "https://example.org/n-1.0.0.tgz"));
        assert!(!external_allowed(&json!({}), u));
        assert!(external_allowed(
            &json!({"externalDependenciesEnabled": true}),
            u
        ));
    }

    #[test]
    fn chart_files_include_provenance() {
        assert!(is_chart_file("c-1.0.0.tgz"));
        assert!(is_chart_file("sub/c-1.0.0.tgz.prov"));
        assert!(!is_chart_file("index.yaml"));
        assert!(!is_chart_file("reindex"));
        assert!(!is_chart_file(".tgz.prov"));
    }

    #[test]
    fn charts_base_url_is_trimmed_and_optional() {
        assert_eq!(
            charts_base(&json!({"chartsBaseUrl": "https://h/x/"})),
            Some("https://h/x")
        );
        assert_eq!(charts_base(&json!({"chartsBaseUrl": ""})), None);
        assert_eq!(charts_base(&json!({})), None);
    }

    #[test]
    fn flags_default_to_false() {
        assert!(!flag(&json!({}), "forceNonDuplicateChart"));
        assert!(flag(
            &json!({"forceNonDuplicateChart": true}),
            "forceNonDuplicateChart"
        ));
    }

    #[test]
    fn layout_requires_name_version_file_name() {
        assert!(layout_violation("demo-1.2.3.tgz", &chart()).is_none());
        let m = layout_violation("wrong-9.9.9.tgz", &chart()).unwrap();
        assert!(m.contains("Enforce Layout"), "{m}");
        assert!(layout_violation("demo-1.2.4.tgz", &chart()).is_some());
    }

    const INDEX: &str = "apiVersion: v1\nentries:\n  demo:\n  - name: demo\n    version: 1.2.3\n    digest: abc\n    urls:\n    - charts/demo-1.2.3.tgz\n  up:\n  - name: up\n    version: '1'\n    digest: zzz\n    urls:\n    - https://e/up-1.tgz\n    - charts/up-1.tgz\ngenerated: x\n";

    #[test]
    fn index_urls_become_absolute_stored_paths() {
        let stored = vec![
            ("other/demo-1.2.3.tgz".to_string(), "def".to_string()),
            ("sub/demo-1.2.3.tgz".to_string(), "abc".to_string()),
        ];
        let out = absolute_index(INDEX, "http://h/artifactory/api/helm/k", &stored).unwrap();
        assert!(out.starts_with("apiVersion: v1"), "{out}");
        assert!(
            out.contains("- http://h/artifactory/api/helm/k/sub/demo-1.2.3.tgz"),
            "{out}"
        );
        assert!(out.contains("- https://e/up-1.tgz"), "{out}");
        assert!(
            out.contains("- http://h/artifactory/api/helm/k/up-1.tgz"),
            "{out}"
        );
        assert!(out.contains("version: 1.2.3"), "{out}");
    }

    #[test]
    fn index_url_falls_back_to_a_file_name_match() {
        let stored = vec![("a/demo-1.2.3.tgz".to_string(), "other".to_string())];
        let out = absolute_index(INDEX, "B", &stored).unwrap();
        assert!(out.contains("- B/a/demo-1.2.3.tgz"), "{out}");
    }

    #[test]
    fn unparsable_index_is_left_alone() {
        assert!(absolute_index("{{{", "B", &[]).is_none());
        let empty = absolute_index("apiVersion: v1\nentries: {}\n", "B", &[]).unwrap();
        assert!(empty.contains("entries: {}"), "{empty}");
    }

    #[test]
    fn only_tgz_files_are_charts() {
        assert!(is_chart_path("demo-1.2.3.tgz"));
        assert!(is_chart_path("sub/dir/demo-1.2.3.tgz"));
        assert!(!is_chart_path("demo-1.2.3.tgz.prov"));
        assert!(!is_chart_path("index.yaml"));
        assert!(!is_chart_path("dir/.tgz"));
    }

    #[test]
    fn properties_come_from_chart_yaml() {
        let p = chart_properties(&chart());
        let get = |k: &str| p.iter().find(|(n, _)| n == k).map(|(_, v)| v[0].as_str());
        assert_eq!(get("chart.name"), Some("demo"));
        assert_eq!(get("chart.version"), Some("1.2.3"));
        assert_eq!(get("chart.apiVersion"), Some("v2"));
        assert_eq!(get("chart.description"), Some("a chart"));
        assert_eq!(get("chart.appVersion"), Some("9"));
    }

    #[test]
    fn empty_description_is_not_a_property() {
        let mut c = chart();
        c.description = Some(String::new());
        c.app_version = None;
        let p = chart_properties(&c);
        assert!(p.iter().all(|(k, _)| k != "chart.description"));
        assert!(p.iter().all(|(k, _)| k != "chart.appVersion"));
    }

    #[test]
    fn metadata_matches_the_native_upload() {
        let m = chart_metadata(&chart());
        assert_eq!(m["name"], "demo");
        assert_eq!(m["version"], "1.2.3");
        assert_eq!(m["chart"]["apiVersion"], "v2");
        assert_eq!(m["chart"]["appVersion"], "9");
    }

    #[test]
    fn real_chart_archive_parses() {
        use flate2::{write::GzEncoder, Compression};
        let yaml = b"apiVersion: v2\nname: demo\nversion: 0.0.1\n";
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::default()));
        let mut h = tar::Header::new_gnu();
        h.set_size(yaml.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, "demo/Chart.yaml", &yaml[..])
            .unwrap();
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        let c = HelmHandler::extract_chart_yaml(&bytes).unwrap();
        assert_eq!((c.name.as_str(), c.version.as_str()), ("demo", "0.0.1"));
    }
}
