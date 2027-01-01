//! Component upload of the single-asset formats (N3.1): the asset of a
//! `POST /v1/components` form becomes the request the format's own client
//! sends, written through the content dispatcher like any client upload.
//!
//! | format   | request through `/repository/<r>`                         |
//! |----------|-----------------------------------------------------------|
//! | npm      | `PUT /<name>` publish document built from `package.json`  |
//! | pypi     | `POST /` twine form (`name`/`version` from the metadata)  |
//! | nuget    | `PUT /api/v2/package`, the `.nupkg` as the body           |
//! | helm     | `POST /api/charts`, multipart `chart`                     |
//! | apt      | `POST /upload`, the `.deb` with its file name             |
//! | rubygems | `POST /api/v1/gems`, the `.gem` as the body               |
//! | r        | `PUT /<pathId>`                                           |
//! | yum      | `PUT /<directory>/<filename>`                             |
//! | conda    | `POST /upload`, subdir from `arch`                        |
//! | composer | `PUT /api/packages[?version=]`                            |
//! | go       | `PUT /<module>/@v/<version>.zip`, module from the zip     |
//!
//! Formats without a native content mount (alpine, ansiblegalaxy, pub,
//! swift, terraform) are refused with a `400`.

use std::io::Read;
use std::path::Path as FsPath;

use axum::body::Body;
use axum::http::Method;
use base64::Engine;
use bytes::Bytes;
use futures::StreamExt;
use sha1::{Digest, Sha1};

use super::upload::{Form, Spooled};

/// One piece of a forwarded body.
#[derive(Debug)]
pub enum Segment<'a> {
    Bytes(Bytes),
    File(&'a Spooled),
}

impl Segment<'_> {
    fn len(&self) -> u64 {
        match self {
            Segment::Bytes(b) => b.len() as u64,
            Segment::File(f) => f.len,
        }
    }
}

/// The request a single-asset upload is forwarded as.
#[derive(Debug)]
pub struct Publish<'a> {
    pub method: Method,
    /// Below the repository, leading `/`, already percent-encoded (with the
    /// query, if any).
    pub path: String,
    pub content_type: String,
    /// The asset's file name, sent as `X-Filename` and `Content-Disposition`.
    pub file_name: Option<String>,
    /// `X-Conda-Subdir`.
    pub subdir: Option<String>,
    pub body: Vec<Segment<'a>>,
}

impl Publish<'_> {
    pub fn content_length(&self) -> u64 {
        self.body.iter().map(Segment::len).sum()
    }

    /// The body as a stream: files are opened as they are reached.
    pub fn into_body(self) -> Body {
        let parts: Vec<Result<Bytes, std::path::PathBuf>> = self
            .body
            .into_iter()
            .map(|s| match s {
                Segment::Bytes(b) => Ok(b),
                Segment::File(f) => Err(f.path.to_path_buf()),
            })
            .collect();
        let stream = futures::stream::iter(parts)
            .then(|p| async move {
                match p {
                    Ok(b) => {
                        futures::stream::once(async move { Ok::<_, std::io::Error>(b) }).boxed()
                    }
                    Err(path) => match tokio::fs::File::open(&path).await {
                        Ok(f) => tokio_util::io::ReaderStream::new(f).boxed(),
                        Err(e) => futures::stream::once(async move { Err(e) }).boxed(),
                    },
                }
            })
            .flatten();
        Body::from_stream(stream)
    }
}

/// Why an upload cannot be forwarded: the `400` text.
pub type Refusal = String;

/// The not-supported text of a format without a native publish.
pub fn unsupported(format: &str) -> Refusal {
    format!("Component upload is not supported for format '{format}'")
}

/// One path segment, percent-encoded (`@` kept for npm scopes, `!` for go
/// escapes).
pub fn seg(s: &str) -> String {
    urlencoding::encode(s)
        .replace("%40", "@")
        .replace("%21", "!")
}

/// `/`-separated path, each segment encoded, empty segments dropped.
pub fn enc_path(path: &str) -> String {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(seg)
        .collect::<Vec<_>>()
        .join("/")
}

/// The only asset of a single-asset form.
fn the_asset(
    form: &Form,
) -> Result<(&Spooled, &std::collections::BTreeMap<String, String>), Refusal> {
    form.assets
        .values()
        .find_map(|a| a.file.as_ref().map(|f| (f, &a.fields)))
        .ok_or_else(|| "No assets found in upload".to_string())
}

fn component<'a>(form: &'a Form, field: &str) -> Option<&'a str> {
    form.component
        .get(field)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
}

/// A body that is just the file.
fn raw<'a>(
    method: Method,
    path: String,
    file: &'a Spooled,
    file_name: Option<String>,
) -> Publish<'a> {
    Publish {
        method,
        path,
        content_type: "application/octet-stream".to_string(),
        file_name,
        subdir: None,
        body: vec![Segment::File(file)],
    }
}

/// A `multipart/form-data` body: text fields, then the file as `file_field`.
pub fn multipart<'a>(
    boundary: &str,
    texts: &[(&str, &str)],
    file_field: &str,
    file_name: &str,
    file: &'a Spooled,
) -> (String, Vec<Segment<'a>>) {
    let q = |s: &str| s.replace('"', "%22").replace(['\r', '\n'], " ");
    let mut head = String::new();
    for (k, v) in texts {
        head.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{v}\r\n",
            q(k)
        ));
    }
    head.push_str(&format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n",
        q(file_field),
        q(file_name)
    ));
    (
        format!("multipart/form-data; boundary={boundary}"),
        vec![
            Segment::Bytes(Bytes::from(head)),
            Segment::File(file),
            Segment::Bytes(Bytes::from(format!("\r\n--{boundary}--\r\n"))),
        ],
    )
}

/// `Name:`/`Version:` of a core-metadata (PKG-INFO, METADATA) text.
pub fn core_metadata(text: &str) -> Option<(String, String)> {
    let mut name = None;
    let mut version = None;
    for line in text.lines() {
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Name:") {
            name.get_or_insert_with(|| v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("Version:") {
            version.get_or_insert_with(|| v.trim().to_string());
        }
    }
    Some((name?, version?))
}

/// `(name, version)` from a pypi file name: a wheel's first two fields, an
/// sdist's stem split at its last `-`.
pub fn pypi_name_from_file(file_name: &str) -> Option<(String, String)> {
    if let Some(stem) = file_name.strip_suffix(".whl") {
        let mut it = stem.split('-');
        let (n, v) = (it.next()?, it.next()?);
        return (!n.is_empty() && !v.is_empty()).then(|| (n.to_string(), v.to_string()));
    }
    let stem = [".tar.gz", ".tgz", ".tar.bz2", ".zip", ".egg"]
        .iter()
        .find_map(|e| file_name.strip_suffix(e))?;
    let (n, v) = stem.rsplit_once('-')?;
    (!n.is_empty() && !v.is_empty()).then(|| (n.to_string(), v.to_string()))
}

/// A top-level member `<dir>/<leaf>` (exactly one directory deep) of a
/// gzipped tarball.
fn tgz_member(path: &FsPath, leaf: &str) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    for entry in archive.entries().ok()? {
        let mut entry = entry.ok()?;
        let p = entry.path().ok()?.to_string_lossy().into_owned();
        let parts: Vec<&str> = p.trim_start_matches("./").split('/').collect();
        if parts.len() == 2 && parts[1] == leaf {
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).ok()?;
            return Some(buf);
        }
    }
    None
}

/// The first zip member whose name satisfies `pick`.
fn zip_member(path: &FsPath, pick: impl Fn(&str) -> bool) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let idx = (0..zip.len()).find(|&i| {
        zip.name_for_index(i)
            .and_then(Result::ok)
            .is_some_and(|n| pick(&n))
    })?;
    let mut entry = zip.by_index(idx).ok()?;
    let mut buf = Vec::new();
    entry.read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// The pypi `(name, version)` of a spooled distribution: its own metadata,
/// else its file name.
fn pypi_metadata(path: &FsPath, file_name: Option<&str>) -> Option<(String, String)> {
    let from_meta = tgz_member(path, "PKG-INFO")
        .or_else(|| {
            zip_member(path, |n| {
                n.ends_with(".dist-info/METADATA")
                    || n.ends_with("/PKG-INFO") && n.matches('/').count() == 1
            })
        })
        .and_then(|b| core_metadata(&String::from_utf8_lossy(&b)));
    from_meta.or_else(|| pypi_name_from_file(file_name?))
}

/// The npm publish document of a tarball and its `package.json`.
pub fn npm_publish_document(
    package_json: &serde_json::Value,
    tarball: &[u8],
) -> Result<(String, serde_json::Value), Refusal> {
    let name = package_json
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or("package.json has no name")?;
    let version = package_json
        .get("version")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or("package.json has no version")?;
    let short = name.rsplit('/').next().unwrap_or(name);
    let file = format!("{short}-{version}.tgz");
    let shasum = hex::encode(Sha1::digest(tarball));
    let mut manifest = package_json.clone();
    if let Some(m) = manifest.as_object_mut() {
        m.insert("_id".into(), format!("{name}@{version}").into());
        m.insert(
            "dist".into(),
            serde_json::json!({ "shasum": shasum, "tarball": format!("{name}/-/{file}") }),
        );
    }
    let doc = serde_json::json!({
        "_id": name,
        "name": name,
        "dist-tags": { "latest": version },
        "versions": { version: manifest },
        "_attachments": { file: {
            "content_type": "application/octet-stream",
            "data": base64::engine::general_purpose::STANDARD.encode(tarball),
            "length": tarball.len(),
        }},
    });
    Ok((name.to_string(), doc))
}

/// The go module path of a module zip (`<module>@<version>/...`).
fn go_module(path: &FsPath) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let zip = zip::ZipArchive::new(file).ok()?;
    let first = zip.name_for_index(0)?.ok()?;
    let (module, _) = first.split_once('@')?;
    (!module.is_empty()).then(|| module.to_string())
}

/// The go proxy escaping of a module path or version (`A` → `!a`).
pub fn go_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_uppercase() {
            out.push('!');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Runs a blocking archive read off the runtime.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

/// The forwarded request of a single-asset upload of `format`.
pub async fn plan<'a>(format: &str, form: &'a Form) -> Result<Publish<'a>, Refusal> {
    let (file, fields) = the_asset(form)?;
    let file_name = file.file_name.clone();
    let boundary = format!("nexus-upload-{}", uuid::Uuid::new_v4().simple());
    match format {
        "nuget" => Ok(raw(Method::PUT, "/api/v2/package".into(), file, file_name)),
        "rubygems" => Ok(raw(Method::POST, "/api/v1/gems".into(), file, file_name)),
        "apt" => Ok(raw(
            Method::POST,
            "/upload".into(),
            file,
            Some(file_name.unwrap_or_else(|| "upload.deb".into())),
        )),
        "composer" => {
            let path = match component(form, "version") {
                Some(v) => format!("/api/packages?version={}", urlencoding::encode(v)),
                None => "/api/packages".to_string(),
            };
            Ok(raw(Method::PUT, path, file, file_name))
        }
        "r" => {
            let p = fields
                .get("pathId")
                .map(|p| p.trim())
                .filter(|p| !p.trim_matches('/').is_empty())
                .ok_or("Missing required asset field 'PathId'")?;
            let name = p.rsplit('/').next().map(str::to_string);
            Ok(raw(Method::PUT, format!("/{}", enc_path(p)), file, name))
        }
        "yum" => {
            let name = fields
                .get("filename")
                .map(|f| f.trim().trim_matches('/'))
                .filter(|f| !f.is_empty())
                .ok_or("Missing required asset field 'Filename'")?;
            let full = match component(form, "directory").map(|d| d.trim_matches('/')) {
                Some(d) if !d.is_empty() => format!("{d}/{name}"),
                _ => name.to_string(),
            };
            Ok(raw(
                Method::PUT,
                format!("/{}", enc_path(&full)),
                file,
                Some(name.rsplit('/').next().unwrap_or(name).to_string()),
            ))
        }
        "conda" => {
            let name = component(form, "filename")
                .map(str::to_string)
                .or(file_name)
                .ok_or("Missing required component field 'Filename'")?;
            let mut p = raw(Method::POST, "/upload".into(), file, Some(name));
            p.subdir = component(form, "arch").map(str::to_string);
            Ok(p)
        }
        "helm" => {
            let name = file_name.unwrap_or_else(|| "chart.tgz".into());
            let (ct, body) = multipart(&boundary, &[], "chart", &name, file);
            Ok(Publish {
                method: Method::POST,
                path: "/api/charts".into(),
                content_type: ct,
                file_name: None,
                subdir: None,
                body,
            })
        }
        "pypi" => {
            let path = file.path.to_path_buf();
            let fname = file_name.clone();
            let (name, version) = blocking(move || pypi_metadata(&path, fname.as_deref()))
                .await
                .flatten()
                .ok_or("Unable to read the name and version of the pypi package")?;
            let upload_name = file_name.unwrap_or_else(|| format!("{name}-{version}.tar.gz"));
            let (ct, body) = multipart(
                &boundary,
                &[
                    (":action", "file_upload"),
                    ("protocol_version", "1"),
                    ("name", &name),
                    ("version", &version),
                ],
                "content",
                &upload_name,
                file,
            );
            Ok(Publish {
                method: Method::POST,
                path: "/".into(),
                content_type: ct,
                file_name: None,
                subdir: None,
                body,
            })
        }
        "npm" => {
            let path = file.path.to_path_buf();
            let read = blocking(move || {
                let pkg = tgz_member(&path, "package.json")?;
                let tarball = std::fs::read(&path).ok()?;
                Some((pkg, tarball))
            })
            .await
            .flatten()
            .ok_or("Unable to read package.json from the npm package")?;
            let pkg: serde_json::Value = serde_json::from_slice(&read.0)
                .map_err(|e| format!("Invalid package.json: {e}"))?;
            let (name, doc) = npm_publish_document(&pkg, &read.1)?;
            Ok(Publish {
                method: Method::PUT,
                path: format!("/{}", enc_path(&name)),
                content_type: "application/json".into(),
                file_name: None,
                subdir: None,
                body: vec![Segment::Bytes(Bytes::from(doc.to_string()))],
            })
        }
        "go" => {
            let version =
                component(form, "version").ok_or("Missing required component field 'Version'")?;
            let path = file.path.to_path_buf();
            let module = blocking(move || go_module(&path))
                .await
                .flatten()
                .ok_or("Unable to read the module path from the go module zip")?;
            Ok(raw(
                Method::PUT,
                format!(
                    "/{}/@v/{}.zip",
                    enc_path(&go_escape(&module)),
                    seg(&go_escape(version))
                ),
                file,
                file_name,
            ))
        }
        other => Err(unsupported(other)),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::nexus::content::upload::AssetPart;
    use std::io::Write as _;

    fn spool(bytes: &[u8], name: Option<&str>) -> Spooled {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(bytes).unwrap();
        Spooled {
            path: f.into_temp_path(),
            len: bytes.len() as u64,
            file_name: name.map(str::to_string),
        }
    }

    fn form(component: &[(&str, &str)], file: Spooled, fields: &[(&str, &str)]) -> Form {
        let mut f = Form::default();
        for (k, v) in component {
            f.component.insert(k.to_string(), v.to_string());
        }
        f.assets.insert(
            String::new(),
            AssetPart {
                file: Some(file),
                fields: fields
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            },
        );
        f
    }

    fn tgz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (p, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, p, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    fn zipped(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (p, data) in entries {
            w.start_file(*p, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    async fn body_of(p: Publish<'_>) -> Vec<u8> {
        #[allow(clippy::disallowed_methods)]
        let b = axum::body::to_bytes(p.into_body(), usize::MAX)
            .await
            .unwrap();
        b.to_vec()
    }

    #[test]
    fn pypi_names_come_from_wheels_and_sdists() {
        assert_eq!(
            pypi_name_from_file("my_pkg-1.0.2-py3-none-any.whl"),
            Some(("my_pkg".into(), "1.0.2".into()))
        );
        assert_eq!(
            pypi_name_from_file("my-pkg-1.0.tar.gz"),
            Some(("my-pkg".into(), "1.0".into()))
        );
        assert_eq!(pypi_name_from_file("nothing.bin"), None);
        assert_eq!(pypi_name_from_file("-1.0.zip"), None);
    }

    #[test]
    fn core_metadata_reads_the_header_block() {
        let t = "Metadata-Version: 2.1\nName: Demo-Pkg\nVersion: 2.0\n\nName: body\n";
        assert_eq!(core_metadata(t), Some(("Demo-Pkg".into(), "2.0".into())));
        assert_eq!(core_metadata("Name: x\n"), None);
    }

    #[test]
    fn go_paths_escape_capitals() {
        assert_eq!(go_escape("github.com/Azure/x"), "github.com/!azure/x");
        assert_eq!(seg("@scope"), "@scope");
        assert_eq!(enc_path("/a b//c/"), "a%20b/c");
    }

    #[test]
    fn npm_document_carries_the_tarball() {
        let pkg = serde_json::json!({"name": "@s/demo", "version": "1.0.0"});
        let (name, doc) = npm_publish_document(&pkg, b"tgz").unwrap();
        assert_eq!(name, "@s/demo");
        assert_eq!(doc["dist-tags"]["latest"], "1.0.0");
        assert_eq!(doc["versions"]["1.0.0"]["_id"], "@s/demo@1.0.0");
        assert_eq!(doc["_attachments"]["demo-1.0.0.tgz"]["data"], "dGd6");
        assert_eq!(doc["_attachments"]["demo-1.0.0.tgz"]["length"], 3);
        assert!(npm_publish_document(&serde_json::json!({"name": "x"}), b"").is_err());
    }

    #[tokio::test]
    async fn npm_publishes_under_the_package_name() {
        let t = tgz(&[(
            "package/package.json",
            br#"{"name":"@s/demo","version":"1.2.3"}"#,
        )]);
        let f = form(&[], spool(&t, Some("demo.tgz")), &[]);
        let p = plan("npm", &f).await.unwrap();
        assert_eq!(p.method, Method::PUT);
        assert_eq!(p.path, "/@s/demo");
        let doc: serde_json::Value = serde_json::from_slice(&body_of(p).await).unwrap();
        assert_eq!(doc["name"], "@s/demo");
        let broken = form(&[], spool(b"not a tarball", None), &[]);
        assert!(plan("npm", &broken).await.is_err());
    }

    #[tokio::test]
    async fn pypi_is_a_twine_form() {
        let t = tgz(&[(
            "demo-0.1/PKG-INFO",
            b"Metadata-Version: 2.1\nName: demo\nVersion: 0.1\n",
        )]);
        let f = form(&[], spool(&t, Some("demo-0.1.tar.gz")), &[]);
        let p = plan("pypi", &f).await.unwrap();
        assert_eq!((p.method.clone(), p.path.as_str()), (Method::POST, "/"));
        let boundary = p
            .content_type
            .split("boundary=")
            .nth(1)
            .unwrap()
            .to_string();
        let len = p.content_length();
        let body = body_of(p).await;
        assert_eq!(body.len() as u64, len);
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\":action\"\r\n\r\nfile_upload\r\n"));
        assert!(text.contains("name=\"name\"\r\n\r\ndemo\r\n"));
        assert!(text.contains("name=\"version\"\r\n\r\n0.1\r\n"));
        assert!(text.contains("filename=\"demo-0.1.tar.gz\""));
        assert!(text.ends_with(&format!("\r\n--{boundary}--\r\n")));

        let w = zipped(&[("demo-0.2.dist-info/METADATA", b"Name: demo\nVersion: 0.2\n")]);
        let f = form(&[], spool(&w, Some("demo-0.2-py3-none-any.whl")), &[]);
        let text =
            String::from_utf8_lossy(&body_of(plan("pypi", &f).await.unwrap()).await).into_owned();
        assert!(text.contains("\r\n\r\n0.2\r\n"));

        let f = form(&[], spool(b"x", Some("x.bin")), &[]);
        assert!(plan("pypi", &f).await.is_err());
    }

    #[tokio::test]
    async fn the_raw_body_formats_forward_the_file() {
        let cases = [
            ("nuget", Method::PUT, "/api/v2/package"),
            ("rubygems", Method::POST, "/api/v1/gems"),
            ("apt", Method::POST, "/upload"),
            ("composer", Method::PUT, "/api/packages"),
        ];
        for (format, method, path) in cases {
            let f = form(&[], spool(b"pkg", Some("a.bin")), &[]);
            let p = plan(format, &f).await.unwrap();
            assert_eq!(
                (p.method.clone(), p.path.as_str()),
                (method, path),
                "{format}"
            );
            assert_eq!(body_of(p).await, b"pkg");
        }
        let f = form(&[("version", "1.0")], spool(b"z", None), &[]);
        assert_eq!(
            plan("composer", &f).await.unwrap().path,
            "/api/packages?version=1.0"
        );
        let f = form(&[], spool(b"d", None), &[]);
        assert_eq!(
            plan("apt", &f).await.unwrap().file_name.as_deref(),
            Some("upload.deb")
        );
    }

    #[tokio::test]
    async fn path_formats_place_the_file() {
        let f = form(
            &[("directory", "/el9/x86_64/")],
            spool(b"r", None),
            &[("filename", "a b.rpm")],
        );
        let p = plan("yum", &f).await.unwrap();
        assert_eq!(p.path, "/el9/x86_64/a%20b.rpm");
        assert_eq!(p.file_name.as_deref(), Some("a b.rpm"));

        let f = form(
            &[],
            spool(b"r", None),
            &[("pathId", "src/contrib/p_1.0.tar.gz")],
        );
        assert_eq!(
            plan("r", &f).await.unwrap().path,
            "/src/contrib/p_1.0.tar.gz"
        );
        let f = form(&[], spool(b"r", None), &[]);
        assert!(plan("r", &f).await.is_err());

        let f = form(
            &[("arch", "noarch"), ("version", "1"), ("build", "0")],
            spool(b"c", Some("c-1-0.tar.bz2")),
            &[],
        );
        let p = plan("conda", &f).await.unwrap();
        assert_eq!(p.subdir.as_deref(), Some("noarch"));
        assert_eq!(p.file_name.as_deref(), Some("c-1-0.tar.bz2"));
        let f = form(&[("arch", "noarch")], spool(b"c", None), &[]);
        assert!(plan("conda", &f).await.is_err());
    }

    #[tokio::test]
    async fn helm_and_go() {
        let f = form(&[], spool(b"chart", Some("demo-1.0.0.tgz")), &[]);
        let p = plan("helm", &f).await.unwrap();
        assert_eq!(p.path, "/api/charts");
        let text = String::from_utf8_lossy(&body_of(p).await).into_owned();
        assert!(text.contains("name=\"chart\"; filename=\"demo-1.0.0.tgz\""));
        assert!(text.contains("\r\n\r\nchart\r\n--"));

        let z = zipped(&[(
            "github.com/Me/mod@v1.0.0/go.mod",
            b"module github.com/Me/mod\n",
        )]);
        let f = form(&[("version", "v1.0.0")], spool(&z, None), &[]);
        assert_eq!(
            plan("go", &f).await.unwrap().path,
            "/github.com/!me/mod/@v/v1.0.0.zip"
        );
    }

    #[tokio::test]
    async fn formats_without_a_native_mount_are_refused() {
        for format in ["alpine", "ansiblegalaxy", "pub", "swift", "terraform"] {
            let f = form(&[], spool(b"x", None), &[]);
            assert_eq!(plan(format, &f).await.unwrap_err(), unsupported(format));
        }
        assert!(plan("npm", &Form::default()).await.is_err());
    }
}
