//! Component upload, `POST /v1/components?repository=<name>` (multipart)
//! (REQ-NEXUS-CONTENT-007, 008, 009).
//!
//! The form is checked against the format's upload spec
//! ([`super::upload_specs`]), every asset is given its repository path, and
//! each one is then written as a `PUT /repository/<name>/<path>` through the
//! content dispatcher: write policy, strict content type, repository-view
//! privileges and the native format handler apply exactly as for a client
//! `PUT`. Before anything is written the write policy is checked for every
//! path, so a refused redeploy stores nothing.
//!
//! Formats: raw (directory + `assetN`/`assetN.filename`) and maven2 (GAV,
//! `assetN.extension`/`classifier`, a generated POM). Docker answers the
//! `500` error. The single-asset formats (npm, pypi, nuget, helm, apt,
//! ...) are forwarded as their own client's publish ([`super::upload_native`]).

use std::collections::BTreeMap;

use axum::{
    body::Body,
    extract::{multipart::MultipartRejection, Multipart, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Extension,
};
use bytes::Bytes;
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusPrincipal, NexusUser};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::{NexusError, ValidationEntry};
use crate::compat::nexus::repos::browse;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::CONTENT_PREFIX;

use super::dispatch::NativeRouter;
use super::{policy, upload_native, upload_specs};

#[derive(Debug, Deserialize)]
pub struct UploadQuery {
    pub repository: Option<String>,
}

/// Where a multipart field goes, read from its name below `<format>.`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// A component field (`raw.directory`).
    Component(String),
    /// The file of asset `<suffix>` (`raw.asset1`, `npm.asset`).
    AssetFile(String),
    /// A field of asset `<suffix>` (`raw.asset1.filename`).
    AssetField(String, String),
}

/// The key of the multipart field `name` for `format`; `None` for a field
/// of another format.
pub fn classify(format: &str, name: &str) -> Option<Key> {
    let rest = name.strip_prefix(format)?.strip_prefix('.')?;
    let Some(after) = rest.strip_prefix("asset") else {
        return Some(Key::Component(rest.to_string()));
    };
    let digits = after
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after.len());
    let (suffix, tail) = after.split_at(digits);
    match tail {
        "" => Some(Key::AssetFile(suffix.to_string())),
        t => match t.strip_prefix('.') {
            Some(field) if !field.is_empty() => {
                Some(Key::AssetField(suffix.to_string(), field.to_string()))
            }
            _ => Some(Key::Component(rest.to_string())),
        },
    }
}

/// The file of one asset, spooled to disk.
#[derive(Debug)]
pub struct Spooled {
    pub path: tempfile::TempPath,
    pub len: u64,
    /// The file name the client sent with the part.
    pub file_name: Option<String>,
}

/// One asset of the form.
#[derive(Debug, Default)]
pub struct AssetPart {
    pub file: Option<Spooled>,
    pub fields: BTreeMap<String, String>,
}

/// The parsed form: component fields and the assets by suffix.
#[derive(Debug, Default)]
pub struct Form {
    pub component: BTreeMap<String, String>,
    pub assets: BTreeMap<String, AssetPart>,
}

impl Form {
    /// The assets in suffix order (`1`, `2`, ..., `10`).
    pub fn ordered(&self) -> Vec<(&String, &AssetPart)> {
        let mut v: Vec<_> = self.assets.iter().collect();
        v.sort_by_key(|(s, _)| (s.len(), (*s).clone()));
        v
    }

    fn value(&self, field: &str) -> Option<&str> {
        self.component
            .get(field)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
    }
}

/// The name Nexus shows for an upload field in its error messages.
pub fn display_name(format: &str, field: &str) -> String {
    let known = match (format, field) {
        ("maven2", "groupId") => "Group ID",
        ("maven2", "artifactId") => "Artifact ID",
        ("maven2", "generate-pom") => "Generate a POM file with these coordinates",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    let mut c = field.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The validation errors of `form` against the upload spec of `format`
/// (empty when the form is complete).
pub fn validate(format: &str, spec: &serde_json::Value, form: &Form) -> Vec<ValidationEntry> {
    let mut errors = Vec::new();
    for f in upload_specs::component_fields(spec) {
        if !f.optional && f.kind != "BOOLEAN" && form.value(&f.name).is_none() {
            errors.push(ValidationEntry::new(
                f.name.clone(),
                format!(
                    "Missing required component field '{}'",
                    display_name(format, &f.name)
                ),
            ));
        }
    }
    if form.assets.is_empty() {
        errors.push(ValidationEntry::new("*", "No assets found in upload"));
    }
    for (suffix, asset) in form.ordered() {
        for f in upload_specs::asset_fields(spec) {
            let missing = if f.kind == "FILE" {
                asset.file.is_none()
            } else {
                !f.optional
                    && asset
                        .fields
                        .get(&f.name)
                        .is_none_or(|v| v.trim().is_empty())
            };
            if missing {
                errors.push(ValidationEntry::new(
                    f.name.clone(),
                    format!(
                        "Missing required asset field '{}' on '{}'",
                        display_name(format, &f.name),
                        suffix
                    ),
                ));
            }
        }
    }
    errors
}

/// What one planned write sends.
#[derive(Debug)]
pub enum Content<'a> {
    File(&'a Spooled),
    Generated(Bytes),
}

/// One write of the upload: the repository path (no leading `/`) and its
/// content.
#[derive(Debug)]
pub struct Write<'a> {
    pub path: String,
    pub content: Content<'a>,
}

/// The raw paths: `<directory>/<filename>` per asset.
pub fn raw_writes(form: &Form) -> Vec<Write<'_>> {
    let dir = form.value("directory").unwrap_or("").trim_matches('/');
    form.ordered()
        .into_iter()
        .filter_map(|(_, a)| {
            let name = a.fields.get("filename")?.trim().trim_matches('/');
            let path = if dir.is_empty() {
                name.to_string()
            } else {
                format!("{dir}/{name}")
            };
            Some(Write {
                path,
                content: Content::File(a.file.as_ref()?),
            })
        })
        .collect()
}

/// XML text escaping for the generated POM.
fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The POM Nexus generates for `generate-pom`.
pub fn generated_pom(group: &str, artifact: &str, version: &str, packaging: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <project xmlns=\"http://maven.apache.org/POM/4.0.0\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
         xsi:schemaLocation=\"http://maven.apache.org/POM/4.0.0 \
         http://maven.apache.org/xsd/maven-4.0.0.xsd\">\n  \
         <modelVersion>4.0.0</modelVersion>\n  \
         <groupId>{}</groupId>\n  \
         <artifactId>{}</artifactId>\n  \
         <version>{}</version>\n  \
         <packaging>{}</packaging>\n\
         </project>\n",
        xml(group),
        xml(artifact),
        xml(version),
        xml(packaging)
    )
}

/// The maven2 paths: `<g/r/o/u/p>/<a>/<v>/<a>-<v>[-<classifier>].<ext>` per
/// asset, then the generated POM when asked for (and none was uploaded).
pub fn maven_writes(form: &Form) -> Vec<Write<'_>> {
    let (Some(g), Some(a), Some(v)) = (
        form.value("groupId"),
        form.value("artifactId"),
        form.value("version"),
    ) else {
        return Vec::new();
    };
    let base = format!("{}/{a}/{v}", g.replace('.', "/"));
    let mut writes = Vec::new();
    let mut has_pom = false;
    let mut main_ext = None;
    for (_, asset) in form.ordered() {
        let Some(file) = asset.file.as_ref() else {
            continue;
        };
        let ext = asset
            .fields
            .get("extension")
            .map(|e| e.trim().trim_start_matches('.'))
            .unwrap_or("");
        let classifier = asset
            .fields
            .get("classifier")
            .map(|c| c.trim())
            .filter(|c| !c.is_empty());
        if classifier.is_none() {
            has_pom |= ext == "pom";
            if ext != "pom" && main_ext.is_none() {
                main_ext = Some(ext.to_string());
            }
        }
        let file_name = match classifier {
            Some(c) => format!("{a}-{v}-{c}.{ext}"),
            None => format!("{a}-{v}.{ext}"),
        };
        writes.push(Write {
            path: format!("{base}/{file_name}"),
            content: Content::File(file),
        });
    }
    let generate = form
        .value("generate-pom")
        .is_some_and(|b| b.eq_ignore_ascii_case("true"));
    if generate && !has_pom {
        let packaging = form
            .value("packaging")
            .map(str::to_string)
            .or(main_ext)
            .unwrap_or_else(|| "jar".to_string());
        writes.push(Write {
            path: format!("{base}/{a}-{v}.pom"),
            content: Content::Generated(Bytes::from(generated_pom(g, a, v, &packaging))),
        });
    }
    writes
}

/// The `500` Nexus answers a docker upload with.
pub fn docker_refusal() -> Response {
    NexusError::server_text(
        "java.lang.UnsupportedOperationException: Docker uploads are not supported",
    )
    .into_response()
}

/// Reads the multipart body of `format` into a [`Form`], file parts
/// spooled to temporary files.
async fn read_form(format: &str, mut multipart: Multipart) -> Result<Form, Response> {
    let bad = |m: String| NexusError::xo_text(StatusCode::BAD_REQUEST, m).into_response();
    let mut form = Form::default();
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| bad(e.body_text()))?
    {
        let Some(key) = field.name().and_then(|n| classify(format, n)) else {
            continue;
        };
        match key {
            Key::AssetFile(suffix) => {
                let file_name = field
                    .file_name()
                    .map(|n| n.rsplit(['/', '\\']).next().unwrap_or(n).to_string())
                    .filter(|n| !n.is_empty());
                let tmp = tempfile::NamedTempFile::new()
                    .map_err(|e| NexusError::server_text(e.to_string()).into_response())?
                    .into_temp_path();
                let mut out = tokio::fs::File::create(&tmp)
                    .await
                    .map_err(|e| NexusError::server_text(e.to_string()).into_response())?;
                let mut len = 0u64;
                while let Some(chunk) = field.chunk().await.map_err(|e| bad(e.body_text()))? {
                    len += chunk.len() as u64;
                    out.write_all(&chunk)
                        .await
                        .map_err(|e| NexusError::server_text(e.to_string()).into_response())?;
                }
                out.flush()
                    .await
                    .map_err(|e| NexusError::server_text(e.to_string()).into_response())?;
                form.assets.entry(suffix).or_default().file = Some(Spooled {
                    path: tmp,
                    len,
                    file_name,
                });
            }
            Key::AssetField(suffix, name) => {
                let value = field.text().await.map_err(|e| bad(e.body_text()))?;
                form.assets
                    .entry(suffix)
                    .or_default()
                    .fields
                    .insert(name, value);
            }
            Key::Component(name) => {
                let value = field.text().await.map_err(|e| bad(e.body_text()))?;
                form.component.insert(name, value);
            }
        }
    }
    Ok(form)
}

/// A refused write as the upload answers it: the content-path text becomes
/// the `ValidationErrorXO{...}` text, anything else passes through.
async fn as_upload_error(resp: Response) -> Response {
    let status = resp.status();
    let is_text = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/plain"));
    if !status.is_client_error() || !is_text {
        return resp;
    }
    let (parts, body) = resp.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a refusal text from the dispatcher, capped at 1 MiB (#1608)
    let read = axum::body::to_bytes(body, 1 << 20).await;
    match read {
        Ok(b) if !b.is_empty() => {
            NexusError::xo_text(status, String::from_utf8_lossy(&b).into_owned()).into_response()
        }
        _ => Response::from_parts(parts, Body::empty()),
    }
}

/// The percent-encoded `/repository/<repo>/<path>` of a write.
pub fn content_uri(repo: &str, path: &str) -> String {
    let enc: Vec<String> = path
        .split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect();
    format!(
        "{CONTENT_PREFIX}/{}/{}",
        urlencoding::encode(repo),
        enc.join("/")
    )
}

/// Everything a write through the dispatcher carries over from the upload.
pub(crate) struct Caller<'a> {
    pub(crate) state: &'a SharedState,
    pub(crate) native: &'a NativeRouter,
    pub(crate) headers: &'a HeaderMap,
    pub(crate) principal: NexusPrincipal,
    pub(crate) authz: Authz,
}

impl Caller<'_> {
    pub(crate) async fn put(&self, repo: &str, w: &Write<'_>) -> Response {
        let (body, len) = match &w.content {
            Content::Generated(b) => (Body::from(b.clone()), b.len() as u64),
            Content::File(f) => match tokio::fs::File::open(&f.path).await {
                Ok(file) => (
                    Body::from_stream(tokio_util::io::ReaderStream::new(file)),
                    f.len,
                ),
                Err(e) => return NexusError::server_text(e.to_string()).into_response(),
            },
        };
        let mime = mime_guess::from_path(&w.path)
            .first_raw()
            .unwrap_or("application/octet-stream");
        self.send(
            Method::PUT,
            content_uri(repo, &w.path),
            HeaderMap::from_iter([(header::CONTENT_TYPE, HeaderValue::from_static(mime))]),
            body,
            len,
        )
        .await
    }

    /// A single-asset upload as its format's own client sends it.
    async fn publish(&self, repo: &str, p: upload_native::Publish<'_>) -> Response {
        let mut extra = HeaderMap::new();
        if let Ok(ct) = HeaderValue::from_str(&p.content_type) {
            extra.insert(header::CONTENT_TYPE, ct);
        }
        if let Some(name) = p.file_name.as_deref() {
            if let Ok(v) = HeaderValue::from_str(name) {
                extra.insert("x-filename", v);
            }
            let quoted = name.replace('"', "");
            if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{quoted}\"")) {
                extra.insert(header::CONTENT_DISPOSITION, v);
            }
        }
        if let Some(v) = p
            .subdir
            .as_deref()
            .and_then(|s| HeaderValue::from_str(s).ok())
        {
            extra.insert("x-conda-subdir", v);
        }
        let uri = format!("{CONTENT_PREFIX}/{}{}", urlencoding::encode(repo), p.path);
        let (method, len) = (p.method.clone(), p.content_length());
        self.send(method, uri, extra, p.into_body(), len).await
    }

    /// `method uri` through the dispatcher with the caller's credentials.
    async fn send(
        &self,
        method: Method,
        uri: String,
        extra: HeaderMap,
        body: Body,
        len: u64,
    ) -> Response {
        let mut request = Request::new(body);
        *request.method_mut() = method;
        *request.uri_mut() = match uri.parse() {
            Ok(u) => u,
            Err(_) => return NexusError::siesta(StatusCode::BAD_REQUEST).into_response(),
        };
        let rest = request
            .uri()
            .path()
            .strip_prefix(CONTENT_PREFIX)
            .unwrap_or_default()
            .trim_start_matches('/');
        let rest = urlencoding::decode(rest)
            .map(|c| c.into_owned())
            .unwrap_or_else(|_| rest.to_string());
        let h = request.headers_mut();
        for name in [header::AUTHORIZATION, header::COOKIE, header::HOST] {
            if let Some(v) = self.headers.get(&name) {
                h.insert(name, v.clone());
            }
        }
        h.extend(extra);
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        request.extensions_mut().insert(self.principal.clone());
        request.extensions_mut().insert(self.authz.clone());
        super::dispatch::dispatch(
            State(self.state.clone()),
            Extension(self.native.clone()),
            Path(rest),
            request,
        )
        .await
    }
}

/// `POST /v1/components?repository=<name>` → `204` (REQ-NEXUS-CONTENT-007,
/// 008, 009).
#[allow(clippy::too_many_arguments)]
pub async fn upload(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Extension(native): Extension<NativeRouter>,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    multipart: Result<Multipart, MultipartRejection>,
) -> Response {
    let Some(name) = q.repository.as_deref().filter(|n| !n.is_empty()) else {
        return NexusError::siesta(StatusCode::UNPROCESSABLE_ENTITY).into_response();
    };
    let repo = match browse::resolve(&state, &user, &authz, name, "browse").await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    if matches!(repo.format.as_str(), "docker" | "oci") {
        return docker_refusal();
    }
    if repo.kind != NexusType::Hosted {
        return NexusError::xo_text(
            StatusCode::BAD_REQUEST,
            format!(
                "Uploading components to a '{}' type repository is unsupported, must be 'hosted'",
                repo.kind.as_str()
            ),
        )
        .into_response();
    }
    let Some(spec) = upload_specs::of(&repo.format) else {
        return NexusError::siesta(StatusCode::NOT_FOUND).into_response();
    };
    let multipart = match multipart {
        Ok(m) => m,
        Err(e) => {
            return NexusError::xo_text(StatusCode::BAD_REQUEST, e.body_text()).into_response()
        }
    };
    let form = match read_form(&repo.format, multipart).await {
        Ok(f) => f,
        Err(resp) => return resp,
    };
    let errors = validate(&repo.format, spec, &form);
    if !errors.is_empty() {
        return NexusError::validation_entries(errors).into_response();
    }
    let caller = Caller {
        state: &state,
        native: &native,
        headers: &headers,
        principal: NexusPrincipal::User(user.0.clone()),
        authz,
    };
    let writes = match repo.format.as_str() {
        "raw" => raw_writes(&form),
        "maven2" => maven_writes(&form),
        other => {
            return match upload_native::plan(other, &form).await {
                Ok(p) => {
                    let resp = caller.publish(&repo.repo.key, p).await;
                    if resp.status().is_success() {
                        StatusCode::NO_CONTENT.into_response()
                    } else {
                        as_upload_error(resp).await
                    }
                }
                Err(text) => NexusError::xo_text(StatusCode::BAD_REQUEST, text).into_response(),
            };
        }
    };
    // The write policy of every path first: a refused redeploy stores nothing.
    let policy = repo.write_policy();
    for w in &writes {
        let current = match policy::current(&state.db, repo.repo.id, &w.path).await {
            Ok(c) => c,
            Err(e) => {
                return NexusError::from(crate::error::AppError::Database(e.to_string()))
                    .into_response()
            }
        };
        if let Some(refusal) = policy::write_policy_refusal(
            &policy,
            &repo.format,
            &repo.repo.key,
            &w.path,
            current.is_some(),
        ) {
            return as_upload_error(refusal).await;
        }
    }
    for w in &writes {
        let resp = caller.put(&repo.repo.key, w).await;
        if !resp.status().is_success() {
            return as_upload_error(resp).await;
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn spooled() -> Spooled {
        Spooled {
            path: tempfile::NamedTempFile::new().unwrap().into_temp_path(),
            len: 0,
            file_name: None,
        }
    }

    fn asset(file: bool, fields: &[(&str, &str)]) -> AssetPart {
        AssetPart {
            file: file.then(spooled),
            fields: fields
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    fn form(component: &[(&str, &str)], assets: Vec<(&str, AssetPart)>) -> Form {
        Form {
            component: component
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            assets: assets
                .into_iter()
                .map(|(s, a)| (s.to_string(), a))
                .collect(),
        }
    }

    #[test]
    fn field_names_classify_below_the_format() {
        assert_eq!(
            classify("raw", "raw.directory"),
            Some(Key::Component("directory".into()))
        );
        assert_eq!(
            classify("raw", "raw.asset1"),
            Some(Key::AssetFile("1".into()))
        );
        assert_eq!(
            classify("raw", "raw.asset12.filename"),
            Some(Key::AssetField("12".into(), "filename".into()))
        );
        assert_eq!(
            classify("npm", "npm.asset"),
            Some(Key::AssetFile("".into()))
        );
        assert_eq!(
            classify("maven2", "maven2.generate-pom"),
            Some(Key::Component("generate-pom".into()))
        );
        assert_eq!(classify("raw", "maven2.asset1"), None);
        assert_eq!(classify("raw", "rawx.asset1"), None);
    }

    #[test]
    fn a_missing_directory_is_named_in_the_error() {
        let spec = upload_specs::of("raw").unwrap();
        let f = form(&[], vec![("1", asset(true, &[("filename", "a.bin")]))]);
        assert_eq!(
            validate("raw", spec, &f),
            [ValidationEntry::new(
                "directory",
                "Missing required component field 'Directory'"
            )]
        );
        let f = form(&[("directory", "/x")], vec![("1", asset(true, &[]))]);
        assert_eq!(
            validate("raw", spec, &f),
            [ValidationEntry::new(
                "filename",
                "Missing required asset field 'Filename' on '1'"
            )]
        );
        let f = form(&[("directory", "/x")], vec![]);
        assert_eq!(validate("raw", spec, &f).len(), 1);
    }

    #[test]
    fn maven_requires_the_gav_and_an_extension() {
        let spec = upload_specs::of("maven2").unwrap();
        let f = form(
            &[("generate-pom", "true")],
            vec![("1", asset(true, &[("extension", "jar")]))],
        );
        let msgs: Vec<String> = validate("maven2", spec, &f)
            .into_iter()
            .map(|e| e.message)
            .collect();
        assert_eq!(
            msgs,
            [
                "Missing required component field 'Group ID'",
                "Missing required component field 'Artifact ID'",
                "Missing required component field 'Version'"
            ]
        );
    }

    #[test]
    fn raw_files_land_in_the_directory() {
        let f = form(
            &[("directory", "/up/load/")],
            vec![
                ("2", asset(true, &[("filename", "b.bin")])),
                ("1", asset(true, &[("filename", "a.bin")])),
                ("10", asset(true, &[("filename", "c.bin")])),
            ],
        );
        let paths: Vec<String> = raw_writes(&f).into_iter().map(|w| w.path).collect();
        assert_eq!(paths, ["up/load/a.bin", "up/load/b.bin", "up/load/c.bin"]);
        let f = form(
            &[("directory", "/")],
            vec![("1", asset(true, &[("filename", "a.bin")]))],
        );
        assert_eq!(raw_writes(&f)[0].path, "a.bin");
    }

    #[test]
    fn maven_paths_and_the_generated_pom() {
        let f = form(
            &[
                ("groupId", "io.ep"),
                ("artifactId", "lib"),
                ("version", "2.0"),
                ("generate-pom", "true"),
            ],
            vec![
                ("1", asset(true, &[("extension", "jar")])),
                (
                    "2",
                    asset(true, &[("extension", "jar"), ("classifier", "sources")]),
                ),
            ],
        );
        let w = maven_writes(&f);
        let paths: Vec<&str> = w.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "io/ep/lib/2.0/lib-2.0.jar",
                "io/ep/lib/2.0/lib-2.0-sources.jar",
                "io/ep/lib/2.0/lib-2.0.pom"
            ]
        );
        let Content::Generated(pom) = &w[2].content else {
            panic!("pom not generated")
        };
        let pom = String::from_utf8(pom.to_vec()).unwrap();
        for part in [
            "<groupId>io.ep</groupId>",
            "<artifactId>lib</artifactId>",
            "<version>2.0</version>",
            "<packaging>jar</packaging>",
        ] {
            assert!(pom.contains(part), "{part} in {pom}");
        }
    }

    #[test]
    fn no_pom_without_generate_pom_or_with_an_uploaded_one() {
        let gav = [("groupId", "g"), ("artifactId", "a"), ("version", "1")];
        let f = form(&gav, vec![("1", asset(true, &[("extension", "jar")]))]);
        assert_eq!(maven_writes(&f).len(), 1);
        let mut c = gav.to_vec();
        c.push(("generate-pom", "true"));
        let f = form(
            &c,
            vec![
                ("1", asset(true, &[("extension", "jar")])),
                ("2", asset(true, &[("extension", "pom")])),
            ],
        );
        assert_eq!(maven_writes(&f).len(), 2);
    }

    #[test]
    fn display_names_and_escaping() {
        assert_eq!(display_name("raw", "directory"), "Directory");
        assert_eq!(display_name("maven2", "groupId"), "Group ID");
        assert_eq!(xml("a<b&c>"), "a&lt;b&amp;c&gt;");
        assert_eq!(content_uri("r", "a b/c.txt"), "/repository/r/a%20b/c.txt");
    }

    #[tokio::test]
    async fn refusals_become_validation_text() {
        let refusal =
            policy::write_policy_refusal("ALLOW_ONCE", "raw", "r", "a.txt", true).unwrap();
        let resp = as_upload_error(refusal).await;
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        #[allow(clippy::disallowed_methods)]
        let body = axum::body::to_bytes(resp.into_body(), 1 << 16)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&body),
            "ValidationErrorXO{id='*', message='r/a.txt -  cannot be updated as asset already exists and redeploy is not allowed'}"
        );
        let docker = docker_refusal();
        assert_eq!(docker.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
