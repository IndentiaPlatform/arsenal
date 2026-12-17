//! Terraform repositories under `/repository/<r>/` as Nexus serves them
//! (N7.3, REQ-NEXUS-FMT-B-020..023, 061..063).
//!
//! Every terraform path below a repository is answered here:
//!
//! - `.well-known/terraform.json` → `{modules.v1, providers.v1}` on the
//!   repository's own URL (the server root has none: `404`; `HEAD` is the
//!   `400` of [`crate::compat::nexus::head`]);
//! - `v1/api/token` → `{"token":"TerraformBearerToken.<uuid>"}`, the caller's
//!   key of the `TerraformToken` realm (anonymous → `401`);
//! - modules: `PUT v1/modules/<ns>/<n>/<p>/<v>/<file>` (hosted, `201`),
//!   `.../versions`, `.../<v>/download` (`204` with `X-Terraform-Get`
//!   pointing at `.../<v>/<ns>-<n>-<p>_<v>.tar.gz` on this repository) and
//!   that archive; `.../<ns>/<n>/<p>` is the Nexus `400` text;
//! - providers: `PUT v1/providers/<ns>/<t>/<v>/download/<os>/<arch>` (hosted,
//!   the file name from `Content-Disposition`), `.../versions`, the platform
//!   document `.../download/<os>/<arch>` and below it the zip, `SHA256SUMS`
//!   and `SHA256SUMS.sig` (signed with `terraformSigning.keypair`).
//!
//! A proxy reads the upstream's documents through the proxy cache (negative
//! cache, stale-if-error; nothing cached and the upstream failing → `503`)
//! and rewrites the platform document's URLs onto itself. A group merges its
//! members' version lists in member order (the first member per version
//! wins) and serves a file from the first member that has it. Proxies and
//! groups take no upload (`404`).

use std::collections::HashSet;

use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use pgp::composed::{Deserializable, SignedPublicKey};
use pgp::types::PublicKeyTrait;
use pgp::{ArmorOptions, SignedSecretKey};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::head::{self, HeadRule};
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};
use crate::compat::nexus::security::realm_tokens;

use super::apt_meta::Signer;
use super::nuget::repo_base;
use super::nuget_hosted::{store_bytes, StoredFile};

const JSON: &str = "application/json";
const GZIP: &str = "application/x-gzip";
const ZIP: &str = "application/zip";
const TEXT: &str = "text/plain";
const OCTETS: &str = "application/octet-stream";
/// The largest archive an upload reads.
const MAX_ARCHIVE: usize = 512 << 20;
/// The largest upstream document read.
const MAX_METADATA: usize = 16 << 20;
/// How deep groups of groups are followed.
const MAX_DEPTH: usize = 8;
/// The provider architectures Nexus accepts.
const ARCHES: [&str; 4] = ["386", "amd64", "arm", "arm64"];
/// The token prefix `v1/api/token` hands out (the `TerraformToken` realm).
pub const BEARER_PREFIX: &str = "TerraformBearerToken";
const REALM: &str = "TerraformToken";

/// The `400` text of a module path without version and file.
pub const MODULE_PATH_TEXT: &str = "Missing required path parameters. Expected: /v1/modules/{namespace}/{name}/{provider}/{version}/{filename}";

/// Everything one intercept needs.
pub(crate) struct Ctx<'a> {
    pub state: &'a SharedState,
    pub repo: &'a Resolved,
    pub principal: &'a NexusPrincipal,
    pub base_url: &'a str,
}

/// A module coordinate `<ns>/<name>/<provider>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub ns: String,
    pub name: String,
    pub provider: String,
}

impl Module {
    fn source(&self) -> String {
        format!("{}/{}/{}", self.ns, self.name, self.provider)
    }
    /// `<ns>-<name>-<provider>_<v>.tar.gz`.
    pub fn archive_file(&self, version: &str) -> String {
        format!(
            "{}-{}-{}_{version}.tar.gz",
            self.ns, self.name, self.provider
        )
    }
    /// The archive path below a repository.
    pub fn archive_path(&self, version: &str) -> String {
        format!(
            "v1/modules/{}/{version}/{}",
            self.source(),
            self.archive_file(version)
        )
    }
    /// The stored path of a hosted archive.
    pub fn stored_path(&self, version: &str) -> String {
        format!(
            "modules/{}/{version}/{}",
            self.source(),
            self.archive_file(version)
        )
    }
}

/// A provider platform `<ns>/<type>/<v>/download/<os>/<arch>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    pub ns: String,
    pub ty: String,
    pub version: String,
    pub os: String,
    pub arch: String,
}

impl Platform {
    fn id(&self) -> String {
        format!("{}/{}", self.ns, self.ty)
    }
    /// The platform document's path below a repository.
    pub fn doc_path(&self) -> String {
        format!(
            "v1/providers/{}/{}/download/{}/{}",
            self.id(),
            self.version,
            self.os,
            self.arch
        )
    }
    /// The stored prefix of the platform's files.
    fn stored_dir(&self) -> String {
        format!(
            "providers/{}/{}/{}/{}",
            self.id(),
            self.version,
            self.os,
            self.arch
        )
    }
}

/// A file below a platform document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformFile {
    Zip(String),
    Sums,
    Signature,
}

/// A terraform path below the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TfPath {
    Discovery,
    Token,
    ModuleUpload {
        module: Module,
        version: String,
    },
    ModuleBare,
    ModuleVersions(Module),
    ModuleDownload {
        module: Module,
        version: String,
    },
    ModuleArchive {
        module: Module,
        version: String,
    },
    ProviderUpload {
        platform: Platform,
    },
    ProviderVersions {
        ns: String,
        ty: String,
    },
    PlatformDoc(Platform),
    PlatformFile {
        platform: Platform,
        file: PlatformFile,
    },
}

/// A path segment: `[A-Za-z0-9_.-]`, not `.`/`..`.
fn seg_ok(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn module(ns: &str, name: &str, provider: &str) -> Option<Module> {
    (seg_ok(ns) && seg_ok(name) && seg_ok(provider)).then(|| Module {
        ns: ns.into(),
        name: name.into(),
        provider: provider.into(),
    })
}

fn platform(ns: &str, ty: &str, v: &str, os: &str, arch: &str) -> Option<Platform> {
    [ns, ty, v, os, arch]
        .iter()
        .all(|s| seg_ok(s))
        .then(|| Platform {
            ns: ns.into(),
            ty: ty.into(),
            version: v.into(),
            os: os.into(),
            arch: arch.into(),
        })
}

/// Parses `path` (decoded, leading `/`).
pub fn parse(method: &Method, path: &str) -> Option<TfPath> {
    let p = path.trim_start_matches('/');
    let segs: Vec<&str> = p.split('/').collect();
    let put = *method == Method::PUT;
    let read = matches!(*method, Method::GET | Method::HEAD);
    let parsed = match segs.as_slice() {
        [".well-known", "terraform.json"] if read => TfPath::Discovery,
        ["v1", "api", "token"] if read => TfPath::Token,
        ["v1", "modules", ns, n, pr, v, file] if put && seg_ok(v) && seg_ok(file) => {
            TfPath::ModuleUpload {
                module: module(ns, n, pr)?,
                version: v.to_string(),
            }
        }
        ["v1", "modules", ns, n, pr] if read => {
            module(ns, n, pr)?;
            TfPath::ModuleBare
        }
        ["v1", "modules", ns, n, pr, "versions"] if read => {
            TfPath::ModuleVersions(module(ns, n, pr)?)
        }
        ["v1", "modules", ns, n, pr, v, "download"] if read && seg_ok(v) => {
            TfPath::ModuleDownload {
                module: module(ns, n, pr)?,
                version: v.to_string(),
            }
        }
        ["v1", "modules", ns, n, pr, v, file] if read && seg_ok(v) => {
            let m = module(ns, n, pr)?;
            if *file != m.archive_file(v) {
                return None;
            }
            TfPath::ModuleArchive {
                module: m,
                version: v.to_string(),
            }
        }
        ["v1", "providers", ns, t, v, "download", os, arch] if put => TfPath::ProviderUpload {
            platform: platform(ns, t, v, os, arch)?,
        },
        ["v1", "providers", ns, t, "versions"] if read && seg_ok(ns) && seg_ok(t) => {
            TfPath::ProviderVersions {
                ns: ns.to_string(),
                ty: t.to_string(),
            }
        }
        ["v1", "providers", ns, t, v, "download", os, arch] if read => {
            TfPath::PlatformDoc(platform(ns, t, v, os, arch)?)
        }
        ["v1", "providers", ns, t, v, "download", os, arch, file] if read && seg_ok(file) => {
            TfPath::PlatformFile {
                platform: platform(ns, t, v, os, arch)?,
                file: match *file {
                    "SHA256SUMS" => PlatformFile::Sums,
                    "SHA256SUMS.sig" => PlatformFile::Signature,
                    z => PlatformFile::Zip(z.to_string()),
                },
            }
        }
        _ => return None,
    };
    Some(parsed)
}

/// The discovery document of the repository at `repo_url`.
pub fn discovery(repo_url: &str) -> Value {
    json!({
        "modules.v1": format!("{repo_url}/v1/modules/"),
        "providers.v1": format!("{repo_url}/v1/providers/"),
    })
}

/// One version entry of a module versions document.
pub fn module_version(version: &str) -> Value {
    json!({
        "version": version,
        "root": {"providers": [], "dependencies": []},
        "submodules": [],
        "deprecation": null,
    })
}

/// The module versions document of `source` with `versions` (entries).
pub fn module_versions_doc(source: &str, versions: Vec<Value>) -> Value {
    json!({"modules": [{"source": source, "versions": versions}]})
}

/// The version entries of an upstream module versions document.
pub fn module_entries(doc: &Value) -> Vec<Value> {
    doc.pointer("/modules/0/versions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The version entries of an upstream provider versions document.
pub fn provider_entries(doc: &Value) -> Vec<Value> {
    doc.get("versions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The provider versions document of `id` with `versions`.
pub fn provider_versions_doc(id: &str, versions: Vec<Value>) -> Value {
    json!({"id": id, "versions": versions, "warnings": null})
}

fn version_of(entry: &Value) -> Option<&str> {
    entry.get("version").and_then(Value::as_str)
}

/// Merges member entry lists in member order: the first member that lists a
/// version wins it.
pub fn merge_entries(members: Vec<Vec<Value>>) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entries in members {
        for e in entries {
            let Some(v) = version_of(&e) else { continue };
            if seen.insert(v.to_string()) {
                out.push(e);
            }
        }
    }
    out
}

/// Provider versions entries from `(version, os, arch)` rows (in row order).
pub fn provider_version_entries(rows: &[(String, String, String)]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for (v, os, arch) in rows {
        let platform = json!({"os": os, "arch": arch});
        match out.iter_mut().find(|e| version_of(e) == Some(v)) {
            Some(e) => {
                if let Some(list) = e.get_mut("platforms").and_then(Value::as_array_mut) {
                    if !list.contains(&platform) {
                        list.push(platform);
                    }
                }
            }
            None => out.push(json!({
                "version": v,
                "protocols": ["5.0"],
                "platforms": [platform],
            })),
        }
    }
    out
}

/// The public half of a signing key: (key id, armored public key). The key
/// id is the long id in upper-case hex with leading zeros dropped, as Nexus
/// reports it.
pub fn public_key(armored_secret: &str) -> Result<(String, String), String> {
    let (key, _) = SignedSecretKey::from_string(armored_secret).map_err(|e| e.to_string())?;
    let id = format!("{:X}", key.key_id());
    let id = id.trim_start_matches('0').to_string();
    let public = SignedPublicKey::from(key)
        .to_armored_string(ArmorOptions::default())
        .map_err(|e| e.to_string())?;
    Ok((id, public))
}

/// The hosted platform document.
pub fn platform_doc(
    doc_url: &str,
    platform: &Platform,
    filename: &str,
    sha256: &str,
    key: Option<&(String, String)>,
) -> Value {
    let keys: Vec<Value> = key
        .map(|(id, armor)| json!({"key_id": id, "ascii_armor": armor}))
        .into_iter()
        .collect();
    json!({
        "protocols": ["5.0"],
        "os": platform.os,
        "arch": platform.arch,
        "filename": filename,
        "download_url": format!("{doc_url}/{filename}"),
        "shasums_url": format!("{doc_url}/SHA256SUMS"),
        "shasums_signature_url": format!("{doc_url}/SHA256SUMS.sig"),
        "shasum": sha256,
        "signing_keys": {"gpg_public_keys": keys},
    })
}

/// Points a platform document's URLs below `doc_url`.
pub fn rewrite_platform(doc: &mut Value, doc_url: &str) {
    let Some(obj) = doc.as_object_mut() else {
        return;
    };
    let file = obj
        .get("filename")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            obj.get("download_url")
                .and_then(Value::as_str)
                .and_then(|u| u.rsplit('/').next())
                .map(str::to_string)
        });
    if let Some(f) = file {
        obj.insert("download_url".into(), json!(format!("{doc_url}/{f}")));
    }
    obj.insert("shasums_url".into(), json!(format!("{doc_url}/SHA256SUMS")));
    obj.insert(
        "shasums_signature_url".into(),
        json!(format!("{doc_url}/SHA256SUMS.sig")),
    );
}

/// `SHA256SUMS` of one file.
pub fn sums(sha256: &str, filename: &str) -> String {
    format!("{sha256}  {filename}\n")
}

/// The file name of a provider upload: `Content-Disposition`'s `filename`,
/// else the last path segment (the arch).
pub fn upload_filename(disposition: Option<&str>, arch: &str) -> String {
    disposition
        .and_then(|d| {
            d.split(';').find_map(|part| {
                let v = part.trim().strip_prefix("filename=")?;
                Some(v.trim_matches('"').to_string())
            })
        })
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| arch.to_string())
}

/// The upload's `400` text, if it is refused.
pub fn upload_refusal(platform: &Platform, filename: &str) -> Option<String> {
    if !ARCHES.contains(&platform.arch.as_str()) {
        return Some(format!(
            "Invalid architecture '{}'. Valid values are: {}",
            platform.arch,
            ARCHES.join(", ")
        ));
    }
    if !filename.ends_with(".zip") || !seg_ok(filename) {
        return Some(format!(
            "Provider binary must be a .zip file. Received: {filename}"
        ));
    }
    None
}

// ---------------------------------------------------------------- answers ----

fn strip(resp: Response, head: bool) -> Response {
    if head {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn page(status: StatusCode, head: bool) -> Response {
    strip(NexusError::html(status).into_response(), head)
}

fn bytes_answer(status: StatusCode, body: Vec<u8>, ct: &'static str, head: bool) -> Response {
    let len = body.len();
    let mut resp = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    resp
}

fn json_answer(doc: &Value, head: bool) -> Response {
    bytes_answer(StatusCode::OK, doc.to_string().into_bytes(), JSON, head)
}

fn text_error(text: &str) -> Response {
    bytes_answer(
        StatusCode::BAD_REQUEST,
        text.as_bytes().to_vec(),
        TEXT,
        false,
    )
}

fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

fn created() -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::CREATED;
    resp
}

/// Answers every terraform request of `ctx.repo`.
/// The fixed HEAD answer of [`head::rule`] for `path` (discovery → `400`),
/// `None` when the GET is to be mirrored.
fn head_exception(method: &Method, path: &str) -> Option<Response> {
    if *method != Method::HEAD {
        return None;
    }
    match head::rule("terraform", path) {
        HeadRule::Fixed(status) => Some(head::fixed(status)),
        HeadRule::Mirror => None,
    }
}

pub(crate) async fn intercept(
    ctx: &Ctx<'_>,
    method: &Method,
    path: &str,
    request: Request,
) -> Response {
    let head = *method == Method::HEAD;
    if let Some(resp) = head_exception(method, path) {
        return resp;
    }
    let hosted = ctx.repo.kind == NexusType::Hosted;
    let repo_url = repo_base(ctx.base_url, &ctx.repo.repo.key);
    let (state, repo) = (ctx.state, ctx.repo);
    match parse(method, path) {
        Some(TfPath::Discovery) => json_answer(&discovery(&repo_url), head),
        Some(TfPath::Token) => token(ctx, head).await,
        Some(TfPath::ModuleUpload { module, version }) if hosted => {
            upload_module(ctx, &module, &version, request).await
        }
        Some(TfPath::ProviderUpload { platform }) if hosted => {
            upload_provider(ctx, &platform, request).await
        }
        Some(TfPath::ModuleBare) => text_error(MODULE_PATH_TEXT),
        Some(TfPath::ModuleVersions(m)) => match module_list(state, repo, &m, 0).await {
            Ok(Some(list)) => json_answer(&module_versions_doc(&m.source(), list), head),
            Ok(None) => page(StatusCode::NOT_FOUND, head),
            Err(resp) => strip(resp, head),
        },
        Some(TfPath::ModuleDownload { module, version }) => {
            match module_list(state, repo, &module, 0).await {
                Ok(Some(list)) if list.iter().any(|e| version_of(e) == Some(&version)) => {
                    let url = format!("{repo_url}/{}", module.archive_path(&version));
                    let mut resp = Response::new(Body::empty());
                    *resp.status_mut() = StatusCode::NO_CONTENT;
                    if let Ok(v) = HeaderValue::from_str(&url) {
                        resp.headers_mut().insert("X-Terraform-Get", v);
                    }
                    resp
                }
                Ok(_) => page(StatusCode::NOT_FOUND, head),
                Err(resp) => strip(resp, head),
            }
        }
        Some(TfPath::ModuleArchive { module, version }) => {
            let want = Want::Module(module, version);
            file_answer(state, repo, &want, head).await
        }
        Some(TfPath::ProviderVersions { ns, ty }) => {
            let id = format!("{ns}/{ty}");
            match provider_list(state, repo, &id, 0).await {
                Ok(Some(list)) => json_answer(&provider_versions_doc(&id, list), head),
                Ok(None) => page(StatusCode::NOT_FOUND, head),
                Err(resp) => strip(resp, head),
            }
        }
        Some(TfPath::PlatformDoc(p)) => match platform_document(state, repo, &p, 0).await {
            Ok(Some(mut doc)) => {
                rewrite_platform(&mut doc, &format!("{repo_url}/{}", p.doc_path()));
                json_answer(&doc, head)
            }
            Ok(None) => page(StatusCode::NOT_FOUND, head),
            Err(resp) => strip(resp, head),
        },
        Some(TfPath::PlatformFile { platform, file }) => {
            let want = Want::Platform(platform, file);
            file_answer(state, repo, &want, head).await
        }
        _ => page(StatusCode::NOT_FOUND, head),
    }
}

async fn token(ctx: &Ctx<'_>, head: bool) -> Response {
    let Some(user) = ctx.principal.user() else {
        return strip(
            NexusError::html(StatusCode::UNAUTHORIZED).into_response(),
            head,
        );
    };
    match realm_tokens::issue(&ctx.state.db, user.user_id, REALM).await {
        Ok(key) => json_answer(
            &json!({"token": realm_tokens::token(BEARER_PREFIX, key)}),
            head,
        ),
        Err(e) => db_error(e),
    }
}

// ----------------------------------------------------------------- upload ----

async fn read_body(request: Request) -> Result<Bytes, Response> {
    #[allow(clippy::disallowed_methods)]
    axum::body::to_bytes(request.into_body(), MAX_ARCHIVE)
        .await
        .map_err(|_| {
            NexusError::plain(StatusCode::PAYLOAD_TOO_LARGE, "Upload too large").into_response()
        })
}

/// Stores `bytes` at `path` under the write policy, with `metadata`.
async fn store(
    ctx: &Ctx<'_>,
    file: &StoredFile<'_>,
    metadata: Value,
    bytes: Bytes,
) -> Result<(), Response> {
    let Some(user_id) = ctx.principal.user().map(|u| u.user_id) else {
        return Err(NexusError::html(StatusCode::UNAUTHORIZED).into_response());
    };
    let existed = stored_row(&ctx.state.db, ctx.repo.repo.id, file.path)
        .await
        .map_err(db_error)?
        .is_some();
    if let Some(refusal) = super::policy::write_policy_refusal(
        &ctx.repo.write_policy(),
        "terraform",
        &ctx.repo.repo.key,
        file.path,
        existed,
    ) {
        return Err(refusal);
    }
    let id = store_bytes(ctx.state, ctx.repo, "terraform", user_id, file, bytes).await?;
    arsenal_store::query(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         VALUES ($1, 'terraform', $2) \
         ON CONFLICT (artifact_id) DO UPDATE SET metadata = $2",
    )
    .bind(id)
    .bind(&metadata)
    .execute(&ctx.state.db)
    .await
    .map_err(db_error)?;
    Ok(())
}

async fn upload_module(
    ctx: &Ctx<'_>,
    module: &Module,
    version: &str,
    request: Request,
) -> Response {
    if ctx.principal.user().is_none() {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    }
    let bytes = match read_body(request).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let path = module.stored_path(version);
    let source = module.source();
    let file = StoredFile {
        path: &path,
        name: &source,
        version: Some(version),
        content_type: GZIP,
    };
    let metadata = json!({"kind": "module", "source": source, "version": version});
    match store(ctx, &file, metadata, bytes).await {
        Ok(()) => created(),
        Err(resp) => resp,
    }
}

async fn upload_provider(ctx: &Ctx<'_>, platform: &Platform, request: Request) -> Response {
    if ctx.principal.user().is_none() {
        return NexusError::html(StatusCode::UNAUTHORIZED).into_response();
    }
    let disposition = request
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let filename = upload_filename(disposition.as_deref(), &platform.arch);
    if let Some(text) = upload_refusal(platform, &filename) {
        return text_error(&text);
    }
    let bytes = match read_body(request).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    // One zip per platform: a new upload replaces the old file name.
    let dir = platform.stored_dir();
    if let Err(e) = arsenal_store::query(
        "UPDATE artifacts SET is_deleted = true \
         WHERE repository_id = $1 AND is_deleted = false \
           AND starts_with(path, $2) AND path <> $3",
    )
    .bind(ctx.repo.repo.id)
    .bind(format!("{dir}/"))
    .bind(format!("{dir}/{filename}"))
    .execute(&ctx.state.db)
    .await
    {
        return db_error(e);
    }
    let path = format!("{dir}/{filename}");
    let id = platform.id();
    let file = StoredFile {
        path: &path,
        name: &id,
        version: Some(&platform.version),
        content_type: ZIP,
    };
    let metadata = json!({
        "kind": "provider", "id": id, "version": platform.version,
        "os": platform.os, "arch": platform.arch, "filename": filename,
    });
    match store(ctx, &file, metadata, bytes).await {
        Ok(()) => created(),
        Err(resp) => resp,
    }
}

// ----------------------------------------------------------------- hosted ----

#[derive(arsenal_store::FromRow)]
struct Row {
    path: String,
    version: Option<String>,
    size_bytes: i64,
    storage_key: String,
    checksum_sha256: String,
    created_at: chrono::DateTime<chrono::Utc>,
}

async fn stored_row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    path: &str,
) -> arsenal_store::Result<Option<Row>> {
    arsenal_store::query_as(
        "SELECT path, version, size_bytes, storage_key, checksum_sha256, created_at \
         FROM artifacts WHERE repository_id = $1 AND path = $2 AND is_deleted = false",
    )
    .bind(repository_id)
    .bind(path)
    .fetch_optional(db)
    .await
}

/// The live rows of `repository_id` below `prefix` (oldest first).
async fn rows_below(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    prefix: &str,
) -> arsenal_store::Result<Vec<Row>> {
    arsenal_store::query_as(
        "SELECT path, version, size_bytes, storage_key, checksum_sha256, created_at \
         FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
           AND starts_with(path, $2) ORDER BY created_at ASC",
    )
    .bind(repository_id)
    .bind(prefix)
    .fetch_all(db)
    .await
}

/// The platform's zip row (one per platform).
async fn platform_row(
    db: &arsenal_store::StorePool,
    repository_id: Uuid,
    p: &Platform,
) -> arsenal_store::Result<Option<Row>> {
    let dir = format!("{}/", p.stored_dir());
    let rows = rows_below(db, repository_id, &dir).await?;
    Ok(rows
        .into_iter()
        .rev()
        .find(|r| !r.path[dir.len()..].contains('/')))
}

fn file_name(row: &Row) -> &str {
    row.path.rsplit('/').next().unwrap_or("")
}

async fn hosted_modules(
    state: &SharedState,
    repo: &Resolved,
    m: &Module,
) -> Result<Vec<Value>, Response> {
    let prefix = format!("modules/{}/", m.source());
    let rows = rows_below(&state.db, repo.repo.id, &prefix)
        .await
        .map_err(db_error)?;
    let mut seen = HashSet::new();
    Ok(rows
        .iter()
        .filter_map(|r| r.version.clone())
        .filter(|v| seen.insert(v.clone()))
        .map(|v| module_version(&v))
        .collect())
}

async fn hosted_providers(
    state: &SharedState,
    repo: &Resolved,
    id: &str,
) -> Result<Vec<Value>, Response> {
    let prefix = format!("providers/{id}/");
    let rows = rows_below(&state.db, repo.repo.id, &prefix)
        .await
        .map_err(db_error)?;
    let triples: Vec<(String, String, String)> = rows
        .iter()
        .filter_map(|r| {
            let rest: Vec<&str> = r.path[prefix.len()..].split('/').collect();
            match rest.as_slice() {
                [v, os, arch, _file] => Some((v.to_string(), os.to_string(), arch.to_string())),
                _ => None,
            }
        })
        .collect();
    Ok(provider_version_entries(&triples))
}

fn signing_key(repo: &Resolved) -> Option<(String, Option<String>)> {
    let key = repo.block_str("terraformSigning", "keypair")?;
    Some((key, repo.block_str("terraformSigning", "passphrase")))
}

async fn hosted_platform(
    state: &SharedState,
    repo: &Resolved,
    p: &Platform,
) -> Result<Option<Value>, Response> {
    let Some(row) = platform_row(&state.db, repo.repo.id, p)
        .await
        .map_err(db_error)?
    else {
        return Ok(None);
    };
    let key = signing_key(repo).and_then(|(k, _)| public_key(&k).ok());
    Ok(Some(platform_doc(
        "",
        p,
        file_name(&row),
        &row.checksum_sha256,
        key.as_ref(),
    )))
}

async fn stream_row(
    state: &SharedState,
    repo: &Resolved,
    row: &Row,
    ct: &'static str,
    head: bool,
) -> Result<Response, Response> {
    let body = if head {
        Body::empty()
    } else {
        let storage = state
            .storage_for_repo(&repo.repo.storage_location())
            .map_err(|e| NexusError::from(e).into_response())?;
        let stream = storage
            .get_stream(&row.storage_key)
            .await
            .map_err(|e| NexusError::from(e).into_response())?;
        Body::from_stream(stream)
    };
    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(row.size_bytes.max(0)),
    );
    Ok(resp)
}

/// A file a request asks for.
enum Want {
    Module(Module, String),
    Platform(Platform, PlatformFile),
}

async fn hosted_file(
    state: &SharedState,
    repo: &Resolved,
    want: &Want,
    head: bool,
) -> Result<Option<Response>, Response> {
    match want {
        Want::Module(m, v) => {
            match stored_row(&state.db, repo.repo.id, &m.stored_path(v))
                .await
                .map_err(db_error)?
            {
                Some(row) => stream_row(state, repo, &row, GZIP, head).await.map(Some),
                None => Ok(None),
            }
        }
        Want::Platform(p, file) => {
            let Some(row) = platform_row(&state.db, repo.repo.id, p)
                .await
                .map_err(db_error)?
            else {
                return Ok(None);
            };
            let sums_text = sums(&row.checksum_sha256, file_name(&row));
            match file {
                PlatformFile::Zip(z) if z == file_name(&row) => {
                    stream_row(state, repo, &row, ZIP, head).await.map(Some)
                }
                PlatformFile::Zip(_) => Ok(None),
                PlatformFile::Sums => Ok(Some(bytes_answer(
                    StatusCode::OK,
                    sums_text.into_bytes(),
                    TEXT,
                    head,
                ))),
                PlatformFile::Signature => {
                    let Some((key, pass)) = signing_key(repo) else {
                        return Ok(None);
                    };
                    let sig = Signer::new(&key, pass.as_deref())
                        .map(|s| s.at(row.created_at))
                        .and_then(|s| s.detached_binary(sums_text.as_bytes()))
                        .map_err(|e| {
                            tracing::warn!("terraform: cannot sign SHA256SUMS: {e}");
                            NexusError::html(StatusCode::INTERNAL_SERVER_ERROR).into_response()
                        })?;
                    Ok(Some(bytes_answer(StatusCode::OK, sig, OCTETS, head)))
                }
            }
        }
    }
}

// ------------------------------------------------------------------ proxy ----

fn no_upstream() -> Response {
    NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response()
}

/// A failed proxy fetch: `None` for an upstream miss, the Nexus answer
/// otherwise (an unreachable or failing upstream → `503`).
fn proxy_failure<T>(resp: Response) -> Result<Option<T>, Response> {
    let status = resp.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if super::proxy::is_upstream_failure(status) {
        return Err(NexusError::html(StatusCode::SERVICE_UNAVAILABLE).into_response());
    }
    Err(resp)
}

/// The upstream JSON document at `path` through the proxy cache.
async fn proxy_doc(
    state: &SharedState,
    repo: &Resolved,
    path: &str,
) -> Result<Option<Value>, Response> {
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        repo.repo.upstream_url.as_deref(),
    ) else {
        return Err(no_upstream());
    };
    let fetched = crate::api::handlers::proxy_helpers::proxy_fetch_capped(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        path,
        MAX_METADATA,
    )
    .await;
    match fetched {
        Ok((bytes, _)) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(resp) => proxy_failure(resp),
    }
}

/// The upstream path of a platform file: below the platform document (the
/// layout Nexus serves), else the upstream document's own URL when it lies
/// below the remote.
fn upstream_file_path(
    upstream: &str,
    doc: Option<&Value>,
    p: &Platform,
    file: &PlatformFile,
) -> String {
    let (name, key) = match file {
        PlatformFile::Zip(z) => (z.clone(), "download_url"),
        PlatformFile::Sums => ("SHA256SUMS".into(), "shasums_url"),
        PlatformFile::Signature => ("SHA256SUMS.sig".into(), "shasums_signature_url"),
    };
    let base = format!("{}/", upstream.trim_end_matches('/'));
    match doc.and_then(|d| d.get(key)).and_then(Value::as_str) {
        Some(u) if u.starts_with(&base) && !u[base.len()..].split('/').any(|s| s == "..") => {
            u[base.len()..].to_string()
        }
        _ => format!("{}/{name}", p.doc_path()),
    }
}

async fn proxy_file(
    state: &SharedState,
    repo: &Resolved,
    want: &Want,
    head: bool,
) -> Result<Option<Response>, Response> {
    let (Some(proxy), Some(upstream)) = (
        state.proxy_service.as_deref(),
        repo.repo.upstream_url.as_deref(),
    ) else {
        return Err(no_upstream());
    };
    let (fetch, cache, ct) = match want {
        Want::Module(m, v) => (m.archive_path(v), m.archive_path(v), GZIP),
        Want::Platform(p, file) => {
            let doc = proxy_doc(state, repo, &p.doc_path()).await.ok().flatten();
            if let (PlatformFile::Zip(z), Some(d)) = (file, &doc) {
                if d.get("filename").and_then(Value::as_str) != Some(z.as_str()) {
                    return Ok(None);
                }
            }
            let name = match file {
                PlatformFile::Zip(z) => z.clone(),
                PlatformFile::Sums => "SHA256SUMS".into(),
                PlatformFile::Signature => "SHA256SUMS.sig".into(),
            };
            let ct = match file {
                PlatformFile::Zip(_) => ZIP,
                PlatformFile::Sums => TEXT,
                PlatformFile::Signature => OCTETS,
            };
            (
                upstream_file_path(upstream, doc.as_ref(), p, file),
                format!("{}/{name}", p.doc_path()),
                ct,
            )
        }
    };
    let fetched = crate::api::handlers::proxy_helpers::proxy_fetch_streaming_with_cache_key(
        proxy,
        repo.repo.id,
        &repo.repo.key,
        upstream,
        &fetch,
        &cache,
        crate::models::repository::RepositoryFormat::Generic,
        head,
    )
    .await;
    match fetched {
        Ok(result) => {
            let resp = crate::api::handlers::proxy_helpers::stream_fetch_result(result, ct, None)
                .unwrap_or_else(|r| r);
            let (mut parts, body) = resp.into_parts();
            parts
                .headers
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
            Ok(Some(Response::from_parts(parts, body)))
        }
        Err(resp) => proxy_failure(resp),
    }
}

// ------------------------------------------------------------- every type ----

type Fut<'a, T> = futures::future::BoxFuture<'a, Result<Option<T>, Response>>;

/// The online terraform members of a group, in member order.
async fn members(state: &SharedState, repo: &Resolved) -> Vec<Resolved> {
    let mut out = Vec::new();
    for m in repo.members() {
        if let Ok(Some(r)) = handlers::find(state, m).await {
            if r.format == "terraform" && r.online() {
                out.push(r);
            }
        }
    }
    out
}

/// The module version entries of `m` on `repo`, `None` when it has none.
fn module_list<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    m: &'a Module,
    depth: usize,
) -> Fut<'a, Vec<Value>> {
    Box::pin(async move {
        let list = match repo.kind {
            NexusType::Hosted => hosted_modules(state, repo, m).await?,
            NexusType::Proxy => {
                let path = format!("v1/modules/{}/versions", m.source());
                proxy_doc(state, repo, &path)
                    .await?
                    .map(|d| module_entries(&d))
                    .unwrap_or_default()
            }
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                let mut per_member = Vec::new();
                for member in members(state, repo).await {
                    if let Ok(Some(l)) = module_list(state, &member, m, depth + 1).await {
                        per_member.push(l);
                    }
                }
                merge_entries(per_member)
            }
        };
        Ok((!list.is_empty()).then_some(list))
    })
}

/// The provider version entries of `id` on `repo`, `None` when it has none.
fn provider_list<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    id: &'a str,
    depth: usize,
) -> Fut<'a, Vec<Value>> {
    Box::pin(async move {
        let list = match repo.kind {
            NexusType::Hosted => hosted_providers(state, repo, id).await?,
            NexusType::Proxy => proxy_doc(state, repo, &format!("v1/providers/{id}/versions"))
                .await?
                .map(|d| provider_entries(&d))
                .unwrap_or_default(),
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                let mut per_member = Vec::new();
                for member in members(state, repo).await {
                    if let Ok(Some(l)) = provider_list(state, &member, id, depth + 1).await {
                        per_member.push(l);
                    }
                }
                merge_entries(per_member)
            }
        };
        Ok((!list.is_empty()).then_some(list))
    })
}

/// The platform document of `p` on `repo` (URLs not yet on a repository).
fn platform_document<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    p: &'a Platform,
    depth: usize,
) -> Fut<'a, Value> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_platform(state, repo, p).await,
            NexusType::Proxy => proxy_doc(state, repo, &p.doc_path()).await,
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for member in members(state, repo).await {
                    if let Ok(Some(doc)) = platform_document(state, &member, p, depth + 1).await {
                        return Ok(Some(doc));
                    }
                }
                Ok(None)
            }
        }
    })
}

fn file<'a>(
    state: &'a SharedState,
    repo: &'a Resolved,
    want: &'a Want,
    head: bool,
    depth: usize,
) -> Fut<'a, Response> {
    Box::pin(async move {
        match repo.kind {
            NexusType::Hosted => hosted_file(state, repo, want, head).await,
            NexusType::Proxy => proxy_file(state, repo, want, head).await,
            NexusType::Group => {
                if depth >= MAX_DEPTH {
                    return Ok(None);
                }
                for member in members(state, repo).await {
                    if let Ok(Some(resp)) = file(state, &member, want, head, depth + 1).await {
                        return Ok(Some(resp));
                    }
                }
                Ok(None)
            }
        }
    })
}

async fn file_answer(state: &SharedState, repo: &Resolved, want: &Want, head: bool) -> Response {
    match file(state, repo, want, head, 0).await {
        Ok(Some(resp)) => resp,
        Ok(None) => page(StatusCode::NOT_FOUND, head),
        Err(resp) => strip(resp, head),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m() -> Module {
        module("epns", "fbmod", "aws").unwrap()
    }

    fn p() -> Platform {
        platform("epns", "fbt", "1.0.0", "linux", "amd64").unwrap()
    }

    #[test]
    fn head_on_discovery_is_the_nexus_400() {
        let resp = head_exception(&Method::HEAD, ".well-known/terraform.json").unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(head_exception(&Method::GET, ".well-known/terraform.json").is_none());
        assert!(head_exception(&Method::HEAD, "v1/modules/ns/n/aws/versions").is_none());
    }
    #[test]
    fn paths_are_parsed() {
        let get = Method::GET;
        assert_eq!(
            parse(&get, "/.well-known/terraform.json"),
            Some(TfPath::Discovery)
        );
        assert_eq!(parse(&Method::HEAD, "/v1/api/token"), Some(TfPath::Token));
        assert_eq!(
            parse(&Method::PUT, "/v1/modules/epns/fbmod/aws/1.0.0/x.tar.gz"),
            Some(TfPath::ModuleUpload {
                module: m(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(
            parse(&get, "/v1/modules/epns/fbmod/aws"),
            Some(TfPath::ModuleBare)
        );
        assert_eq!(
            parse(&get, "/v1/modules/epns/fbmod/aws/versions"),
            Some(TfPath::ModuleVersions(m()))
        );
        assert_eq!(
            parse(&get, "/v1/modules/epns/fbmod/aws/1.0.0/download"),
            Some(TfPath::ModuleDownload {
                module: m(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(
            parse(
                &get,
                "/v1/modules/epns/fbmod/aws/1.0.0/epns-fbmod-aws_1.0.0.tar.gz"
            ),
            Some(TfPath::ModuleArchive {
                module: m(),
                version: "1.0.0".into()
            })
        );
        assert_eq!(
            parse(&get, "/v1/modules/epns/fbmod/aws/1.0.0/other.tar.gz"),
            None
        );
        assert_eq!(
            parse(
                &Method::PUT,
                "/v1/providers/epns/fbt/1.0.0/download/linux/amd64"
            ),
            Some(TfPath::ProviderUpload { platform: p() })
        );
        assert_eq!(
            parse(&get, "/v1/providers/epns/fbt/versions"),
            Some(TfPath::ProviderVersions {
                ns: "epns".into(),
                ty: "fbt".into()
            })
        );
        assert_eq!(
            parse(&get, "/v1/providers/epns/fbt/1.0.0/download/linux/amd64"),
            Some(TfPath::PlatformDoc(p()))
        );
        assert_eq!(
            parse(
                &get,
                "/v1/providers/epns/fbt/1.0.0/download/linux/amd64/SHA256SUMS.sig"
            ),
            Some(TfPath::PlatformFile {
                platform: p(),
                file: PlatformFile::Signature
            })
        );
        assert_eq!(
            parse(
                &get,
                "/v1/providers/epns/fbt/1.0.0/download/linux/amd64/a.zip"
            ),
            Some(TfPath::PlatformFile {
                platform: p(),
                file: PlatformFile::Zip("a.zip".into())
            })
        );
        assert_eq!(parse(&get, "/v1/providers/epns/fbt/1.0.0"), None);
        assert_eq!(parse(&get, "/v1/modules/epns/../aws/versions"), None);
        assert_eq!(parse(&Method::DELETE, "/.well-known/terraform.json"), None);
    }

    #[test]
    fn documents() {
        assert_eq!(
            discovery("http://h/repository/r"),
            json!({"modules.v1": "http://h/repository/r/v1/modules/",
                   "providers.v1": "http://h/repository/r/v1/providers/"})
        );
        assert_eq!(
            m().archive_path("1.0.0"),
            "v1/modules/epns/fbmod/aws/1.0.0/epns-fbmod-aws_1.0.0.tar.gz"
        );
        let doc = module_versions_doc("epns/fbmod/aws", vec![module_version("1.0.0")]);
        assert_eq!(module_entries(&doc).len(), 1);
        for k in ["version", "root", "submodules", "deprecation"] {
            assert!(module_entries(&doc)[0].get(k).is_some(), "{k}");
        }
        let rows = vec![
            (
                "1.0.0".to_string(),
                "linux".to_string(),
                "amd64".to_string(),
            ),
            ("1.0.0".into(), "darwin".into(), "arm64".into()),
            ("1.1.0".into(), "linux".into(), "amd64".into()),
        ];
        let doc = provider_versions_doc("epns/fbt", provider_version_entries(&rows));
        assert_eq!(doc["versions"][0]["platforms"].as_array().unwrap().len(), 2);
        assert_eq!(doc["versions"][1]["protocols"], json!(["5.0"]));
        assert_eq!(doc["warnings"], Value::Null);
        assert_eq!(sums("ab", "f.zip"), "ab  f.zip\n");
    }

    #[test]
    fn platform_documents_are_rewritten() {
        let key = ("ABC".to_string(), "armor".to_string());
        let mut doc = platform_doc("", &p(), "f.zip", "s", Some(&key));
        assert_eq!(doc["signing_keys"]["gpg_public_keys"][0]["key_id"], "ABC");
        rewrite_platform(&mut doc, "http://h/x");
        assert_eq!(doc["download_url"], "http://h/x/f.zip");
        assert_eq!(doc["shasums_url"], "http://h/x/SHA256SUMS");
        assert_eq!(doc["shasums_signature_url"], "http://h/x/SHA256SUMS.sig");
        assert_eq!(
            platform_doc("", &p(), "f", "s", None)["signing_keys"]["gpg_public_keys"],
            json!([])
        );
    }

    #[test]
    fn upstream_files_stay_below_the_remote() {
        let doc = json!({"download_url": "http://u/r/v1/x/f.zip", "shasums_url": "http://evil/S"});
        let z = PlatformFile::Zip("f.zip".into());
        assert_eq!(
            upstream_file_path("http://u/r/", Some(&doc), &p(), &z),
            "v1/x/f.zip"
        );
        assert_eq!(
            upstream_file_path("http://u/r", Some(&doc), &p(), &PlatformFile::Sums),
            "v1/providers/epns/fbt/1.0.0/download/linux/amd64/SHA256SUMS"
        );
    }

    #[test]
    fn uploads_are_checked() {
        assert_eq!(
            upload_filename(Some("attachment; filename=\"a.zip\""), "amd64"),
            "a.zip"
        );
        assert_eq!(upload_filename(None, "amd64"), "amd64");
        assert_eq!(
            upload_refusal(&p(), "amd64").unwrap(),
            "Provider binary must be a .zip file. Received: amd64"
        );
        let mut bad = p();
        bad.arch = "x.zip".into();
        assert_eq!(
            upload_refusal(&bad, "x.zip").unwrap(),
            "Invalid architecture 'x.zip'. Valid values are: 386, amd64, arm, arm64"
        );
        assert!(upload_refusal(&p(), "a.zip").is_none());
    }

    #[test]
    fn members_merge_first_wins() {
        let merged = merge_entries(vec![
            vec![json!({"version": "1", "from": "a"})],
            vec![
                json!({"version": "1", "from": "b"}),
                json!({"version": "2"}),
            ],
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0]["from"], "a");
    }

    #[test]
    fn the_public_key_and_its_id() {
        use pgp::composed::key::{KeyType, SecretKeyParamsBuilder};
        use pgp::types::KeyVersion;
        let mut params = SecretKeyParamsBuilder::default();
        params
            .version(KeyVersion::V4)
            .key_type(KeyType::Rsa(2048))
            .can_certify(true)
            .can_sign(true)
            .primary_user_id("t <t@example.invalid>".into())
            .passphrase(None);
        let mut rng = rand08::rngs::OsRng;
        let key = params
            .build()
            .unwrap()
            .generate(rng)
            .unwrap()
            .sign(&mut rng, String::new)
            .unwrap();
        let armored = key.to_armored_string(ArmorOptions::default()).unwrap();
        let (id, public) = public_key(&armored).unwrap();
        let want = format!("{:X}", key.key_id());
        assert_eq!(id, want.trim_start_matches('0'));
        assert!(public.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
        let signer = Signer::new(&armored, None).unwrap();
        let sig = signer.detached_binary(b"x").unwrap();
        let (pk, _) = SignedPublicKey::from_string(&public).unwrap();
        let sig = pgp::composed::StandaloneSignature::from_bytes(&sig[..]).unwrap();
        sig.verify(&pk, b"x").unwrap();
        assert!(public_key("nope").is_err());
    }
}
