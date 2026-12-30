//! Bazel modules (plan L13): the registry files Artifactory generates for a
//! Bazel modules local.
//!
//! The registry itself (`bazel_registry.json`, `metadata.json` from the
//! stored `MODULE.bazel` files, versioned files, BCR remotes, virtual
//! merging) is the native `handlers::bazel`. This module adds what the
//! original does on a deploy into `modules/<m>/<v>/` ([`BazelHooks`]): it
//! writes `modules/<m>/metadata.json` and, once a source archive sits next
//! to the version, `modules/<m>/<v>/source.json` (`integrity`,
//! `strip_prefix`, `archive_type`) as generated files. A `source.json` the
//! user deployed is never replaced.
//!
//! The stored `source.json` names the archive by its repository path; reads
//! through `$AF/api/bazelmodules/<key>/` get it as an absolute URL on the
//! repository being read ([`after_forward`]). A `PUT` through the API on a
//! hosted repository is a content deploy, so the same hooks run.

use std::io::Read;

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{header, Method};
use axum::response::Response;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::api::handlers::bazel as native;
use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::formats::hooks::{self, FmtRepo, FormatHooks};
use crate::compat::formats::index::{props, store};

use super::{body_text, content_uri, stored};

/// The folder every module lives in.
const MODULES: &str = "modules";

/// The generated source descriptor of a version.
const SOURCE_JSON: &str = "source.json";

/// Archive suffixes Bazel's `http_archive` understands, longest first, each
/// with the `archive_type` it is declared as.
const ARCHIVES: &[(&str, &str)] = &[
    (".tar.gz", "tar.gz"),
    (".tar.xz", "tar.xz"),
    (".tar.bz2", "tar.bz2"),
    (".tar.zst", "tar.zst"),
    (".tgz", "tgz"),
    (".txz", "txz"),
    (".tbz", "tbz"),
    (".tzst", "tzst"),
    (".tar", "tar"),
    (".zip", "zip"),
    (".jar", "jar"),
    (".war", "war"),
    (".aar", "aar"),
];

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

/// The `archive_type` of a file name, `None` when it is no source archive.
pub fn archive_type(file: &str) -> Option<&'static str> {
    let lower = file.to_ascii_lowercase();
    ARCHIVES
        .iter()
        .find(|(suffix, _)| lower.len() > suffix.len() && lower.ends_with(suffix))
        .map(|(_, t)| *t)
}

/// The module a repository path belongs to (`modules/<m>/...`).
pub fn module_of(path: &str) -> Option<&str> {
    let rest = path.trim_start_matches('/').strip_prefix("modules/")?;
    let module = rest.split('/').next()?;
    native::is_valid_module_name(module).then_some(module)
}

/// `modules/<m>/<v>/<file>` → `(v, file)` for a file directly in a version
/// folder of `module`.
fn version_file<'a>(path: &'a str, module: &str) -> Option<(&'a str, &'a str)> {
    let rest = path
        .trim_start_matches('/')
        .strip_prefix(MODULES)?
        .strip_prefix('/')?
        .strip_prefix(module)?
        .strip_prefix('/')?;
    let (version, file) = rest.split_once('/')?;
    (native::is_valid_module_version(version) && !file.is_empty() && !file.contains('/'))
        .then_some((version, file))
}

pub fn metadata_path(module: &str) -> String {
    format!("{MODULES}/{module}/metadata.json")
}

pub fn source_path(module: &str, version: &str) -> String {
    format!("{MODULES}/{module}/{version}/{SOURCE_JSON}")
}

/// What a module's stored files call for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Versions with a `MODULE.bazel`.
    pub versions: Vec<String>,
    /// `(version, archive path)` of each version whose `source.json` is ours
    /// to write.
    pub sources: Vec<(String, String)>,
    /// Whether `metadata.json` is ours to write (the user did not deploy one).
    pub metadata: bool,
}

/// Plan the generated files of `module` from the live `paths` under
/// `modules/<module>/` and the `generated` ones among them.
pub fn plan(module: &str, paths: &[String], generated: &[String]) -> Plan {
    let ours = |p: &str| generated.iter().any(|g| g == p);
    let has = |p: &str| paths.iter().any(|x| x == p);
    let mut out = Plan {
        metadata: !has(&metadata_path(module)) || ours(&metadata_path(module)),
        ..Plan::default()
    };
    let mut archives: Vec<(String, String)> = Vec::new();
    for path in paths {
        let Some((version, file)) = version_file(path, module) else {
            continue;
        };
        if file == "MODULE.bazel" {
            out.versions.push(version.to_string());
        } else if archive_type(file).is_some() {
            archives.push((version.to_string(), path.clone()));
        }
    }
    out.versions.sort();
    out.versions.dedup();
    archives.sort();
    let mut versions: Vec<&String> = archives.iter().map(|(v, _)| v).collect();
    versions.dedup();
    for version in versions {
        let source = source_path(module, version);
        if has(&source) && !ours(&source) {
            continue;
        }
        // The conventional `<m>-<v>.<ext>` wins over any other archive.
        let conventional = format!("{module}-{version}.");
        let candidates: Vec<&String> = archives
            .iter()
            .filter(|(v, _)| v == version)
            .map(|(_, p)| p)
            .collect();
        let chosen = candidates
            .iter()
            .find(|p| store::file_name(p).starts_with(&conventional))
            .or_else(|| candidates.first())
            .map(|p| (*p).clone());
        if let Some(archive) = chosen {
            out.sources.push((version.clone(), archive));
        }
    }
    out
}

/// The SRI `integrity` of `data`.
pub fn integrity(data: &[u8]) -> String {
    format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(data))
    )
}

/// The single top-level folder every entry shares (`""` when there is none).
pub fn common_prefix<I: IntoIterator<Item = String>>(entries: I) -> String {
    let mut prefix: Option<String> = None;
    let mut nested = false;
    for entry in entries {
        let entry = entry.trim_start_matches("./").to_string();
        let mut parts = entry.split('/').filter(|s| !s.is_empty());
        let Some(first) = parts.next() else {
            continue;
        };
        if parts.next().is_some() || entry.ends_with('/') {
            nested = true;
        }
        match &prefix {
            None => prefix = Some(first.to_string()),
            Some(p) if p == first => {}
            Some(_) => return String::new(),
        }
    }
    if nested {
        prefix.unwrap_or_default()
    } else {
        String::new()
    }
}

/// The entry names of a tar stream; pax and GNU bookkeeping entries are
/// skipped.
fn tar_entries<R: Read>(reader: R) -> Option<Vec<String>> {
    let mut archive = tar::Archive::new(reader);
    let mut out = Vec::new();
    for entry in archive.entries().ok()? {
        let entry = entry.ok()?;
        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions() || kind.is_pax_local_extensions() {
            continue;
        }
        let mut name = entry.path().ok()?.to_string_lossy().into_owned();
        if kind.is_dir() && !name.ends_with('/') {
            name.push('/');
        }
        out.push(name);
    }
    Some(out)
}

/// The entry names of an archive of `archive_type`; `None` when it cannot be
/// read (then no prefix is stripped).
pub fn archive_entries(archive_type: &str, data: &[u8]) -> Option<Vec<String>> {
    match archive_type {
        "tar.gz" | "tgz" => tar_entries(flate2::read::GzDecoder::new(data)),
        "tar.xz" | "txz" => tar_entries(xz2::read::XzDecoder::new(data)),
        "tar.bz2" | "tbz" => tar_entries(bzip2::read::BzDecoder::new(data)),
        "tar" => tar_entries(data),
        "zip" | "jar" | "war" | "aar" => {
            let zip = zip::ZipArchive::new(std::io::Cursor::new(data)).ok()?;
            Some(
                (0..zip.len())
                    .filter_map(|i| {
                        zip.name_for_index(i)
                            .and_then(|n| n.ok())
                            .map(|n| n.into_owned())
                    })
                    .collect(),
            )
        }
        _ => None,
    }
}

/// The `source.json` of an archive stored at `archive` (repository path).
pub fn source_doc(archive: &str, data: &[u8]) -> Value {
    let kind = archive_type(store::file_name(archive)).unwrap_or("tar.gz");
    let strip = archive_entries(kind, data)
        .map(common_prefix)
        .unwrap_or_default();
    json!({
        "url": archive,
        "integrity": integrity(data),
        "strip_prefix": strip,
        "archive_type": kind,
    })
}

/// A served `source.json`: a repository-relative `url` becomes absolute on
/// `base` (`$AF/api/bazelmodules/<key>`). `None` leaves the document as is.
pub fn served_source(doc: &str, base: &str) -> Option<String> {
    let mut v: Value = serde_json::from_str(doc).ok()?;
    let url = v.get("url")?.as_str()?;
    if url.contains("://") {
        return None;
    }
    let absolute = format!(
        "{}/{}",
        base.trim_end_matches('/'),
        url.trim_start_matches('/')
    );
    v.as_object_mut()?
        .insert("url".into(), Value::String(absolute));
    serde_json::to_string_pretty(&v).ok()
}

// ------------------------------------------------------------------ serve ----

/// `PUT modules/...` on a hosted repository is a content deploy (the deploy
/// hooks run); everything else is native.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let path = urlencoding::decode(rest.trim_matches('/'))
        .map(|p| p.into_owned())
        .unwrap_or_default();
    if request.method() != Method::PUT
        || module_of(&path).is_none()
        || path.split('/').any(|s| s.is_empty() || s == "..")
    {
        return Err(Box::new(request));
    }
    match hooks::repo(state, key).await {
        Some(r) if r.package_type == "bazelmodules" && hosted(&r.rclass) => {
            Ok(stored(request, &content_uri(key, &path)).await)
        }
        _ => Err(Box::new(request)),
    }
}

/// Whether a read of `rest` returns a `source.json`.
pub fn is_source_read(method: &Method, rest: &str) -> bool {
    *method == Method::GET
        && rest.ends_with(&format!("/{SOURCE_JSON}"))
        && module_of(rest).is_some()
}

/// Make the `url` of a served `source.json` absolute on `base`.
pub async fn after_forward(
    method: &Method,
    rest: &str,
    base: &str,
    response: Response,
) -> Response {
    if !response.status().is_success() || !is_source_read(method, rest) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let text = body_text(Response::new(body)).await;
    let body = match served_source(&text, base) {
        Some(doc) => {
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::ETAG);
            doc
        }
        None => text,
    };
    Response::from_parts(parts, Body::from(body))
}

// ------------------------------------------------------------------ hooks ----

/// Rewrite the generated files of `module` from what is stored.
async fn rebuild(state: &SharedState, repo: &FmtRepo, module: &str) -> Result<(), String> {
    let prefix = format!("{MODULES}/{module}/");
    let paths: Vec<String> = arsenal_store::query_scalar(
        "SELECT path FROM artifacts \
         WHERE repository_id = $1 AND is_deleted = false AND starts_with(path, $2)",
    )
    .bind(repo.id)
    .bind(&prefix)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let generated = props::generated_under(state, repo.id, &prefix).await?;
    let plan = plan(module, &paths, &generated);
    let mut keep = Vec::new();
    if plan.metadata && !plan.versions.is_empty() {
        let doc = native::build_metadata(plan.versions.clone());
        let path = metadata_path(module);
        let body = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
        store::write(
            state,
            &repo.key,
            &path,
            Bytes::from(body),
            "application/json",
        )
        .await?;
        keep.push(path);
    }
    for (version, archive) in &plan.sources {
        let Some(data) = store::read(state, &repo.key, archive).await? else {
            continue;
        };
        let archive_path = archive.clone();
        let doc = tokio::task::spawn_blocking(move || source_doc(&archive_path, &data))
            .await
            .map_err(|e| e.to_string())?;
        let path = source_path(module, version);
        let body = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
        store::write(
            state,
            &repo.key,
            &path,
            Bytes::from(body),
            "application/json",
        )
        .await?;
        keep.push(path);
    }
    store::prune(state, &repo.key, repo.id, &prefix, &keep).await
}

/// The modules with stored files.
async fn modules(state: &SharedState, repo: &FmtRepo) -> Result<Vec<String>, String> {
    let paths: Vec<String> = arsenal_store::query_scalar(
        "SELECT DISTINCT split_part(path, '/', 2) FROM artifacts \
         WHERE repository_id = $1 AND is_deleted = false AND starts_with(path, 'modules/') \
         UNION SELECT DISTINCT split_part(path, '/', 2) FROM compat_properties \
         WHERE repository_id = $1 AND key = $2 AND starts_with(path, 'modules/')",
    )
    .bind(repo.id)
    .bind(props::GENERATED)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(paths
        .into_iter()
        .filter(|m| native::is_valid_module_name(m))
        .collect())
}

async fn rebuild_all(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    for module in modules(state, repo).await? {
        rebuild(state, repo, &module).await?;
    }
    Ok(())
}

/// Rebuild the module `path` touches; a delete above `modules/<m>/`
/// rebuilds every module.
async fn upkeep(state: &SharedState, repo: &FmtRepo, path: &str, whole: bool) {
    if !hosted(&repo.rclass) {
        return;
    }
    let result = match module_of(path) {
        Some(module) => rebuild(state, repo, module).await,
        None if whole => rebuild_all(state, repo).await,
        None => Ok(()),
    };
    if let Err(e) = result {
        tracing::warn!(error = %e, key = %repo.key, path, "Bazel registry files not written");
    }
}

/// Upkeep of the generated registry files.
pub struct BazelHooks;

#[async_trait]
impl FormatHooks for BazelHooks {
    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        _declared: &Declared,
    ) {
        upkeep(state, repo, path, false).await;
    }

    async fn after_delete(&self, state: &SharedState, repo: &FmtRepo, path: &str) {
        let p = path.trim_matches('/');
        let above = p.is_empty() || p == MODULES;
        upkeep(state, repo, path, above).await;
    }

    async fn build_index(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        _scope: &str,
    ) -> Result<(), String> {
        if !hosted(&repo.rclass) {
            return Ok(());
        }
        rebuild_all(state, repo).await
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn archive_types() {
        assert_eq!(archive_type("a-1.0.tar.gz"), Some("tar.gz"));
        assert_eq!(archive_type("A.TGZ"), Some("tgz"));
        assert_eq!(archive_type("a.zip"), Some("zip"));
        assert_eq!(archive_type("a.tar"), Some("tar"));
        assert_eq!(archive_type(".tar.gz"), None);
        assert_eq!(archive_type("MODULE.bazel"), None);
        assert_eq!(archive_type("fix.patch"), None);
    }

    #[test]
    fn modules_and_version_files() {
        assert_eq!(
            module_of("modules/rules_x/1.0/MODULE.bazel"),
            Some("rules_x")
        );
        assert_eq!(module_of("/modules/m/metadata.json"), Some("m"));
        assert_eq!(module_of("modules/9bad/1.0/x"), None);
        assert_eq!(module_of("other/m/1.0/x"), None);
        assert_eq!(
            version_file("modules/m/1.0/m-1.0.tar.gz", "m"),
            Some(("1.0", "m-1.0.tar.gz"))
        );
        assert_eq!(version_file("modules/m/1.0/patches/a.patch", "m"), None);
        assert_eq!(version_file("modules/m/metadata.json", "m"), None);
        assert_eq!(version_file("modules/mm/1.0/x", "m"), None);
    }

    #[test]
    fn plans_follow_the_stored_files() {
        let paths = s(&[
            "modules/m/1.0/MODULE.bazel",
            "modules/m/1.0/other.zip",
            "modules/m/1.0/m-1.0.tar.gz",
            "modules/m/2.0/MODULE.bazel",
            "modules/m/3.0/x.zip",
            "modules/m/3.0/source.json",
            "modules/m/metadata.json",
        ]);
        let p = plan("m", &paths, &[]);
        assert_eq!(p.versions, s(&["1.0", "2.0"]));
        assert_eq!(
            p.sources,
            vec![("1.0".to_string(), "modules/m/1.0/m-1.0.tar.gz".to_string())]
        );
        assert!(!p.metadata, "a deployed metadata.json is the user's");
        let generated = s(&["modules/m/3.0/source.json", "modules/m/metadata.json"]);
        let p = plan("m", &paths, &generated);
        assert!(p.metadata);
        assert_eq!(p.sources.len(), 2);
        assert_eq!(p.sources[1], ("3.0".into(), "modules/m/3.0/x.zip".into()));
        assert_eq!(
            plan("m", &[], &[]),
            Plan {
                metadata: true,
                ..Plan::default()
            }
        );
    }

    #[test]
    fn integrity_is_sri_sha256() {
        assert_eq!(
            integrity(b""),
            "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="
        );
    }

    #[test]
    fn prefixes() {
        assert_eq!(common_prefix(s(&["p/", "p/a", "p/b/c"])), "p");
        assert_eq!(common_prefix(s(&["./p/a", "./p/b"])), "p");
        assert_eq!(common_prefix(s(&["p/a", "q/b"])), "");
        assert_eq!(common_prefix(s(&["a", "b"])), "");
        assert_eq!(common_prefix(s(&["only"])), "");
        assert_eq!(common_prefix(s(&["p/"])), "p");
        assert_eq!(common_prefix(Vec::new()), "");
    }

    fn tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut b = tar::Builder::new(enc);
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, name, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn source_docs_describe_the_archive() {
        let data = tar_gz(&[("m-1.0/MODULE.bazel", b"module()"), ("m-1.0/a.txt", b"a")]);
        let doc = source_doc("modules/m/1.0/m-1.0.tar.gz", &data);
        assert_eq!(doc["url"], "modules/m/1.0/m-1.0.tar.gz");
        assert_eq!(doc["strip_prefix"], "m-1.0");
        assert_eq!(doc["archive_type"], "tar.gz");
        assert_eq!(doc["integrity"], integrity(&data));
        let flat = tar_gz(&[("a.txt", b"a")]);
        assert_eq!(source_doc("modules/m/1.0/x.tgz", &flat)["strip_prefix"], "");
        assert_eq!(
            source_doc("modules/m/1.0/x.zip", b"junk")["strip_prefix"],
            ""
        );
        assert_eq!(archive_entries("tar.zst", b""), None);
    }

    #[test]
    fn zip_entries_are_listed() {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("p/a.txt", opts).unwrap();
        zip.write_all(b"a").unwrap();
        let data = zip.finish().unwrap().into_inner();
        assert_eq!(archive_entries("zip", &data), Some(s(&["p/a.txt"])));
    }

    #[test]
    fn served_sources_get_absolute_urls() {
        let doc = r#"{"url":"modules/m/1.0/m.tar.gz","integrity":"x"}"#;
        let out = served_source(doc, "http://h/artifactory/api/bazelmodules/k/").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v["url"],
            "http://h/artifactory/api/bazelmodules/k/modules/m/1.0/m.tar.gz"
        );
        assert_eq!(v["integrity"], "x");
        assert_eq!(served_source(r#"{"url":"https://x/y"}"#, "b"), None);
        assert_eq!(served_source("nope", "b"), None);
    }

    #[test]
    fn source_reads() {
        assert!(is_source_read(&Method::GET, "modules/m/1.0/source.json"));
        assert!(!is_source_read(&Method::HEAD, "modules/m/1.0/source.json"));
        assert!(!is_source_read(&Method::GET, "modules/m/metadata.json"));
        assert!(!is_source_read(&Method::GET, "x/source.json"));
    }

    #[tokio::test]
    async fn rewritten_responses() {
        let resp = Response::builder()
            .header(header::CONTENT_LENGTH, "40")
            .body(Body::from(r#"{"url":"modules/m/1.0/a.zip"}"#))
            .unwrap();
        let out = after_forward(&Method::GET, "modules/m/1.0/source.json", "http://b", resp).await;
        assert!(out.headers().get(header::CONTENT_LENGTH).is_none());
        assert!(body_text(out)
            .await
            .contains("http://b/modules/m/1.0/a.zip"));
        let resp = Response::new(Body::from("{}"));
        let out = after_forward(&Method::GET, "modules/m/1.0/source.json", "http://b", resp).await;
        assert_eq!(body_text(out).await, "{}");
    }
}
