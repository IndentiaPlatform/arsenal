//! Hex (plan L7): the signed registry of `$AF/api/hex/<key>/...`.
//!
//! A tarball stored in a local repository under `tarballs/` is indexed
//! from its own `metadata.config` and `CHECKSUM` ([`HexHooks`]). The row
//! gets the package name, version and the native hex publish metadata, so
//! the native tarball route serves it unchanged.
//!
//! The registry resources `names`, `versions` and `packages/<n>` are signed
//! with the repository's `primaryKeyPairRef` (an RSA key pair, SHA-512 as
//! `mix` verifies). They are written into the repository as generated files
//! under `.hex/` by the index queue, after a deploy or a reindex. Without a
//! key pair nothing is written and the resources answer `404`, as on the
//! original. Remotes and virtuals stay native.

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use crate::api::handlers::hex as native;
use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::store;
use crate::compat::formats::keypairs;
use crate::formats::hex_registry::{self, HexRelease};
use crate::services::signing_service::RsaDigest;

use super::readable;

/// Where the generated registry resources live.
const INDEX_DIR: &str = ".hex";

/// A registry resource this module serves for hosted repositories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resource {
    Names,
    Versions,
    Package(String),
}

impl Resource {
    /// The generated file of the resource.
    pub fn path(&self) -> String {
        match self {
            Resource::Names => format!("{INDEX_DIR}/names"),
            Resource::Versions => format!("{INDEX_DIR}/versions"),
            Resource::Package(n) => format!("{INDEX_DIR}/packages/{n}"),
        }
    }
}

/// The resource `<method> <rest>` asks for, `None` for what the native
/// handler serves (tarballs, publish, public key).
pub fn parse(method: &Method, rest: &str) -> Option<Resource> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    match rest.trim_matches('/') {
        "names" => Some(Resource::Names),
        "versions" => Some(Resource::Versions),
        r => r
            .strip_prefix("packages/")
            .filter(|n| !n.is_empty() && !n.contains('/'))
            .map(|n| Resource::Package(n.to_string())),
    }
}

/// A request outside the registry resources this module answers itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Extra {
    /// `public_key`: the configured `hexPublicKey` of a remote.
    PublicKey,
    /// `repos/<org>/{names,versions,tarballs/<file>}`: organisation routes.
    Organisation,
    /// `installs/<resource>`.
    Installs,
}

/// The [`Extra`] request `<method> <rest>` is, if any.
pub fn extra(method: &Method, rest: &str) -> Option<Extra> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let rest = rest.trim_matches('/');
    if rest == "public_key" {
        return Some(Extra::PublicKey);
    }
    if let Some(r) = rest.strip_prefix("installs/") {
        return (!r.is_empty()).then_some(Extra::Installs);
    }
    let org = rest.strip_prefix("repos/")?;
    let (name, resource) = org.split_once('/')?;
    let resource_ok = matches!(resource, "names" | "versions")
        || resource
            .strip_prefix("tarballs/")
            .is_some_and(|f| !f.is_empty() && !f.contains('/'));
    (!name.is_empty() && resource_ok).then_some(Extra::Organisation)
}

/// A route only remotes serve, answered on a hosted repository.
fn not_supported() -> Response {
    ArtifactoryError::new(StatusCode::NOT_IMPLEMENTED, "Not supported").into_response()
}

/// The `hexPublicKey` PEM of a remote's configuration, `None` when unset.
pub fn configured_public_key(config: &Value) -> Option<&str> {
    config
        .get("hexPublicKey")
        .and_then(Value::as_str)
        .filter(|k| !k.trim().is_empty())
}

/// Whether a repository configuration names an RSA key pair.
fn has_key_pair(config: &Value) -> bool {
    config
        .get("primaryKeyPairRef")
        .and_then(Value::as_str)
        .is_some_and(|k| !k.trim().is_empty())
}

/// A stored file the indexer reads: `tarballs/<file>.tar`.
pub fn is_tarball(path: &str) -> bool {
    path.trim_start_matches('/')
        .strip_prefix("tarballs/")
        .and_then(|f| f.strip_suffix(".tar"))
        .is_some_and(|stem| !stem.is_empty() && !stem.contains('/'))
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

// ------------------------------------------------------------------ serve ----

/// Answer a registry resource of a hosted hex repository from its
/// generated file, the routes only remotes serve (`501` on a hosted one)
/// and a remote's `public_key`; `Err` hands the request to the native
/// handler.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let extra = extra(request.method(), rest);
    let resource = parse(request.method(), rest);
    if extra.is_none() && resource.is_none() {
        return Err(Box::new(request));
    }
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "hex")
    else {
        return Err(Box::new(request));
    };
    let hosted = hosted(&repo.rclass);
    let remote = repo.rclass == "remote";
    if !hosted && !remote {
        return Err(Box::new(request));
    }
    if let Err(resp) = readable(request.headers(), key).await {
        return Ok(resp);
    }
    if let Some(extra) = extra {
        return match (extra, hosted) {
            (_, true) => Ok(not_supported()),
            // A remote created without the key reads back the hex.pm default
            // (`types::overlay_defaults`), so that is the key it serves.
            (Extra::PublicKey, false) => {
                let pem = configured_public_key(&repo.config)
                    .unwrap_or(super::super::types::HEX_PM_PUBLIC_KEY);
                Ok((
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/plain")],
                    pem.to_string(),
                )
                    .into_response())
            }
            _ => Err(Box::new(request)),
        };
    }
    let Some(resource) = resource else {
        return Err(Box::new(request));
    };
    if remote {
        // A remote signs the registry resources it serves with its own key.
        return if has_key_pair(&repo.config) {
            Err(Box::new(request))
        } else {
            Ok(
                ArtifactoryError::bad_request("RSA key pair is not found for the repository")
                    .into_response(),
            )
        };
    }
    let not_found = || ArtifactoryError::not_found("Not Found").into_response();
    Ok(
        match store::read(state, &repo.key, &resource.path()).await {
            Ok(Some(body)) => {
                let body = if request.method() == Method::HEAD {
                    Bytes::new()
                } else {
                    body
                };
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, hex_registry::REGISTRY_CONTENT_TYPE)],
                    body,
                )
                    .into_response()
            }
            Ok(None) => not_found(),
            Err(e) => {
                tracing::warn!(error = %e, key, "Hex registry resource not readable");
                not_found()
            }
        },
    )
}

// ------------------------------------------------------------------ index ----

/// Index the tarball stored at `path` from its own metadata. `Ok(false)`
/// for anything that is not a readable hex tarball.
async fn index_stored(state: &SharedState, repo: &FmtRepo, path: &str) -> Result<bool, String> {
    let path = path.trim_start_matches('/');
    if !is_tarball(path) || !hosted(&repo.rclass) {
        return Ok(false);
    }
    let Some(bytes) = store::read(state, &repo.key, path).await? else {
        return Ok(false);
    };
    let Some(metadata) = tokio::task::spawn_blocking(move || tarball_metadata(&bytes))
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(false);
    };
    let (name, version) = (
        metadata["name"].as_str().unwrap_or_default().to_string(),
        metadata["version"].as_str().unwrap_or_default().to_string(),
    );
    let row: Option<(Uuid,)> = arsenal_store::query_as(
        "UPDATE artifacts SET name = $3, version = $4 \
         WHERE repository_id = $1 AND path = $2 AND is_deleted = false RETURNING id",
    )
    .bind(repo.id)
    .bind(path)
    .bind(&name)
    .bind(&version)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((artifact_id,)) = row else {
        return Err(format!("{path} is not stored"));
    };
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'hex', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET format = 'hex', metadata = $2",
    )
    .bind(artifact_id)
    .bind(&metadata)
    .execute(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(true)
}

/// The native publish metadata of a hex tarball (name, version, inner
/// checksum, requirements); `None` when it is not a valid hex package.
pub fn tarball_metadata(bytes: &[u8]) -> Option<Value> {
    let (name, version) = native::extract_name_version_from_tarball(bytes).ok()?;
    let (inner, requirements) =
        native::publishable_registry_facts(native::extract_registry_facts_from_tarball(bytes))
            .ok()?;
    (!name.is_empty() && !version.is_empty())
        .then(|| native::build_hex_publish_metadata(&name, &version, &inner, &requirements))
}

/// One indexed release.
#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    pub version: String,
    pub created_at: DateTime<Utc>,
    pub sha256: String,
    pub metadata: Value,
}

type RowTuple = (String, Option<String>, DateTime<Utc>, Option<String>, Value);

async fn rows(state: &SharedState, repo_id: Uuid) -> Result<Vec<Row>, String> {
    let rows: Vec<RowTuple> = arsenal_store::query_as(
        "SELECT a.name, a.version, a.created_at, btrim(a.checksum_sha256::text), m.metadata \
             FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND a.is_deleted = false AND m.format = 'hex' \
             ORDER BY a.created_at, a.path",
    )
    .bind(repo_id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter_map(|(name, version, created_at, sha256, metadata)| {
            Some(Row {
                name,
                version: version.filter(|v| !v.is_empty())?,
                created_at,
                sha256: sha256.unwrap_or_default(),
                metadata,
            })
        })
        .collect())
}

/// The unsigned payloads of every registry resource of `repository`.
pub fn payloads(repository: &str, rows: &[Row]) -> Vec<(Resource, Vec<u8>)> {
    let names: Vec<(String, DateTime<Utc>)> = rows
        .iter()
        .map(|r| (r.name.clone(), r.created_at))
        .collect();
    let names = native::canonical_hex_names(&names);
    let versions: Vec<(String, String, DateTime<Utc>)> = rows
        .iter()
        .map(|r| (r.name.clone(), r.version.clone(), r.created_at))
        .collect();
    let versions = native::canonical_hex_versions(&versions);
    let mut out = vec![
        (
            Resource::Names,
            hex_registry::encode_names_payload(repository, &names),
        ),
        (
            Resource::Versions,
            hex_registry::encode_versions_payload(repository, &versions),
        ),
    ];
    for (name, package_versions) in &versions {
        let releases: Vec<HexRelease> = package_versions
            .iter()
            .filter_map(|v| {
                let row = rows
                    .iter()
                    .rev()
                    .find(|r| r.name.eq_ignore_ascii_case(name) && &r.version == v)?;
                let (inner_checksum, dependencies) =
                    native::release_facts_from_metadata(Some(&row.metadata))?;
                Some(HexRelease {
                    version: v.clone(),
                    inner_checksum,
                    outer_checksum: hex_registry::decode_outer_checksum(&row.sha256).ok()?,
                    dependencies,
                })
            })
            .collect();
        out.push((
            Resource::Package(name.clone()),
            hex_registry::encode_package_payload(repository, name, &releases),
        ));
    }
    out
}

/// Rewrite the signed registry resources; remove them without an RSA key
/// pair.
async fn write_registry(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    let pair = keypairs::for_repo(state, &repo.key)
        .await
        .map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    if let Some(pair) = pair.filter(|p| p.pair_type == keypairs::PairType::Rsa) {
        let rows = rows(state, repo.id).await?;
        for (resource, payload) in payloads(&repo.key, &rows) {
            let signature = pair.rsa(&payload, RsaDigest::Sha512)?;
            let body = hex_registry::signed_gzip(payload, signature).map_err(|e| e.to_string())?;
            let path = resource.path();
            store::write(
                state,
                &repo.key,
                &path,
                Bytes::from(body),
                hex_registry::REGISTRY_CONTENT_TYPE,
            )
            .await?;
            written.push(path);
        }
    }
    store::prune(state, &repo.key, repo.id, INDEX_DIR, &written).await
}

/// Hooks of `hex` repositories.
pub struct HexHooks;

#[async_trait]
impl FormatHooks for HexHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        if let Err(e) = index_stored(state, repo, path).await {
            tracing::warn!(error = %e, key = %repo.key, path, "Hex tarball not indexed");
        }
    }

    fn index_scope(&self, path: &str) -> Option<String> {
        let path = path.trim_matches('/');
        (is_tarball(path) || path == "tarballs" || path.is_empty()).then(String::new)
    }

    /// Index the tarballs without hex metadata, then rewrite the registry.
    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        if !hosted(&repo.rclass) {
            return Ok(());
        }
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT a.path FROM artifacts a \
             LEFT JOIN artifact_metadata m ON m.artifact_id = a.id \
             WHERE a.repository_id = $1 AND a.path LIKE 'tarballs/%.tar' \
               AND a.is_deleted = false AND (m.artifact_id IS NULL OR m.format <> 'hex')",
        )
        .bind(repo.id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        for path in paths.iter().filter(|p| is_tarball(p)) {
            index_stored(state, repo, path).await?;
        }
        write_registry(state, repo).await
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use std::io::Read;

    #[test]
    fn resources() {
        let get = Method::GET;
        assert_eq!(parse(&get, "names"), Some(Resource::Names));
        assert_eq!(parse(&Method::HEAD, "versions/"), Some(Resource::Versions));
        assert_eq!(
            parse(&get, "packages/ep"),
            Some(Resource::Package("ep".into()))
        );
        assert_eq!(parse(&get, "packages/"), None);
        assert_eq!(parse(&get, "packages/a/b"), None);
        assert_eq!(parse(&get, "tarballs/ep-1.0.0.tar"), None);
        assert_eq!(parse(&Method::POST, "names"), None);
        assert_eq!(Resource::Names.path(), ".hex/names");
        assert_eq!(Resource::Versions.path(), ".hex/versions");
        assert_eq!(Resource::Package("ep".into()).path(), ".hex/packages/ep");
    }

    #[test]
    fn extras() {
        let get = Method::GET;
        assert_eq!(extra(&get, "public_key"), Some(Extra::PublicKey));
        assert_eq!(extra(&get, "installs/hex-1.x.csv"), Some(Extra::Installs));
        assert_eq!(extra(&get, "installs/"), None);
        for p in [
            "repos/acme/names",
            "repos/acme/versions",
            "repos/acme/tarballs/x-1.0.0.tar",
        ] {
            assert_eq!(extra(&get, p), Some(Extra::Organisation), "{p}");
        }
        assert_eq!(extra(&get, "repos/acme/other"), None);
        assert_eq!(extra(&get, "repos//names"), None);
        assert_eq!(extra(&Method::POST, "public_key"), None);
        assert_eq!(extra(&get, "names"), None);
        let cfg = serde_json::json!({"hexPublicKey": "-----BEGIN PUBLIC KEY-----"});
        assert!(configured_public_key(&cfg).is_some());
        assert!(configured_public_key(&serde_json::json!({"hexPublicKey": " "})).is_none());
        assert!(!has_key_pair(&cfg));
        assert!(has_key_pair(
            &serde_json::json!({"primaryKeyPairRef": "kp"})
        ));
    }

    #[test]
    fn tarball_paths() {
        assert!(is_tarball("tarballs/ep-0.1.0.tar"));
        assert!(is_tarball("/tarballs/ep-0.1.0.tar"));
        assert!(!is_tarball("tarballs/.tar"));
        assert!(!is_tarball("tarballs/a/ep-0.1.0.tar"));
        assert!(!is_tarball("ep/0.1.0/ep-0.1.0.tar"));
        assert!(!is_tarball("tarballs/ep-0.1.0.tar.gz"));
        assert_eq!(
            HexHooks.index_scope("tarballs/ep-1.tar"),
            Some(String::new())
        );
        assert_eq!(HexHooks.index_scope("tarballs"), Some(String::new()));
        assert_eq!(HexHooks.index_scope(".hex/names"), None);
    }

    fn tar(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in members {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, name, *data).unwrap();
        }
        b.into_inner().unwrap()
    }

    const CHECKSUM: &str = "6A8E2BA8F0B7F6B3B2D2F1C4E1C6F4B1C2D3E4F5A6B7C8D9E0F1A2B3C4D5E6F7";

    fn package(name: &str) -> Vec<u8> {
        let config = format!(
            "{{<<\"name\">>,<<\"{name}\">>}}.\n{{<<\"version\">>,<<\"0.1.0\">>}}.\n{{<<\"requirements\">>,[]}}.\n"
        );
        tar(&[
            ("VERSION", b"3"),
            ("CHECKSUM", CHECKSUM.as_bytes()),
            ("metadata.config", config.as_bytes()),
            ("contents.tar.gz", b""),
        ])
    }

    #[test]
    fn tarballs_carry_the_native_publish_metadata() {
        let m = tarball_metadata(&package("ephex")).unwrap();
        assert_eq!(m["name"], "ephex");
        assert_eq!(m["version"], "0.1.0");
        assert_eq!(m["inner_checksum"], CHECKSUM);
        assert!(tarball_metadata(b"not a tar").is_none());
        let no_checksum = tar(&[("metadata.config", b"{<<\"name\">>,<<\"a\">>}.\n")]);
        assert!(tarball_metadata(&no_checksum).is_none());
    }

    #[test]
    fn payloads_name_every_package() {
        let row = |name: &str, version: &str| Row {
            name: name.into(),
            version: version.into(),
            created_at: Utc::now(),
            sha256: "ab".repeat(32),
            metadata: tarball_metadata(&package(name)).unwrap(),
        };
        let rows = vec![row("ephex", "0.1.0"), row("other", "0.1.0")];
        let out = payloads("repo", &rows);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].0, Resource::Names);
        assert_eq!(out[1].0, Resource::Versions);
        assert_eq!(out[2].0, Resource::Package("ephex".into()));
        for (_, payload) in &out[..3] {
            assert!(payload.windows(5).any(|w| w == b"ephex"));
        }
        // The package payload lists the release.
        assert!(out[2].1.windows(5).any(|w| w == b"0.1.0"));
        let signed = hex_registry::signed_gzip(out[0].1.clone(), vec![1, 2]).unwrap();
        let mut plain = Vec::new();
        GzDecoder::new(&signed[..]).read_to_end(&mut plain).unwrap();
        assert!(plain.windows(5).any(|w| w == b"ephex"));
        assert_eq!(payloads("repo", &[]).len(), 2);
    }
}
