//! Importers for S3-compatible buckets (Ceph RGW) and Hugging Face repositories.
//!
//! Imports run as background jobs tracked in IndentiaDB (`hubImports`). Source
//! credentials are only kept in memory for the duration of the job and are
//! never written to the job record.
use super::store::{list, load, save, update, valid_part};
use super::{ensure_repo, hf_error, now, repo_key, repo_meta, require_write_meta, valid_repo};
use crate::db::{sha, ApiResult, Db};
use crate::models::storage;
use crate::{json, Code, Extension, Identity, Json, Router, State, Value};
use axum::extract::Path as AxumPath;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures::StreamExt;
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::path::Path as S3Path;
use object_store::{ObjectStore, ObjectStoreExt};
use serde::Deserialize;
use sha1::{Digest as Sha1Digest, Sha1};
use sha2::Sha256;
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;

const IMPORTS: &str = "hubImports";
const FLUSH_INTERVAL: Duration = Duration::from_secs(2);

pub(super) fn router() -> Router<Db> {
    Router::new()
        .route("/api/hub/imports", get(list_jobs))
        .route("/api/hub/imports/s3/preview", post(preview_s3))
        .route("/api/hub/imports/hf/preview", post(preview_hf))
        .route("/api/hub/imports/s3", post(start_s3))
        .route("/api/hub/imports/hf", post(start_hf))
        .route("/api/hub/imports/{id}", get(get_job))
        .route("/api/hub/imports/{id}/cancel", post(cancel_job))
}

// ------------------------------------------------------------- request types

#[derive(Clone, Deserialize)]
pub(super) struct S3Request {
    #[serde(default)]
    pub s3_url: Option<String>,
    pub endpoint: String,
    #[serde(default)]
    pub bucket: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub access_key_id: Option<String>,
    #[serde(default)]
    pub secret_access_key: Option<String>,
    #[serde(default)]
    pub repo_type: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub visibility: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub library: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
}

#[derive(Clone, Deserialize)]
pub(super) struct HfRequest {
    pub url: String,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default, alias = "token")]
    pub hf_token: Option<String>,
    #[serde(default)]
    pub repo_type: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub visibility: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub library: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
}

#[derive(Clone)]
struct S3Target {
    endpoint: String,
    bucket: String,
    prefix: String,
    region: String,
    access_key: String,
    secret_key: String,
}

#[derive(Clone)]
struct S3Object {
    path: String,
    location: S3Path,
    size: u64,
}

#[derive(Clone)]
struct HfSource {
    repo_type: String,
    namespace: String,
    name: String,
    revision: String,
    url: String,
}

#[derive(Clone)]
struct HfFile {
    path: String,
    size: u64,
    lfs_sha: Option<String>,
    git_oid: Option<String>,
}

struct HfListing {
    info: Value,
    files: Vec<HfFile>,
    total_bytes: u64,
    revision: String,
    sha: String,
}

#[derive(Default, Clone)]
struct RepoOpts {
    visibility: Option<String>,
    description: Option<String>,
    license: Option<String>,
    task: Option<String>,
    library: Option<String>,
    tags: Option<Vec<String>>,
}

#[derive(Debug)]
enum ImportError {
    Cancelled,
    Failed(String),
}

type IResult<T> = Result<T, ImportError>;

fn msg<E: std::fmt::Display>(context: &str, e: E) -> ImportError {
    ImportError::Failed(format!("{context}: {e}"))
}

fn code_err(context: &str) -> impl Fn(Code) -> ImportError + '_ {
    move |c| ImportError::Failed(format!("{context} (HTTP {})", c.as_u16()))
}

// ------------------------------------------------------------- S3 helpers

fn parse_endpoint(endpoint: &str) -> ApiResult<String> {
    let raw = endpoint.trim();
    if raw.is_empty() {
        return Err(Code::BAD_REQUEST);
    }
    let url = reqwest::Url::parse(raw).map_err(|_| Code::BAD_REQUEST)?;
    if !(url.scheme() == "http" || url.scheme() == "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.path() == "/" || url.path().is_empty())
    {
        return Err(Code::BAD_REQUEST);
    }
    Ok(raw.trim_end_matches('/').to_string())
}

fn parse_s3_target(req: &S3Request) -> ApiResult<S3Target> {
    let mut bucket = req.bucket.clone().unwrap_or_default().trim().to_string();
    let mut prefix = req.prefix.clone().unwrap_or_default().trim().to_string();
    if let Some(raw) = &req.s3_url {
        let raw = raw.trim();
        if let Some(rest) = raw.strip_prefix("s3://") {
            let (b, p) = rest.split_once('/').unwrap_or((rest, ""));
            if bucket.is_empty() {
                bucket = b.trim().to_string();
            }
            if prefix.is_empty() {
                prefix = p.trim().to_string();
            }
        } else if !raw.is_empty() && raw != "s3://" {
            return Err(Code::BAD_REQUEST);
        }
    }
    if bucket.is_empty() || bucket.contains('/') {
        return Err(Code::BAD_REQUEST);
    }
    prefix = prefix.trim_matches('/').to_string();
    let endpoint = parse_endpoint(&req.endpoint)?;
    let region = req
        .region
        .clone()
        .filter(|r| !r.trim().is_empty())
        .or_else(|| std::env::var("AWS_REGION").ok())
        .or_else(|| std::env::var("AWS_DEFAULT_REGION").ok())
        .unwrap_or_else(|| "us-east-1".into());
    let access_key = req
        .access_key_id
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("AWS_ACCESS_KEY_ID")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .ok_or(Code::BAD_REQUEST)?;
    let secret_key = req
        .secret_access_key
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("AWS_SECRET_ACCESS_KEY")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .ok_or(Code::BAD_REQUEST)?;
    Ok(S3Target {
        endpoint,
        bucket,
        prefix,
        region,
        access_key,
        secret_key,
    })
}

fn s3_client(target: &S3Target) -> ApiResult<AmazonS3> {
    let allow_http = target.endpoint.starts_with("http://");
    AmazonS3Builder::new()
        .with_endpoint(target.endpoint.clone())
        .with_bucket_name(target.bucket.clone())
        .with_access_key_id(target.access_key.clone())
        .with_secret_access_key(target.secret_key.clone())
        .with_region(target.region.clone())
        .with_virtual_hosted_style_request(false)
        .with_allow_http(allow_http)
        .build()
        .map_err(|_| Code::BAD_GATEWAY)
}

async fn list_s3_objects(target: &S3Target) -> ApiResult<Vec<S3Object>> {
    let store = s3_client(target)?;
    let base = if target.prefix.is_empty() {
        String::new()
    } else {
        format!("{}/", target.prefix)
    };
    let prefix_path = if target.prefix.is_empty() {
        None
    } else {
        Some(S3Path::from(target.prefix.as_str()))
    };
    let mut stream = store.list(prefix_path.as_ref());
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        let meta = item.map_err(|_| Code::BAD_GATEWAY)?;
        let key = meta.location.as_ref();
        if key.ends_with('/') {
            continue;
        }
        let rel = key.strip_prefix(&base).unwrap_or(key);
        if rel.is_empty() || !crate::files::valid_path(rel) {
            continue;
        }
        out.push(S3Object {
            path: rel.to_string(),
            location: meta.location,
            size: meta.size,
        });
        if out.len() > 100_000 {
            return Err(Code::PAYLOAD_TOO_LARGE);
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn suggest_repo(prefix: &str) -> (Option<String>, Option<String>, Option<String>) {
    let segments: Vec<&str> = prefix
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let rev_idx = segments.iter().position(|s| {
        s.len() == 40
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    });
    let revision = rev_idx.map(|i| segments[i].to_string());
    let before = match rev_idx {
        Some(i) => &segments[..i],
        None => &segments[..],
    };
    if before.len() >= 2 {
        let ns = before[before.len() - 2];
        let name = before[before.len() - 1];
        if valid_part(ns, 96) && valid_part(name, 200) {
            return (Some(ns.to_string()), Some(name.to_string()), revision);
        }
    }
    (None, None, revision)
}

async fn download_s3_object(
    db: &Db,
    store: &AmazonS3,
    obj: &S3Object,
    lfs: bool,
    progress: &mut Progress,
) -> IResult<Value> {
    let get = store
        .get(&obj.location)
        .await
        .map_err(|e| msg("S3 download failed", e))?;
    let mut stream = get.into_stream();
    let temp = NamedTempFile::new_in(&db.root).map_err(|e| msg("temp file", e))?;
    let mut file = tokio::fs::File::from_std(temp.reopen().map_err(|e| msg("open temp file", e))?);
    let mut sha256 = Sha256::new();
    let mut sha1 = if lfs { None } else { Some(Sha1::new()) };
    if let Some(h) = sha1.as_mut() {
        h.update(format!("blob {}\0", obj.size));
    }
    let mut size = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| msg("S3 stream", e))?;
        size += chunk.len() as u64;
        if size > obj.size {
            return Err(ImportError::Failed(format!(
                "S3 object {} exceeded its listed size",
                obj.path
            )));
        }
        sha256.update(&chunk);
        if let Some(h) = sha1.as_mut() {
            h.update(&chunk);
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| msg("write temp file", e))?;
        progress.add(chunk.len() as u64, &obj.path).await?;
    }
    if size != obj.size {
        return Err(ImportError::Failed(format!(
            "S3 object {} size mismatch: listed {}, downloaded {}",
            obj.path, obj.size, size
        )));
    }
    file.flush().await.map_err(|e| msg("flush temp file", e))?;
    drop(file);
    let sha = hex::encode(sha256.finalize());
    storage::persist(db, temp, &sha)
        .await
        .map_err(code_err("persist object"))?;
    build_entry(
        &obj.path,
        size,
        sha,
        lfs,
        if lfs {
            None
        } else {
            Some(hex::encode(sha1.map(|h| h.finalize()).unwrap_or_default()))
        },
    )
}

fn build_entry(
    path: &str,
    size: u64,
    sha: String,
    lfs: bool,
    git_sha: Option<String>,
) -> IResult<Value> {
    if lfs {
        let pointer =
            format!("version https://git-lfs.github.com/spec/v1\noid sha256:{sha}\nsize {size}\n");
        let mut h = Sha1::new();
        h.update(format!("blob {}\0", pointer.len()));
        h.update(pointer.as_bytes());
        let oid = hex::encode(h.finalize());
        Ok(json!({
            "path": path, "size": size, "sha256": sha, "oid": oid,
            "lfs": {"oid": sha, "size": size, "pointerSize": pointer.len()}
        }))
    } else {
        Ok(json!({
            "path": path, "size": size, "sha256": sha,
            "oid": git_sha.unwrap_or_else(|| path.to_string())
        }))
    }
}

fn is_lfs_path(path: &str, size: u64) -> bool {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".safetensors")
        || lower.ends_with(".gguf")
        || lower.ends_with(".bin")
        || lower.ends_with(".pt")
        || lower.ends_with(".pth")
        || lower.ends_with(".onnx")
        || lower.ends_with(".msgpack")
        || lower.ends_with(".h5")
        || lower.ends_with(".ckpt")
        || lower.ends_with(".parquet")
    {
        return true;
    }
    size >= 10 * 1024 * 1024
}

// ------------------------------------------------------------- HF helpers

fn upstream_base() -> String {
    std::env::var("ARSENAL_HUB_UPSTREAM")
        .or_else(|_| std::env::var("HF_ENDPOINT_UPSTREAM"))
        .ok()
        .filter(|s| {
            s.starts_with("https://")
                || s.starts_with("http://127.0.0.1")
                || s.starts_with("http://localhost")
        })
        .unwrap_or_else(|| "https://huggingface.co".into())
        .trim_end_matches('/')
        .to_string()
}

fn parse_hf_source(
    raw: &str,
    revision_override: Option<&str>,
    repo_type_override: Option<&str>,
) -> ApiResult<HfSource> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(Code::BAD_REQUEST);
    }
    let (mut repo_type, ns, name, mut revision, url) =
        if raw.starts_with("http://") || raw.starts_with("https://") {
            let url = reqwest::Url::parse(raw).map_err(|_| Code::BAD_REQUEST)?;
            let host = url.host_str().unwrap_or("").to_ascii_lowercase();
            if host != "huggingface.co" && host != "www.huggingface.co" && host != "hf.co" {
                return Err(Code::BAD_REQUEST);
            }
            let decoded: Vec<String> = url
                .path()
                .trim_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .map(|s| {
                    urlencoding::decode(s)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| s.to_string())
                })
                .collect();
            let segs: Vec<&str> = decoded.iter().map(String::as_str).collect();
            let (rtype, start) = match segs.first().copied() {
                Some("datasets") => ("dataset", 1usize),
                Some("models") => ("model", 1usize),
                Some("spaces") | Some("inference") | Some("jobs") => return Err(Code::BAD_REQUEST),
                _ => ("model", 0usize),
            };
            if segs.len() < start + 2 {
                return Err(Code::BAD_REQUEST);
            }
            let ns = segs[start].to_string();
            let name = segs[start + 1].trim_end_matches(".git").to_string();
            let mut rev = "main".to_string();
            if segs.len() > start + 3 && matches!(segs[start + 2], "tree" | "blob" | "resolve") {
                rev = segs[start + 3].to_string();
            }
            (rtype.to_string(), ns, name, rev, raw.to_string())
        } else {
            let segs: Vec<&str> = raw.split('/').filter(|s| !s.is_empty()).collect();
            if segs.len() < 2 || segs.len() > 3 {
                return Err(Code::BAD_REQUEST);
            }
            let rev = if segs.len() == 3 {
                segs[2].to_string()
            } else {
                "main".to_string()
            };
            let rtype = repo_type_override.unwrap_or("model").to_string();
            (
                rtype,
                segs[0].to_string(),
                segs[1].trim_end_matches(".git").to_string(),
                rev,
                format!("https://huggingface.co/{}", raw.trim_matches('/')),
            )
        };
    let url_typed = raw.starts_with("http://") || raw.starts_with("https://");
    let explicit_type = url_typed
        && (raw.contains("huggingface.co/datasets/")
            || raw.contains("huggingface.co/models/")
            || raw.contains("hf.co/datasets/")
            || raw.contains("hf.co/models/"));
    if !explicit_type {
        if let Some(rt) = repo_type_override {
            if matches!(rt, "model" | "dataset") {
                repo_type = rt.to_string();
            }
        }
    }
    if !valid_part(&ns, 96) || !valid_part(&name, 200) {
        return Err(Code::BAD_REQUEST);
    }
    if let Some(rev) = revision_override.filter(|r| !r.trim().is_empty()) {
        revision = rev.trim().to_string();
    }
    if revision.is_empty() || revision.len() > 255 {
        return Err(Code::BAD_REQUEST);
    }
    Ok(HfSource {
        repo_type,
        namespace: ns,
        name,
        revision,
        url,
    })
}

fn hf_client() -> ApiResult<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::limited(10))
        .connect_timeout(Duration::from_secs(20))
        .user_agent("arsenal-hub-import/1.0")
        .build()
        .map_err(|_| Code::SERVICE_UNAVAILABLE)
}

fn hf_json_request(
    client: &reqwest::Client,
    url: reqwest::Url,
    token: Option<&str>,
) -> reqwest::RequestBuilder {
    let req = client.get(url).header("Accept", "application/json");
    match token {
        Some(t) => req.bearer_auth(t),
        None => req,
    }
}

fn hf_resolve_url(base: &str, src: &HfSource, path: &str) -> ApiResult<reqwest::Url> {
    let mut url = reqwest::Url::parse(&format!("{base}/")).map_err(|_| Code::BAD_GATEWAY)?;
    {
        let mut segs = url.path_segments_mut().map_err(|_| Code::BAD_GATEWAY)?;
        segs.pop_if_empty();
        if src.repo_type == "dataset" {
            segs.push("datasets");
        }
        segs.push(&src.namespace);
        segs.push(&src.name);
        segs.push("resolve");
        segs.push(&src.revision);
        for part in path.split('/') {
            segs.push(part);
        }
    }
    Ok(url)
}

async fn fetch_hf_listing(
    client: &reqwest::Client,
    base: &str,
    src: &HfSource,
    token: Option<&str>,
) -> IResult<HfListing> {
    let mut info_url =
        reqwest::Url::parse(&format!("{base}/api/")).map_err(|e| msg("invalid upstream", e))?;
    {
        let mut segs = info_url
            .path_segments_mut()
            .map_err(|_| ImportError::Failed("upstream URL".into()))?;
        segs.pop_if_empty();
        segs.push(if src.repo_type == "dataset" {
            "datasets"
        } else {
            "models"
        });
        segs.push(&src.namespace);
        segs.push(&src.name);
    }
    let resp = hf_json_request(client, info_url, token)
        .send()
        .await
        .map_err(|e| msg("upstream info request", e))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v["error"].as_str().map(String::from))
            .unwrap_or_else(|| body.chars().take(200).collect());
        return Err(ImportError::Failed(format!(
            "upstream info HTTP {}: {}",
            status.as_u16(),
            detail
        )));
    }
    let info: Value = resp
        .json()
        .await
        .map_err(|e| msg("upstream info JSON", e))?;
    let sha = info["sha"].as_str().unwrap_or("").to_string();
    let revision = if src.revision == "main" && !sha.is_empty() {
        "main".to_string()
    } else {
        src.revision.clone()
    };
    // Re-fetch info at the resolved commit when the requested revision was main.
    let info_sha = if sha.is_empty() {
        Value::Null
    } else {
        json!(sha)
    };
    let mut files = Vec::new();
    let mut next: Option<reqwest::Url> = Some({
        let mut url =
            reqwest::Url::parse(&format!("{base}/api/")).map_err(|e| msg("invalid upstream", e))?;
        {
            let mut segs = url
                .path_segments_mut()
                .map_err(|_| ImportError::Failed("upstream URL".into()))?;
            segs.pop_if_empty();
            segs.push(if src.repo_type == "dataset" {
                "datasets"
            } else {
                "models"
            });
            segs.push(&src.namespace);
            segs.push(&src.name);
            segs.push("tree");
            segs.push(&revision);
        }
        url.query_pairs_mut()
            .append_pair("recursive", "true")
            .append_pair("expand", "false");
        url
    });
    let mut pages = 0usize;
    while let Some(url) = next.take() {
        pages += 1;
        if pages > 200 {
            return Err(ImportError::Failed(
                "upstream tree pagination exceeded 200 pages".into(),
            ));
        }
        let resp = hf_json_request(client, url, token)
            .send()
            .await
            .map_err(|e| msg("upstream tree request", e))?;
        if !resp.status().is_success() {
            return Err(ImportError::Failed(format!(
                "upstream tree HTTP {}",
                resp.status().as_u16()
            )));
        }
        let link = resp
            .headers()
            .get("link")
            .and_then(|v| v.to_str().ok())
            .and_then(parse_next_link);
        let page: Value = resp
            .json()
            .await
            .map_err(|e| msg("upstream tree JSON", e))?;
        let Some(arr) = page.as_array() else {
            return Err(ImportError::Failed("upstream tree was not an array".into()));
        };
        for item in arr {
            if item["type"] != "file" {
                continue;
            }
            let Some(path) = item["path"].as_str() else {
                continue;
            };
            if !crate::files::valid_path(path) {
                continue;
            }
            let lfs = item.get("lfs").filter(|v| v.is_object());
            let size = lfs
                .and_then(|l| l["size"].as_u64())
                .or_else(|| item["size"].as_u64())
                .unwrap_or(0);
            let lfs_sha = lfs
                .and_then(|l| l["oid"].as_str())
                .filter(|s| super::store::valid_part(s, 64) && s.len() == 64)
                .map(String::from);
            let git_oid = item["oid"]
                .as_str()
                .filter(|s| s.len() == 40)
                .map(String::from);
            files.push(HfFile {
                path: path.to_string(),
                size,
                lfs_sha,
                git_oid,
            });
        }
        next = link.and_then(|u| reqwest::Url::parse(&u).ok());
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let total_bytes = files.iter().map(|f| f.size).sum();
    Ok(HfListing {
        info,
        files,
        total_bytes,
        revision: info_sha
            .as_str()
            .map(|_| src.revision.clone())
            .unwrap_or_else(|| revision.clone()),
        sha,
    })
}

fn parse_next_link(header: &str) -> Option<String> {
    for part in header.split(',') {
        let trimmed = part.trim();
        if trimmed.contains("rel=\"next\"") || trimmed.contains("rel=next") {
            let start = trimmed.find('<')? + 1;
            let end = trimmed[start..].find('>')? + start;
            return Some(trimmed[start..end].to_string());
        }
    }
    None
}

async fn download_hf_file(
    db: &Db,
    client: &reqwest::Client,
    base: &str,
    src: &HfSource,
    token: Option<&str>,
    entry: &HfFile,
    progress: &mut Progress,
) -> IResult<Value> {
    let url = hf_resolve_url(base, src, &entry.path).map_err(code_err("resolve URL"))?;
    let req = client.get(url).header("Accept", "*/*");
    let req = match token {
        Some(t) => req.bearer_auth(t),
        None => req,
    };
    let resp = req
        .send()
        .await
        .map_err(|e| msg(&format!("download {}: request", entry.path), e))?;
    if !resp.status().is_success() {
        return Err(ImportError::Failed(format!(
            "download {}: upstream HTTP {}",
            entry.path,
            resp.status().as_u16()
        )));
    }
    let lfs = entry.lfs_sha.is_some() || is_lfs_path(&entry.path, entry.size);
    let mut stream = resp.bytes_stream();
    let temp = NamedTempFile::new_in(&db.root).map_err(|e| msg("temp file", e))?;
    let mut file = tokio::fs::File::from_std(temp.reopen().map_err(|e| msg("open temp file", e))?);
    let mut sha256 = Sha256::new();
    let mut sha1 = if lfs { None } else { Some(Sha1::new()) };
    if let Some(h) = sha1.as_mut() {
        h.update(format!("blob {}\0", entry.size));
    }
    let mut size = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| msg(&format!("download {}: stream", entry.path), e))?;
        size += chunk.len() as u64;
        if size > entry.size.max(1) && entry.size > 0 {
            return Err(ImportError::Failed(format!(
                "download {} exceeded listed size",
                entry.path
            )));
        }
        sha256.update(&chunk);
        if let Some(h) = sha1.as_mut() {
            h.update(&chunk);
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| msg(&format!("download {}: write", entry.path), e))?;
        progress.add(chunk.len() as u64, &entry.path).await?;
    }
    if entry.size > 0 && size != entry.size {
        return Err(ImportError::Failed(format!(
            "download {} size mismatch: listed {}, downloaded {}",
            entry.path, entry.size, size
        )));
    }
    file.flush().await.map_err(|e| msg("flush temp file", e))?;
    drop(file);
    let sha = hex::encode(sha256.finalize());
    let git_sha = hex::encode(sha1.map(|h| h.finalize()).unwrap_or_default());
    if let Some(expected) = &entry.lfs_sha {
        if expected != &sha {
            return Err(ImportError::Failed(format!(
                "download {}: SHA-256 does not match Hugging Face LFS oid",
                entry.path
            )));
        }
    } else if let Some(expected) = &entry.git_oid {
        if expected != &git_sha {
            return Err(ImportError::Failed(format!(
                "download {}: git blob oid does not match Hugging Face oid",
                entry.path
            )));
        }
    }
    storage::persist(db, temp, &sha)
        .await
        .map_err(code_err("persist object"))?;
    build_entry(&entry.path, size, sha, lfs, Some(git_sha))
}

// ------------------------------------------------------------- job plumbing

fn repo_opts(req: &S3Request) -> RepoOpts {
    RepoOpts {
        visibility: req.visibility.clone(),
        description: req.description.clone(),
        license: req.license.clone(),
        task: req.task.clone(),
        library: req.library.clone(),
        tags: req.tags.clone(),
    }
}
fn hf_repo_opts(req: &HfRequest) -> RepoOpts {
    RepoOpts {
        visibility: req.visibility.clone(),
        description: req.description.clone(),
        license: req.license.clone(),
        task: req.task.clone(),
        library: req.library.clone(),
        tags: req.tags.clone(),
    }
}

async fn prepare_repo(
    db: &Db,
    user: &Identity,
    rtype: &str,
    ns: &str,
    name: &str,
    opts: &RepoOpts,
) -> ApiResult<Value> {
    if !valid_repo(rtype, ns, name) {
        return Err(Code::BAD_REQUEST);
    }
    if repo_meta(db, rtype, ns, name).await?.is_some() {
        let meta = require_write_meta(db, user, rtype, ns, name).await?;
        let mut updated = meta.clone();
        apply_repo_opts(&mut updated, opts)?;
        updated["updated"] = json!(now());
        update(db, super::REPOS, &repo_key(rtype, ns, name), |_| {
            Ok(updated.clone())
        })
        .await?;
        return Ok(updated);
    }
    let mut meta = ensure_repo(db, user, rtype, ns, name).await?;
    apply_repo_opts(&mut meta, opts)?;
    meta["updated"] = json!(now());
    save(db, super::REPOS, &repo_key(rtype, ns, name), &meta).await?;
    Ok(meta)
}

fn apply_repo_opts(meta: &mut Value, opts: &RepoOpts) -> ApiResult<()> {
    if let Some(v) = &opts.visibility {
        if !matches!(v.as_str(), "public" | "internal" | "private") {
            return Err(Code::BAD_REQUEST);
        }
        meta["visibility"] = json!(v);
    }
    if let Some(v) = &opts.description {
        meta["description"] = json!(v);
    }
    if let Some(v) = &opts.license {
        if !v.is_empty() {
            meta["license"] = json!(v);
        }
    }
    if let Some(v) = &opts.task {
        if !v.is_empty() {
            meta["task"] = json!(v);
        }
    }
    if let Some(v) = &opts.library {
        if !v.is_empty() {
            meta["library"] = json!(v);
        }
    }
    if let Some(v) = &opts.tags {
        meta["tags"] = json!(v);
    }
    Ok(())
}

async fn ensure_no_active_import(db: &Db, repo: &str) -> ApiResult<()> {
    for (_, job) in list(db, IMPORTS).await? {
        if job["repository"] == repo && matches!(job["state"].as_str(), Some("queued" | "running"))
        {
            return Err(Code::CONFLICT);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn create_job(
    db: &Db,
    user: &Identity,
    kind: &str,
    source: Value,
    url: String,
    rtype: &str,
    ns: &str,
    name: &str,
    revision: Option<&str>,
) -> ApiResult<Value> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let job = json!({
        "repository": format!("{rtype}/{ns}/{name}"),
        "path": id,
        "sha256": sha(&id),
        "id": id,
        "kind": kind,
        "source": source,
        "url": url,
        "repo_type": rtype,
        "namespace": ns,
        "name": name,
        "revision": revision,
        "state": "queued",
        "phase": "queued",
        "total_files": 0,
        "completed_files": 0,
        "bytes_total": 0,
        "bytes_done": 0,
        "current_path": Value::Null,
        "error": Value::Null,
        "result": Value::Null,
        "actor": user.name,
        "created": now(),
        "updated": now(),
        "started": Value::Null,
        "finished": Value::Null,
    });
    save(db, IMPORTS, &id, &job).await?;
    Ok(job)
}

async fn patch_job<F>(db: &Db, id: &str, f: F) -> ApiResult<Value>
where
    F: FnOnce(&mut Value),
{
    update(db, IMPORTS, id, |old| {
        let mut job = old.ok_or(Code::NOT_FOUND)?;
        f(&mut job);
        job["updated"] = json!(now());
        Ok(job)
    })
    .await
}

async fn is_cancelled(db: &Db, id: &str) -> bool {
    matches!(
        load(db, IMPORTS, id).await,
        Ok(Some((_, job))) if job["state"] == "cancelled"
    )
}

struct Progress {
    db: Db,
    id: String,
    bytes_done: u64,
    completed_files: u64,
    last_flush: Instant,
    current_path: String,
}

impl Progress {
    fn new(db: &Db, id: &str) -> Self {
        Self {
            db: db.clone(),
            id: id.to_string(),
            bytes_done: 0,
            completed_files: 0,
            last_flush: Instant::now(),
            current_path: String::new(),
        }
    }
    async fn add(&mut self, n: u64, path: &str) -> IResult<()> {
        self.bytes_done += n;
        if self.current_path != path {
            self.current_path = path.to_string();
        }
        if self.last_flush.elapsed() >= FLUSH_INTERVAL {
            if is_cancelled(&self.db, &self.id).await {
                return Err(ImportError::Cancelled);
            }
            self.flush().await?;
        }
        Ok(())
    }
    async fn set_total(&mut self, files: u64, bytes: u64) -> IResult<()> {
        let (db, id, files, bytes) = (self.db.clone(), self.id.clone(), files, bytes);
        patch_job(&db, &id, move |job| {
            job["total_files"] = json!(files);
            job["bytes_total"] = json!(bytes);
        })
        .await
        .map_err(code_err("update job"))?;
        Ok(())
    }
    async fn set_path(&mut self, path: &str) -> IResult<()> {
        self.current_path = path.to_string();
        let (db, id, path) = (self.db.clone(), self.id.clone(), path.to_string());
        patch_job(&db, &id, move |job| {
            job["current_path"] = json!(path);
        })
        .await
        .map_err(code_err("update job"))?;
        Ok(())
    }
    async fn flush(&mut self) -> IResult<()> {
        let (db, id, bytes, completed, path) = (
            self.db.clone(),
            self.id.clone(),
            self.bytes_done,
            self.completed_files,
            self.current_path.clone(),
        );
        patch_job(&db, &id, move |job| {
            if job["state"] != "cancelled" {
                job["bytes_done"] = json!(bytes);
                job["completed_files"] = json!(completed);
                job["current_path"] = json!(path);
            }
        })
        .await
        .map_err(code_err("update job"))?;
        self.last_flush = Instant::now();
        if is_cancelled(&self.db, &self.id).await {
            return Err(ImportError::Cancelled);
        }
        Ok(())
    }
    async fn file_done(&mut self, size: u64) -> IResult<()> {
        self.completed_files += 1;
        let _ = size;
        self.flush().await
    }
}

async fn finalize_job(
    db: &Db,
    user: &Identity,
    rtype: &str,
    ns: &str,
    name: &str,
    entries: Vec<Value>,
    source: &str,
) -> IResult<Value> {
    let message = format!("Import from {source}");
    if rtype == "dataset" {
        let commit = super::datasets::sync_snapshot_files(db, ns, name, "main", entries.clone())
            .await
            .map_err(code_err("save dataset snapshot"))?;
        let _ =
            super::git::sync_snapshot_to_git(db, "dataset", ns, name, "main", &entries, &message)
                .await;
        Ok(json!({
            "commit": commit,
            "repo_url": format!("/datasets/{ns}/{name}"),
            "files": entries.len(),
        }))
    } else {
        let commit =
            super::index::sync_snapshot_files(db, ns, name, Some(user), entries.clone(), &message)
                .await
                .map_err(code_err("save model snapshot"))?;
        let _ = super::git::sync_snapshot_to_git(db, "model", ns, name, "main", &entries, &message)
            .await;
        Ok(json!({
            "commit": commit,
            "repo_url": format!("/models/{ns}/{name}"),
            "files": entries.len(),
        }))
    }
}

async fn run_job(db: Db, id: String, spec: JobSpec, user: Identity) {
    let _ = patch_job(&db, &id, |job| {
        if job["state"] != "cancelled" {
            job["state"] = json!("running");
            job["phase"] = json!("starting");
            job["started"] = json!(now());
        }
    })
    .await;
    if is_cancelled(&db, &id).await {
        return;
    }
    let result = match spec {
        JobSpec::S3 {
            target,
            rtype,
            ns,
            name,
        } => run_s3(&db, &id, &user, &target, &rtype, &ns, &name).await,
        JobSpec::Hf {
            base,
            source,
            token,
            rtype,
            ns,
            name,
        } => {
            run_hf(
                &db,
                &id,
                &user,
                &base,
                &source,
                token.as_deref(),
                &rtype,
                &ns,
                &name,
            )
            .await
        }
    };
    match result {
        Ok(finish) => {
            let _ = patch_job(&db, &id, |job| {
                if job["state"] != "cancelled" {
                    job["state"] = json!("completed");
                    job["phase"] = json!("completed");
                    job["result"] = finish.clone();
                    job["error"] = Value::Null;
                    job["current_path"] = Value::Null;
                    job["finished"] = json!(now());
                }
            })
            .await;
        }
        Err(ImportError::Cancelled) => {
            let _ = patch_job(&db, &id, |job| {
                job["state"] = json!("cancelled");
                job["phase"] = json!("cancelled");
                job["finished"] = json!(now());
            })
            .await;
        }
        Err(ImportError::Failed(message)) => {
            let _ = patch_job(&db, &id, |job| {
                if job["state"] != "cancelled" {
                    job["state"] = json!("failed");
                    job["phase"] = json!("failed");
                    job["error"] = json!(message);
                    job["finished"] = json!(now());
                }
            })
            .await;
        }
    }
}

enum JobSpec {
    S3 {
        target: S3Target,
        rtype: String,
        ns: String,
        name: String,
    },
    Hf {
        base: String,
        source: HfSource,
        token: Option<String>,
        rtype: String,
        ns: String,
        name: String,
    },
}

// ------------------------------------------------------------- S3 execution

async fn run_s3(
    db: &Db,
    id: &str,
    user: &Identity,
    target: &S3Target,
    rtype: &str,
    ns: &str,
    name: &str,
) -> IResult<Value> {
    let store = s3_client(target).map_err(code_err("connect to S3"))?;
    let _ = patch_job(db, id, |job| job["phase"] = json!("listing")).await;
    let objects = list_s3_objects(target)
        .await
        .map_err(code_err("list S3 bucket"))?;
    if objects.is_empty() {
        return Err(ImportError::Failed(
            "No objects found in the S3 prefix".into(),
        ));
    }
    let total_bytes: u64 = objects.iter().map(|o| o.size).sum();
    let mut progress = Progress::new(db, id);
    progress
        .set_total(objects.len() as u64, total_bytes)
        .await?;
    let mut entries = Vec::with_capacity(objects.len());
    for obj in &objects {
        if is_cancelled(db, id).await {
            return Err(ImportError::Cancelled);
        }
        progress.set_path(&obj.path).await?;
        let lfs = is_lfs_path(&obj.path, obj.size);
        let entry = download_s3_object(db, &store, obj, lfs, &mut progress).await?;
        if lfs {
            if let Some(sha) = entry["lfs"]["oid"].as_str() {
                let _ = super::record_lfs_uploader(db, sha, user).await;
            }
        }
        entries.push(entry);
        progress.file_done(obj.size).await?;
    }
    let _ = patch_job(db, id, |job| job["phase"] = json!("committing")).await;
    finalize_job(
        db,
        user,
        rtype,
        ns,
        name,
        entries,
        &format!("S3 s3://{}/{}", target.bucket, target.prefix),
    )
    .await
}

// ------------------------------------------------------------ HF execution

#[allow(clippy::too_many_arguments)]
async fn run_hf(
    db: &Db,
    id: &str,
    user: &Identity,
    base: &str,
    source: &HfSource,
    token: Option<&str>,
    rtype: &str,
    ns: &str,
    name: &str,
) -> IResult<Value> {
    let client = hf_client().map_err(code_err("create HTTP client"))?;
    let _ = patch_job(db, id, |job| job["phase"] = json!("listing")).await;
    let listing = fetch_hf_listing(&client, base, source, token).await?;
    if listing.files.is_empty() {
        return Err(ImportError::Failed(
            "Hugging Face repository has no files".into(),
        ));
    }
    let mut progress = Progress::new(db, id);
    progress
        .set_total(listing.files.len() as u64, listing.total_bytes)
        .await?;
    let _ = patch_job(db, id, |job| {
        job["revision"] = json!(listing.revision);
        job["source_sha"] = json!(listing.sha);
        job["source"]["repo_id"] = json!(format!("{}/{}", source.namespace, source.name));
    })
    .await;
    let mut entries = Vec::with_capacity(listing.files.len());
    for file in &listing.files {
        if is_cancelled(db, id).await {
            return Err(ImportError::Cancelled);
        }
        progress.set_path(&file.path).await?;
        let entry = download_hf_file(db, &client, base, source, token, file, &mut progress).await?;
        if let Some(sha) = entry["lfs"]["oid"].as_str() {
            let _ = super::record_lfs_uploader(db, sha, user).await;
        }
        entries.push(entry);
        progress.file_done(file.size).await?;
    }
    let _ = patch_job(db, id, |job| job["phase"] = json!("committing")).await;
    finalize_job(
        db,
        user,
        rtype,
        ns,
        name,
        entries,
        &format!("Hugging Face {}/{}", source.namespace, source.name),
    )
    .await
}

// ------------------------------------------------------------- API handlers

async fn list_jobs(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
) -> ApiResult<Json<Value>> {
    let mut items = Vec::new();
    for (_, job) in list(&db, IMPORTS).await? {
        if user.admin || job["actor"] == user.name {
            items.push(job);
        }
    }
    items.sort_by(|a, b| {
        b["created"]
            .as_str()
            .unwrap_or("")
            .cmp(a["created"].as_str().unwrap_or(""))
    });
    Ok(Json(json!({"items": items, "next_cursor": null})))
}

async fn get_job(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    if !super::store::valid_part(&id, 80) {
        return Err(Code::NOT_FOUND);
    }
    let (_, job) = load(&db, IMPORTS, &id).await?.ok_or(Code::NOT_FOUND)?;
    if !user.admin && job["actor"] != user.name {
        return Err(Code::FORBIDDEN);
    }
    Ok(Json(job))
}

async fn cancel_job(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    if !super::store::valid_part(&id, 80) {
        return Err(Code::NOT_FOUND);
    }
    let (_, job) = load(&db, IMPORTS, &id).await?.ok_or(Code::NOT_FOUND)?;
    if !user.admin && job["actor"] != user.name {
        return Err(Code::FORBIDDEN);
    }
    if !matches!(job["state"].as_str(), Some("queued" | "running")) {
        return Err(Code::CONFLICT);
    }
    let updated = patch_job(&db, &id, |j| {
        if matches!(j["state"].as_str(), Some("queued" | "running")) {
            j["state"] = json!("cancelled");
            j["phase"] = json!("cancelling");
        }
    })
    .await?;
    Ok(Json(updated))
}

async fn preview_s3(Json(req): Json<S3Request>) -> Response {
    match preview_s3_inner(req).await {
        Ok(v) => Json(v).into_response(),
        Err((code, message)) => hf_error(code, "ImportPreviewFailed", message),
    }
}

async fn preview_s3_inner(req: S3Request) -> Result<Value, (Code, String)> {
    let target = parse_s3_target(&req)
        .map_err(|c| (c, "Invalid S3 request or missing credentials".into()))?;
    let objects = list_s3_objects(&target)
        .await
        .map_err(|c| (c, "Could not list S3 bucket or prefix".into()))?;
    let total_bytes: u64 = objects.iter().map(|o| o.size).sum();
    let files: Vec<Value> = objects
        .iter()
        .take(200)
        .map(|o| json!({"path": o.path, "size": o.size, "lfs": is_lfs_path(&o.path, o.size)}))
        .collect();
    let (ns, name, revision) = suggest_repo(&target.prefix);
    Ok(json!({
        "kind": "s3",
        "s3_url": format!("s3://{}/{}", target.bucket, target.prefix),
        "endpoint": target.endpoint,
        "bucket": target.bucket,
        "prefix": target.prefix,
        "region": target.region,
        "total_files": objects.len(),
        "total_bytes": total_bytes,
        "files": files,
        "truncated": objects.len() > files.len(),
        "suggestions": {"namespace": ns, "name": name, "revision": revision},
    }))
}

async fn preview_hf(Json(req): Json<HfRequest>) -> Response {
    match preview_hf_inner(req).await {
        Ok(v) => Json(v).into_response(),
        Err((code, message)) => hf_error(code, "ImportPreviewFailed", message),
    }
}

async fn preview_hf_inner(req: HfRequest) -> Result<Value, (Code, String)> {
    let source = parse_hf_source(&req.url, req.revision.as_deref(), req.repo_type.as_deref())
        .map_err(|c| (c, "Not a supported Hugging Face repository URL".into()))?;
    let token = req
        .hf_token
        .clone()
        .filter(|t| !t.is_empty())
        .or_else(|| std::env::var("HF_TOKEN").ok().filter(|t| !t.is_empty()));
    let client = hf_client().map_err(|c| (c, "HTTP client unavailable".into()))?;
    let base = upstream_base();
    let listing = fetch_hf_listing(&client, &base, &source, token.as_deref())
        .await
        .map_err(|e| match e {
            ImportError::Cancelled => (Code::SERVICE_UNAVAILABLE, "import cancelled".into()),
            ImportError::Failed(m) => (Code::BAD_GATEWAY, m),
        })?;
    let info = &listing.info;
    let files: Vec<Value> = listing
        .files
        .iter()
        .take(200)
        .map(|f| json!({"path": f.path, "size": f.size, "lfs": f.lfs_sha.is_some()}))
        .collect();
    Ok(json!({
        "kind": "huggingface",
        "repo_type": source.repo_type,
        "repo_id": format!("{}/{}", source.namespace, source.name),
        "namespace": source.namespace,
        "name": source.name,
        "revision": listing.revision,
        "sha": listing.sha,
        "description": info["description"].as_str().or_else(|| info["cardData"]["description"].as_str()).unwrap_or(""),
        "license": info["cardData"]["license"],
        "task": info["pipeline_tag"],
        "library": info["library_name"],
        "tags": info["tags"],
        "private": info["private"].as_bool().unwrap_or(false),
        "gated": info["gated"],
        "total_files": listing.files.len(),
        "total_bytes": listing.total_bytes,
        "files": files,
        "truncated": listing.files.len() > files.len(),
        "source_url": source.url,
        "suggestions": {"namespace": source.namespace, "name": source.name, "revision": listing.revision},
    }))
}

async fn start_s3(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Json(req): Json<S3Request>,
) -> ApiResult<(Code, Json<Value>)> {
    let target = parse_s3_target(&req)?;
    let rtype = match req.repo_type.as_deref().unwrap_or("model") {
        "model" | "" => "model",
        "dataset" => "dataset",
        _ => return Err(Code::BAD_REQUEST),
    };
    let (sug_ns, sug_name, _) = suggest_repo(&target.prefix);
    let ns = req.namespace.clone().or(sug_ns).ok_or(Code::BAD_REQUEST)?;
    let name = req.name.clone().or(sug_name).ok_or(Code::BAD_REQUEST)?;
    if !valid_repo(rtype, &ns, &name) {
        return Err(Code::BAD_REQUEST);
    }
    let opts = repo_opts(&req);
    let _ = prepare_repo(&db, &user, rtype, &ns, &name, &opts).await?;
    ensure_no_active_import(&db, &format!("{rtype}/{ns}/{name}")).await?;
    let source = json!({
        "endpoint": target.endpoint,
        "bucket": target.bucket,
        "prefix": target.prefix,
        "s3_url": format!("s3://{}/{}", target.bucket, target.prefix),
    });
    let job = create_job(
        &db,
        &user,
        "s3",
        source,
        format!("s3://{}/{}", target.bucket, target.prefix),
        rtype,
        &ns,
        &name,
        suggest_repo(&target.prefix).2.as_deref(),
    )
    .await?;
    let id = job["id"].as_str().unwrap_or_default().to_string();
    let db2 = db.clone();
    let user2 = user.clone();
    let spec = JobSpec::S3 {
        target,
        rtype: rtype.to_string(),
        ns: ns.clone(),
        name: name.clone(),
    };
    tokio::spawn(async move { run_job(db2, id, spec, user2).await });
    Ok((Code::ACCEPTED, Json(job)))
}

async fn start_hf(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Json(req): Json<HfRequest>,
) -> ApiResult<(Code, Json<Value>)> {
    let source = parse_hf_source(&req.url, req.revision.as_deref(), req.repo_type.as_deref())?;
    let rtype = source.repo_type.clone();
    let ns = req
        .namespace
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| source.namespace.clone());
    let name = req
        .name
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| source.name.clone());
    if !valid_repo(&rtype, &ns, &name) {
        return Err(Code::BAD_REQUEST);
    }
    let opts = hf_repo_opts(&req);
    let _ = prepare_repo(&db, &user, &rtype, &ns, &name, &opts).await?;
    ensure_no_active_import(&db, &format!("{rtype}/{ns}/{name}")).await?;
    let token = req
        .hf_token
        .clone()
        .filter(|t| !t.is_empty())
        .or_else(|| std::env::var("HF_TOKEN").ok().filter(|t| !t.is_empty()));
    let base = upstream_base();
    let source_summary = json!({
        "upstream": base,
        "repo_id": format!("{}/{}", source.namespace, source.name),
        "revision": source.revision,
        "url": source.url,
    });
    let job = create_job(
        &db,
        &user,
        "huggingface",
        source_summary,
        source.url.clone(),
        &rtype,
        &ns,
        &name,
        Some(&source.revision),
    )
    .await?;
    let id = job["id"].as_str().unwrap_or_default().to_string();
    let db2 = db.clone();
    let user2 = user.clone();
    let spec = JobSpec::Hf {
        base,
        source,
        token,
        rtype,
        ns,
        name,
    };
    tokio::spawn(async move { run_job(db2, id, spec, user2).await });
    Ok((Code::ACCEPTED, Json(job)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s3_req() -> S3Request {
        S3Request {
            s3_url: Some("s3://bucket/ns/model/0123456789abcdef0123456789abcdef01234567/".into()),
            endpoint: "http://10.10.0.7:7480".into(),
            bucket: None,
            prefix: None,
            region: None,
            access_key_id: Some("ak".into()),
            secret_access_key: Some("sk".into()),
            repo_type: None,
            namespace: None,
            name: None,
            visibility: None,
            description: None,
            license: None,
            task: None,
            library: None,
            tags: None,
        }
    }

    #[test]
    fn parses_s3_url_and_suggests_repo() {
        let target = parse_s3_target(&s3_req()).unwrap();
        assert_eq!(target.bucket, "bucket");
        assert_eq!(
            target.prefix,
            "ns/model/0123456789abcdef0123456789abcdef01234567"
        );
        let (ns, name, rev) = suggest_repo(&target.prefix);
        assert_eq!(ns.as_deref(), Some("ns"));
        assert_eq!(name.as_deref(), Some("model"));
        assert_eq!(
            rev.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert!(parse_endpoint("http://10.10.0.7:7480/").is_ok());
        assert!(parse_endpoint("http://user:pass@10.10.0.7:7480").is_err());
        assert!(parse_endpoint("ftp://10.10.0.7:7480").is_err());
    }

    #[test]
    fn parses_hf_urls_and_bare_ids() {
        let src = parse_hf_source(
            "https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214",
            None,
            None,
        )
        .unwrap();
        assert_eq!(src.repo_type, "model");
        assert_eq!(src.namespace, "deepseek-ai");
        assert_eq!(src.name, "DeepSeek-V4.1-Flash-1214");
        assert_eq!(src.revision, "main");
        let pr = parse_hf_source(
            "https://huggingface.co/datasets/acme/qa/tree/refs%2Fpr%2F1",
            None,
            None,
        )
        .unwrap();
        assert_eq!(pr.repo_type, "dataset");
        assert_eq!(pr.revision, "refs/pr/1");
        let ds = parse_hf_source(
            "https://huggingface.co/datasets/acme/qa",
            Some("v2"),
            Some("model"),
        )
        .unwrap();
        assert_eq!(ds.repo_type, "dataset");
        assert_eq!(ds.revision, "v2");
        let bare = parse_hf_source("acme/qa", None, Some("dataset")).unwrap();
        assert_eq!(bare.repo_type, "dataset");
        assert!(parse_hf_source("https://huggingface.co/spaces/acme/qa", None, None).is_err());
        assert!(parse_hf_source("https://example.com/acme/qa", None, None).is_err());
    }

    #[test]
    fn classifies_large_and_weight_files_as_lfs() {
        assert!(is_lfs_path("model.safetensors", 1));
        assert!(is_lfs_path("model-Q4_K_M.gguf", 1));
        assert!(is_lfs_path("readme.md", 20 * 1024 * 1024));
        assert!(!is_lfs_path("config.json", 512));
    }

    #[test]
    fn build_entry_uses_lfs_pointer_oid_when_lfs() {
        let entry = build_entry("model.safetensors", 3, "a".repeat(64), true, None).unwrap();
        assert_eq!(entry["lfs"]["oid"], "a".repeat(64));
        assert_eq!(entry["oid"].as_str().unwrap().len(), 40);
        let regular = build_entry(
            "config.json",
            2,
            "b".repeat(64),
            false,
            Some("c".repeat(40)),
        )
        .unwrap();
        assert!(regular.get("lfs").is_none());
        assert_eq!(regular["oid"], "c".repeat(40));
    }

    #[test]
    fn parses_link_header_next() {
        let h = r#"<https://huggingface.co/api/models/a/b/tree/main?cursor=abc>; rel="next""#;
        assert_eq!(
            parse_next_link(h).as_deref(),
            Some("https://huggingface.co/api/models/a/b/tree/main?cursor=abc")
        );
        assert!(parse_next_link("<https://x>; rel=\"prev\"").is_none());
    }
}
