//! Terraform registry (plan C3, CLOUD-011..014).
//!
//! Artifactory serves one registry per host: `/.well-known/terraform.json`
//! (no auth) points `modules.v1` / `providers.v1` at
//! `$AF/api/terraform/v1/{modules,providers}/` and `tfe.v2` / `state.v2` at
//! the state backend (`$AF/api/terraform/remote/v2`, served by
//! `compat::formats_ext::terraform`, the backend's one owner).
//! The repository is part of the registry namespace:
//!
//! - modules: `v1/modules/<repo>__<ns>/<name>/<provider>/versions` and
//!   `.../<version>/download` (`204`, `X-Terraform-Get` =
//!   `$AF/api/terraform/<repo>/v1/modules/download/<ns>/<name>/<provider>/<version>.zip`);
//! - providers: `v1/providers/<repo>-rt-ns-<ns>/<type>/versions` and
//!   `.../<version>/download/<os>/<arch>` (needs the repository's signing
//!   key pair, `primaryKeyPairRef`);
//! - network mirror: `<repo>/providers/<hostname>/<ns>/<type>/index.json`
//!   and `<version>.json`.
//!
//! Hosted repositories are read from their stored files: modules at
//! `<ns>/<name>/<provider>/<version>.zip`, providers at
//! `<ns>/<type>/<version>/terraform-provider-<type>_<version>_<os>_<arch>.zip`
//! (plus `_SHA256SUMS` and `_SHA256SUMS.sig`). A path deploy gets the
//! `terraform.*` properties. A remote lists module versions of its
//! `terraformRegistryUrl`.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::deploy::{Declared, Properties};
use crate::compat::error::ArtifactoryError;
use crate::models::repository::RepositoryType;

use super::super::hooks::{self, FmtRepo, FormatHooks};
use super::super::index::{props, store};
use super::super::keypairs;
use super::super::lang::{content_uri, readable, stored};
use super::super::urls;

/// Largest upstream version list read.
const UPSTREAM_CAP: usize = 8 << 20;

/// Default public registry of a terraform remote.
const PUBLIC_REGISTRY: &str = "https://registry.terraform.io";

pub struct TerraformHooks;

// ------------------------------------------------------------ discovery ----

/// The host discovery document, URLs under `af` (`.../artifactory`).
pub fn discovery_doc(af: &str) -> Value {
    let backend = format!("{af}/api/terraform/remote/v2");
    json!({
        "modules.v1": format!("{af}/api/terraform/v1/modules/"),
        "providers.v1": format!("{af}/api/terraform/v1/providers/"),
        "tfe.v2": backend,
        "tfe.v2.1": backend,
        "state.v2": backend,
    })
}

/// H17: `GET /.well-known/terraform.json` when no native default repository
/// is configured.
pub fn discovery(headers: &HeaderMap) -> Response {
    let base = crate::api::extractors::request_base_url_from_request(headers, None);
    let af = urls::Bases::new(&base).af;
    (StatusCode::OK, axum::Json(discovery_doc(&af))).into_response()
}

// ---------------------------------------------------------- coordinates ----

/// A module archive `<ns>/<name>/<provider>/<version>.zip`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub namespace: String,
    pub name: String,
    pub provider: String,
    pub version: String,
}

/// A provider package
/// `<ns>/<type>/<version>/terraform-provider-<type>_<version>_<os>_<arch>.zip`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderPkg {
    pub namespace: String,
    pub type_name: String,
    pub version: String,
    pub os: String,
    pub arch: String,
}

impl ProviderPkg {
    pub fn flavor(&self) -> String {
        format!("{}_{}", self.os, self.arch)
    }
}

fn segments(path: &str) -> Vec<&str> {
    path.trim_matches('/').split('/').collect()
}

fn valid(seg: &str) -> bool {
    !seg.is_empty() && seg != "." && seg != ".."
}

pub fn parse_module_path(path: &str) -> Option<Module> {
    let s = segments(path);
    let [ns, name, provider, file] = s.as_slice() else {
        return None;
    };
    let version = file.strip_suffix(".zip")?;
    [ns, name, provider, &version]
        .iter()
        .all(|v| valid(v))
        .then(|| Module {
            namespace: ns.to_string(),
            name: name.to_string(),
            provider: provider.to_string(),
            version: version.to_string(),
        })
}

pub fn parse_provider_path(path: &str) -> Option<ProviderPkg> {
    let s = segments(path);
    let [ns, type_name, version, file] = s.as_slice() else {
        return None;
    };
    let platform = file
        .strip_suffix(".zip")?
        .strip_prefix(&format!("terraform-provider-{type_name}_{version}_"))?;
    let (os, arch) = platform.split_once('_')?;
    [ns, type_name, version, &os, &arch]
        .iter()
        .all(|v| valid(v))
        .then(|| ProviderPkg {
            namespace: ns.to_string(),
            type_name: type_name.to_string(),
            version: version.to_string(),
            os: os.to_string(),
            arch: arch.to_string(),
        })
}

pub fn module_properties(m: &Module) -> Properties {
    vec![
        ("terraform.type".into(), vec!["module".into()]),
        ("terraform.namespace".into(), vec![m.namespace.clone()]),
        ("terraform.name".into(), vec![m.name.clone()]),
        ("terraform.provider".into(), vec![m.provider.clone()]),
        ("terraform.version".into(), vec![m.version.clone()]),
    ]
}

pub fn provider_properties(p: &ProviderPkg) -> Properties {
    vec![
        ("terraform.type".into(), vec!["provider".into()]),
        ("terraform.namespace".into(), vec![p.namespace.clone()]),
        ("terraform.name".into(), vec![p.type_name.clone()]),
        ("terraform.flavor".into(), vec![p.flavor()]),
        ("terraform.version".into(), vec![p.version.clone()]),
    ]
}

fn version_key(v: &str) -> (Vec<u64>, String) {
    let (core, pre) = v.split_once(['-', '+']).unwrap_or((v, ""));
    let nums = core.split('.').map(|n| n.parse().unwrap_or(0)).collect();
    // A release sorts after its pre-releases.
    let pre = if pre.is_empty() {
        "~".to_string()
    } else {
        pre.to_string()
    };
    (nums, pre)
}

fn sort_versions(mut v: Vec<String>) -> Vec<String> {
    v.sort_by_key(|a| version_key(a));
    v.dedup();
    v
}

/// The module versions document.
pub fn module_versions_doc(m: &Module, versions: &[String]) -> Value {
    json!({"modules": [{
        "source": format!("{}/{}/{}", m.namespace, m.name, m.provider),
        "versions": versions.iter().map(|v| json!({"version": v})).collect::<Vec<_>>(),
    }]})
}

/// The provider versions document: one entry per version, its platforms.
pub fn provider_versions_doc(pkgs: &[ProviderPkg]) -> Value {
    let mut by_version: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
    for p in pkgs {
        by_version
            .entry(p.version.clone())
            .or_default()
            .insert((p.os.clone(), p.arch.clone()));
    }
    let order = sort_versions(by_version.keys().cloned().collect());
    let versions: Vec<Value> = order
        .iter()
        .map(|v| {
            let platforms: Vec<Value> = by_version[v]
                .iter()
                .map(|(os, arch)| json!({"os": os, "arch": arch}))
                .collect();
            json!({"version": v, "protocols": ["5.0"], "platforms": platforms})
        })
        .collect();
    json!({ "versions": versions })
}

/// `(repo, namespace)` of `<repo>__<ns>`.
pub fn split_module_ns(s: &str) -> Option<(&str, &str)> {
    s.split_once("__")
        .filter(|(r, n)| !r.is_empty() && !n.is_empty())
}

/// `(repo, namespace)` of `<repo>-rt-ns-<ns>`.
pub fn split_provider_ns(s: &str) -> Option<(&str, &str)> {
    s.split_once("-rt-ns-")
        .filter(|(r, n)| !r.is_empty() && !n.is_empty())
}

// ---------------------------------------------------------------- routes ----

/// A registry request below `api/terraform/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    ModuleVersions {
        repo: String,
        ns: String,
        name: String,
        provider: String,
    },
    ModuleDownload {
        repo: String,
        module: Module,
    },
    /// `<repo>/v1/modules/download/<stored path>`
    ModuleArchive {
        repo: String,
        path: String,
    },
    ProviderVersions {
        repo: String,
        ns: String,
        type_name: String,
    },
    ProviderDownload {
        repo: String,
        pkg: ProviderPkg,
    },
    /// `<repo>/v1/providers/<ns>/<type>/<version>/SHA256SUMS.sig`
    ProviderSignature {
        repo: String,
        ns: String,
        type_name: String,
        version: String,
    },
    MirrorIndex {
        repo: String,
        ns: String,
        type_name: String,
    },
    MirrorVersion {
        repo: String,
        ns: String,
        type_name: String,
        version: String,
    },
}

/// The registry route of `api/terraform/<key>/<rest>` (decoded).
pub fn route(key: &str, rest: &str) -> Option<Route> {
    let s = segments(rest);
    let owned = |v: &str| v.to_string();
    if key == "v1" {
        return match s.as_slice() {
            ["modules", rn, name, provider, "versions"] => {
                let (repo, ns) = split_module_ns(rn)?;
                Some(Route::ModuleVersions {
                    repo: owned(repo),
                    ns: owned(ns),
                    name: owned(name),
                    provider: owned(provider),
                })
            }
            ["modules", rn, name, provider, version, "download"] => {
                let (repo, ns) = split_module_ns(rn)?;
                Some(Route::ModuleDownload {
                    repo: owned(repo),
                    module: Module {
                        namespace: owned(ns),
                        name: owned(name),
                        provider: owned(provider),
                        version: owned(version),
                    },
                })
            }
            ["providers", rn, type_name, "versions"] => {
                let (repo, ns) = split_provider_ns(rn)?;
                Some(Route::ProviderVersions {
                    repo: owned(repo),
                    ns: owned(ns),
                    type_name: owned(type_name),
                })
            }
            ["providers", rn, type_name, version, "download", os, arch] => {
                let (repo, ns) = split_provider_ns(rn)?;
                Some(Route::ProviderDownload {
                    repo: owned(repo),
                    pkg: ProviderPkg {
                        namespace: owned(ns),
                        type_name: owned(type_name),
                        version: owned(version),
                        os: owned(os),
                        arch: owned(arch),
                    },
                })
            }
            _ => None,
        };
    }
    let repo = owned(key);
    match s.as_slice() {
        ["v1", "modules", "download", path @ ..] if path.len() == 4 => {
            let path = path.join("/");
            parse_module_path(&path)?;
            Some(Route::ModuleArchive { repo, path })
        }
        ["v1", "providers", ns, type_name, version, "SHA256SUMS.sig"] => {
            Some(Route::ProviderSignature {
                repo,
                ns: owned(ns),
                type_name: owned(type_name),
                version: owned(version),
            })
        }
        ["providers", _host, ns, type_name, "index.json"] => Some(Route::MirrorIndex {
            repo,
            ns: owned(ns),
            type_name: owned(type_name),
        }),
        ["providers", _host, ns, type_name, file] => {
            let version = file.strip_suffix(".json")?;
            Some(Route::MirrorVersion {
                repo,
                ns: owned(ns),
                type_name: owned(type_name),
                version: owned(version),
            })
        }
        _ => None,
    }
}

fn json_ok(doc: Value) -> Response {
    (StatusCode::OK, axum::Json(doc)).into_response()
}

fn not_found(what: &str) -> Response {
    ArtifactoryError::not_found(format!("{what} not found")).into_response()
}

/// `api/terraform/<key>/<rest>`: the registry, mirror and backend APIs.
/// `Err` gives the request back for the native route.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return Err(Box::new(request));
    }
    let decoded = urlencoding::decode(rest)
        .map(|r| r.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    let Some(route) = route(key, &decoded) else {
        return Err(Box::new(request));
    };
    let repo_key = match &route {
        Route::ModuleVersions { repo, .. }
        | Route::ModuleDownload { repo, .. }
        | Route::ModuleArchive { repo, .. }
        | Route::ProviderVersions { repo, .. }
        | Route::ProviderDownload { repo, .. }
        | Route::ProviderSignature { repo, .. }
        | Route::MirrorIndex { repo, .. }
        | Route::MirrorVersion { repo, .. } => repo.clone(),
    };
    let Some(repo) = hooks::repo(state, &repo_key)
        .await
        .filter(|r| r.package_type == "terraform")
    else {
        return Ok(ArtifactoryError::not_found(format!(
            "Repository '{repo_key}' not found or not a terraform repository"
        ))
        .into_response());
    };
    if let Err(refusal) = readable(request.headers(), &repo.key).await {
        return Ok(refusal);
    }
    let af = urls::Bases::of_request(request.headers(), request.uri()).af;
    Ok(answer(state, &repo, route, &af, request).await)
}

async fn answer(
    state: &SharedState,
    repo: &FmtRepo,
    route: Route,
    af: &str,
    request: Request,
) -> Response {
    match route {
        Route::ModuleVersions {
            ns, name, provider, ..
        } => {
            let probe = Module {
                namespace: ns,
                name,
                provider,
                version: String::new(),
            };
            match module_versions(state, repo, &probe).await {
                Ok(v) if !v.is_empty() => json_ok(module_versions_doc(&probe, &v)),
                Ok(_) => not_found("Module"),
                Err(resp) => resp,
            }
        }
        Route::ModuleDownload { module, .. } => {
            let known = module_versions(state, repo, &module)
                .await
                .map(|v| v.contains(&module.version));
            match known {
                Ok(true) => {
                    let location = format!(
                        "{af}/api/terraform/{}/v1/modules/download/{}/{}/{}/{}.zip",
                        repo.key, module.namespace, module.name, module.provider, module.version
                    );
                    Response::builder()
                        .status(StatusCode::NO_CONTENT)
                        .header("X-Terraform-Get", location)
                        .body(Body::empty())
                        .unwrap_or_default()
                }
                Ok(false) => not_found("Module version"),
                Err(resp) => resp,
            }
        }
        Route::ModuleArchive { path, .. } => stored(request, &content_uri(&repo.key, &path)).await,
        Route::ProviderVersions { ns, type_name, .. } => {
            let pkgs = provider_packages(state, repo, &ns, &type_name).await;
            if pkgs.is_empty() {
                return not_found("Provider");
            }
            json_ok(provider_versions_doc(
                &pkgs.into_iter().map(|(p, _, _)| p).collect::<Vec<_>>(),
            ))
        }
        Route::ProviderDownload { pkg, .. } => provider_download(state, repo, &pkg, af).await,
        Route::ProviderSignature {
            ns,
            type_name,
            version,
            ..
        } => provider_signature(state, repo, &ns, &type_name, &version).await,
        Route::MirrorIndex { ns, type_name, .. } => {
            let pkgs = provider_packages(state, repo, &ns, &type_name).await;
            if pkgs.is_empty() {
                return not_found("Provider");
            }
            let versions: serde_json::Map<String, Value> = pkgs
                .iter()
                .map(|(p, _, _)| (p.version.clone(), json!({})))
                .collect();
            json_ok(json!({ "versions": versions }))
        }
        Route::MirrorVersion {
            ns,
            type_name,
            version,
            ..
        } => {
            let pkgs = provider_packages(state, repo, &ns, &type_name).await;
            let archives: serde_json::Map<String, Value> = pkgs
                .iter()
                .filter(|(p, _, _)| p.version == version)
                .map(|(p, path, sha)| {
                    (
                        p.flavor(),
                        json!({
                            "url": format!("{af}/{}/{path}", repo.key),
                            "hashes": [format!("zh:{sha}")],
                        }),
                    )
                })
                .collect();
            if archives.is_empty() {
                return not_found("Provider version");
            }
            json_ok(json!({ "archives": archives }))
        }
    }
}

/// The repositories whose files a hosted listing of `repo` reads.
async fn hosted_ids(state: &SharedState, repo: &FmtRepo) -> Vec<Uuid> {
    match repo.rclass.as_str() {
        "virtual" => proxy_helpers::fetch_virtual_members(&state.db, repo.id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.repo_type != RepositoryType::Remote)
            .map(|m| m.id)
            .collect(),
        "remote" => Vec::new(),
        _ => vec![repo.id],
    }
}

/// `(path, sha256)` of the live files of `ids` below `prefix`.
async fn files_under(state: &SharedState, ids: &[Uuid], prefix: &str) -> Vec<(String, String)> {
    arsenal_store::query_as(
        "SELECT path, checksum_sha256 FROM artifacts \
         WHERE repository_id = ANY($1) AND is_deleted = false \
           AND left(path, length($2)) = $2 \
         ORDER BY path",
    )
    .bind(ids)
    .bind(prefix)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default()
}

/// The versions of a module: hosted files, or the remote's registry.
async fn module_versions(
    state: &SharedState,
    repo: &FmtRepo,
    m: &Module,
) -> Result<Vec<String>, Response> {
    if repo.rclass == "remote" {
        return remote_module_versions(state, repo, m).await;
    }
    let prefix = format!("{}/{}/{}/", m.namespace, m.name, m.provider);
    let ids = hosted_ids(state, repo).await;
    let found = files_under(state, &ids, &prefix)
        .await
        .into_iter()
        .filter_map(|(path, _)| parse_module_path(&path).map(|m| m.version))
        .collect();
    Ok(sort_versions(found))
}

/// The `terraformRegistryUrl` of a remote.
pub fn registry_url(config: &Value) -> String {
    config
        .get("terraformRegistryUrl")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(PUBLIC_REGISTRY)
        .trim_end_matches('/')
        .to_string()
}

/// The versions upstream lists (`modules[].versions[].version`).
pub fn upstream_versions(doc: &Value) -> Vec<String> {
    doc.get("modules")
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("versions").and_then(|v| v.as_array()))
        .flatten()
        .filter_map(|v| v.get("version").and_then(|v| v.as_str()).map(String::from))
        .collect()
}

async fn remote_module_versions(
    state: &SharedState,
    repo: &FmtRepo,
    m: &Module,
) -> Result<Vec<String>, Response> {
    let Some(proxy) = state.proxy_service.as_deref() else {
        return Ok(Vec::new());
    };
    let registry = registry_url(&repo.config);
    let path = format!(
        "v1/modules/{}/{}/{}/versions",
        m.namespace, m.name, m.provider
    );
    match proxy_helpers::proxy_fetch_capped(
        proxy,
        repo.id,
        &repo.key,
        &registry,
        &path,
        UPSTREAM_CAP,
    )
    .await
    {
        Ok((bytes, _)) => {
            let doc: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            Ok(sort_versions(upstream_versions(&doc)))
        }
        Err(resp) if resp.status() == StatusCode::NOT_FOUND => Ok(Vec::new()),
        Err(resp) => Err(crate::compat::content::translate(&Method::GET, resp).await),
    }
}

/// `(package, path, sha256)` of the hosted packages of a provider.
async fn provider_packages(
    state: &SharedState,
    repo: &FmtRepo,
    ns: &str,
    type_name: &str,
) -> Vec<(ProviderPkg, String, String)> {
    let ids = hosted_ids(state, repo).await;
    files_under(state, &ids, &format!("{ns}/{type_name}/"))
        .await
        .into_iter()
        .filter_map(|(path, sha)| parse_provider_path(&path).map(|p| (p, path, sha)))
        .collect()
}

fn shasums_name(type_name: &str, version: &str) -> String {
    format!("terraform-provider-{type_name}_{version}_SHA256SUMS")
}

/// The refusal of a provider download from a repository without a signing
/// key pair.
pub fn unsigned_refusal(key: &str) -> String {
    format!(
        "Failed to download provider: no signing key pair is assigned to repository '{key}' \
         (set a GPG key pair as primaryKeyPairRef)"
    )
}

/// The 16-hex key id of an armored public key.
fn gpg_key_id(armored: &str) -> String {
    super::super::sign::import_armored_public(armored)
        .map(|k| {
            use pgp::types::PublicKeyTrait;
            let fp = hex::encode_upper(k.fingerprint().as_bytes());
            fp[fp.len().saturating_sub(16)..].to_string()
        })
        .unwrap_or_default()
}

async fn provider_download(
    state: &SharedState,
    repo: &FmtRepo,
    pkg: &ProviderPkg,
    af: &str,
) -> Response {
    let found = provider_packages(state, repo, &pkg.namespace, &pkg.type_name)
        .await
        .into_iter()
        .find(|(p, _, _)| p == pkg);
    let Some((_, path, sha)) = found else {
        return not_found("Provider package");
    };
    let pair = match keypairs::for_repo(state, &repo.key).await {
        Ok(Some(pair)) if pair.pair_type == keypairs::PairType::Gpg => pair,
        Ok(_) => return ArtifactoryError::bad_request(unsigned_refusal(&repo.key)).into_response(),
        Err(e) => {
            return ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                .into_response()
        }
    };
    let dir = format!("{}/{}/{}", pkg.namespace, pkg.type_name, pkg.version);
    json_ok(json!({
        "protocols": ["5.0"],
        "os": pkg.os,
        "arch": pkg.arch,
        "filename": store::file_name(&path),
        "download_url": format!("{af}/{}/{path}", repo.key),
        "shasums_url": format!("{af}/{}/{dir}/{}", repo.key, shasums_name(&pkg.type_name, &pkg.version)),
        "shasums_signature_url": format!(
            "{af}/api/terraform/{}/v1/providers/{dir}/SHA256SUMS.sig", repo.key
        ),
        "shasum": sha,
        "signing_keys": {"gpg_public_keys": [{
            "key_id": gpg_key_id(&pair.public_key),
            "ascii_armor": pair.public_key,
        }]},
    }))
}

/// The binary detached signature of a stored `SHA256SUMS`, made with the
/// repository's key pair.
async fn provider_signature(
    state: &SharedState,
    repo: &FmtRepo,
    ns: &str,
    type_name: &str,
    version: &str,
) -> Response {
    let path = format!(
        "{ns}/{type_name}/{version}/{}",
        shasums_name(type_name, version)
    );
    let sums = match store::read(state, &repo.key, &path).await {
        Ok(Some(b)) => b,
        Ok(None) => return not_found("SHA256SUMS"),
        Err(e) => {
            return ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response()
        }
    };
    let pair = match keypairs::for_repo(state, &repo.key).await {
        Ok(Some(pair)) => pair,
        _ => return ArtifactoryError::bad_request(unsigned_refusal(&repo.key)).into_response(),
    };
    let signed = pair.detached(&sums).and_then(|armored| {
        crate::api::handlers::terraform::dearmor_signature(&armored).map_err(|e| e.to_string())
    });
    match signed {
        Ok(sig) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(Body::from(sig))
            .unwrap_or_default(),
        Err(e) => ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

// ----------------------------------------------------------------- hooks ----

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

/// The `terraform.*` properties of a stored path, by the repository's
/// `terraformType` (a path of the other shape gets none).
pub fn path_properties(config: &Value, path: &str) -> Option<Properties> {
    let kind = config
        .get("terraformType")
        .and_then(|v| v.as_str())
        .unwrap_or("MODULE");
    if kind.eq_ignore_ascii_case("PROVIDER") {
        parse_provider_path(path).map(|p| provider_properties(&p))
    } else {
        parse_module_path(path).map(|m| module_properties(&m))
    }
}

#[async_trait]
impl FormatHooks for TerraformHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if !hosted(&repo.rclass) {
            return;
        }
        let path = path.trim_start_matches('/');
        let Some(p) = path_properties(&repo.config, path) else {
            return;
        };
        if let Err(e) = props::set(state, &repo.key, path, &p).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Terraform properties not set");
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_points_at_the_artifactory_apis() {
        let d = discovery_doc("http://h/artifactory");
        assert_eq!(
            d["modules.v1"],
            "http://h/artifactory/api/terraform/v1/modules/"
        );
        assert_eq!(
            d["providers.v1"],
            "http://h/artifactory/api/terraform/v1/providers/"
        );
        assert_eq!(d["tfe.v2"], "http://h/artifactory/api/terraform/remote/v2");
        assert_eq!(d["state.v2"], d["tfe.v2"]);
    }

    #[test]
    fn discovery_answers_from_the_host_header() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "reg.example:8080".parse().unwrap());
        assert_eq!(discovery(&h).status(), StatusCode::OK);
    }

    #[test]
    fn module_paths_parse() {
        let m = parse_module_path("ns/mod/aws/1.0.0.zip").unwrap();
        assert_eq!(
            (
                m.namespace.as_str(),
                m.name.as_str(),
                m.provider.as_str(),
                m.version.as_str()
            ),
            ("ns", "mod", "aws", "1.0.0")
        );
        assert!(parse_module_path("ns/mod/aws/1.0.0.tgz").is_none());
        assert!(parse_module_path("ns/mod/1.0.0.zip").is_none());
        assert!(parse_module_path("a/ns/mod/aws/1.0.0.zip").is_none());
        let p = module_properties(&m);
        assert_eq!(p[0], ("terraform.type".into(), vec!["module".into()]));
        assert_eq!(p.len(), 5);
    }

    #[test]
    fn provider_paths_parse() {
        let p = parse_provider_path("ns/null/1.0.0/terraform-provider-null_1.0.0_linux_amd64.zip")
            .unwrap();
        assert_eq!((p.os.as_str(), p.arch.as_str()), ("linux", "amd64"));
        assert_eq!(p.flavor(), "linux_amd64");
        let props = provider_properties(&p);
        assert!(props.contains(&("terraform.flavor".into(), vec!["linux_amd64".into()])));
        assert!(props.contains(&("terraform.type".into(), vec!["provider".into()])));
        assert!(
            parse_provider_path("ns/null/1.0.0/terraform-provider-null_1.0.0_SHA256SUMS").is_none()
        );
        assert!(
            parse_provider_path("ns/null/1.0.0/terraform-provider-x_1.0.0_linux_amd64.zip")
                .is_none()
        );
        assert!(
            parse_provider_path("ns/null/1.0.0/terraform-provider-null_1.0.0_linux.zip").is_none()
        );
    }

    #[test]
    fn properties_follow_the_terraform_type() {
        let module = json!({"terraformType": "MODULE"});
        let provider = json!({"terraformType": "PROVIDER"});
        let zip = "ns/null/1.0.0/terraform-provider-null_1.0.0_linux_amd64.zip";
        assert!(path_properties(&provider, zip).is_some());
        // In a MODULE repository any `<a>/<b>/<c>/<v>.zip` is a module.
        assert_eq!(path_properties(&module, zip).unwrap()[0].1, vec!["module"]);
        assert!(path_properties(&json!({}), "a/b/c/1.0.zip").is_some());
        assert!(path_properties(&provider, "a/b/c/1.0.zip").is_none());
    }

    #[test]
    fn namespaces_split_off_the_repository() {
        assert_eq!(split_module_ns("repo__ns"), Some(("repo", "ns")));
        assert_eq!(split_module_ns("repo-x__ns"), Some(("repo-x", "ns")));
        assert_eq!(split_module_ns("__ns"), None);
        assert_eq!(split_module_ns("repo"), None);
        assert_eq!(split_provider_ns("r-1-rt-ns-hc"), Some(("r-1", "hc")));
        assert_eq!(split_provider_ns("r-rt-ns-"), None);
    }

    #[test]
    fn routes_cover_the_registry() {
        assert!(matches!(
            route("v1", "modules/r__ns/n/p/versions"),
            Some(Route::ModuleVersions { ref repo, .. }) if repo == "r"
        ));
        assert!(matches!(
            route("v1", "modules/r__ns/n/p/1.0.0/download"),
            Some(Route::ModuleDownload { ref module, .. }) if module.version == "1.0.0"
        ));
        assert!(matches!(
            route("v1", "providers/r-rt-ns-ns/t/versions"),
            Some(Route::ProviderVersions { ref type_name, .. }) if type_name == "t"
        ));
        assert!(matches!(
            route("v1", "providers/r-rt-ns-ns/t/1.0/download/linux/amd64"),
            Some(Route::ProviderDownload { ref pkg, .. }) if pkg.arch == "amd64"
        ));
        assert_eq!(
            route("r", "v1/modules/download/ns/n/p/1.0.zip"),
            Some(Route::ModuleArchive {
                repo: "r".into(),
                path: "ns/n/p/1.0.zip".into()
            })
        );
        assert!(route("r", "v1/modules/download/ns/n/p/1.0.tgz").is_none());
        assert!(matches!(
            route("r", "v1/providers/ns/t/1.0/SHA256SUMS.sig"),
            Some(Route::ProviderSignature { .. })
        ));
        assert!(matches!(
            route("r", "providers/registry.terraform.io/ns/t/index.json"),
            Some(Route::MirrorIndex { .. })
        ));
        assert!(matches!(
            route("r", "providers/registry.terraform.io/ns/t/1.0.0.json"),
            Some(Route::MirrorVersion { ref version, .. }) if version == "1.0.0"
        ));
        assert!(route("v1", "modules/nosplit/n/p/versions").is_none());
        assert!(route("r", "v1/modules/ns/n/p/versions").is_none());
    }

    #[test]
    fn versions_sort_semantically() {
        let v = sort_versions(vec![
            "1.10.0".into(),
            "1.2.0".into(),
            "1.2.0-rc1".into(),
            "1.2.0".into(),
        ]);
        assert_eq!(v, vec!["1.2.0-rc1", "1.2.0", "1.10.0"]);
    }

    #[test]
    fn version_documents() {
        let m = parse_module_path("ns/n/p/1.0.0.zip").unwrap();
        let d = module_versions_doc(&m, &["1.0.0".into(), "1.1.0".into()]);
        assert_eq!(d["modules"][0]["versions"][1]["version"], "1.1.0");
        assert_eq!(d["modules"][0]["source"], "ns/n/p");
        let pkgs: Vec<ProviderPkg> = [
            "ns/t/1.0.0/terraform-provider-t_1.0.0_linux_amd64.zip",
            "ns/t/1.0.0/terraform-provider-t_1.0.0_darwin_arm64.zip",
            "ns/t/0.9.0/terraform-provider-t_0.9.0_linux_amd64.zip",
        ]
        .iter()
        .filter_map(|p| parse_provider_path(p))
        .collect();
        let d = provider_versions_doc(&pkgs);
        assert_eq!(d["versions"][0]["version"], "0.9.0");
        assert_eq!(
            d["versions"][1]["platforms"],
            json!([{"os":"darwin","arch":"arm64"},{"os":"linux","arch":"amd64"}])
        );
    }

    #[test]
    fn upstream_versions_are_read_from_the_registry_document() {
        let doc = json!({"modules":[{"versions":[{"version":"0.1.0"},{"version":"0.2.0"}]}]});
        assert_eq!(upstream_versions(&doc), vec!["0.1.0", "0.2.0"]);
        assert!(upstream_versions(&json!({})).is_empty());
        assert_eq!(registry_url(&json!({})), PUBLIC_REGISTRY);
        assert_eq!(
            registry_url(&json!({"terraformRegistryUrl": "https://r.example/"})),
            "https://r.example"
        );
    }

    #[test]
    fn unsigned_refusal_names_the_key_pair() {
        let m = unsigned_refusal("k");
        assert!(m.contains("signing key pair"), "{m}");
        assert!(gpg_key_id("garbage").is_empty());
    }
}
