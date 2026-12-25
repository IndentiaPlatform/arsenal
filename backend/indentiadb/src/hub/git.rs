//! Git smart HTTP and git-lfs for model and dataset repositories. Git itself
//! speaks the smart protocol on a bare repository; IndentiaDB keeps access
//! control and LFS objects live in the shared blob store.
use super::store::{list, load, save};
use super::{can_read, hf_error, now, optional_auth, repo_meta};
use crate::db::{digest, sha, unavailable, ApiResult, Db};
use crate::models::storage;
use crate::{json, Code, Identity, Json, State, Value};
use axum::body::Body;
use axum::extract::Path;
use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::path::{Path as FsPath, PathBuf};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::process::Command;
use tokio_util::io::ReaderStream;

const MAX_BODY: usize = 2 * 1024 * 1024 * 1024;

fn pkt(s: &str) -> Vec<u8> {
    let len = s.len() + 4;
    format!("{len:04x}{s}").into_bytes()
}

fn repo_dir(db: &Db, repo: &str) -> PathBuf {
    db.root
        .join(&db.tenant)
        .join("git")
        .join(format!("{}.git", sha(repo)))
}

async fn ensure_bare(dir: &FsPath) -> ApiResult<()> {
    if dir.join("HEAD").exists() {
        return Ok(());
    }
    tokio::fs::create_dir_all(dir).await.map_err(unavailable)?;
    let out = Command::new("git")
        .args(["init", "--bare", "-q"])
        .arg(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .await
        .map_err(unavailable)?;
    if !out.status.success() {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    let _ = Command::new("git")
        .args(["symbolic-ref", "HEAD", "refs/heads/main"])
        .current_dir(dir)
        .output()
        .await;
    Ok(())
}

fn public_url(headers: &HeaderMap) -> String {
    std::env::var("ARSENAL_PUBLIC_URL")
        .or_else(|_| std::env::var("ARSENAL_MODEL_PUBLIC_URL"))
        .ok()
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .unwrap_or_else(|| {
            let host = headers
                .get("host")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("localhost:8080");
            let proto = headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .filter(|s| *s == "http" || *s == "https")
                .unwrap_or("http");
            format!("{proto}://{host}")
        })
        .trim_end_matches('/')
        .to_string()
}

fn parse_repo(org: &str, repo: &str, rest: &str) -> Option<(String, String, String, String)> {
    if org == "datasets" {
        let (name, tail) = rest.split_once('/')?;
        let name = name.strip_suffix(".git")?;
        if !super::valid_part(repo, 96) || !super::valid_part(name, 200) {
            return None;
        }
        Some(("dataset".into(), repo.into(), name.into(), tail.into()))
    } else {
        let name = repo.strip_suffix(".git").unwrap_or(repo);
        if !super::valid_part(org, 96) || !super::valid_part(name, 200) {
            return None;
        }
        Some(("model".into(), org.into(), name.into(), rest.into()))
    }
}

async fn git_cmd(
    dir: &FsPath,
    args: &[&str],
    stdin: Option<Vec<u8>>,
    protocol: Option<String>,
) -> ApiResult<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .arg(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(p) = protocol {
        cmd.env("GIT_PROTOCOL", p);
    }
    let mut child = cmd.spawn().map_err(unavailable)?;
    if let Some(mut pipe) = child.stdin.take() {
        if let Some(input) = stdin {
            pipe.write_all(&input).await.map_err(unavailable)?;
        }
        drop(pipe);
    }
    let out = child.wait_with_output().await.map_err(unavailable)?;
    if !out.status.success() {
        return Err(Code::BAD_REQUEST);
    }
    Ok(out.stdout)
}

fn basic_auth(headers: &HeaderMap) -> Option<(String, String)> {
    let raw = headers.get("authorization")?.to_str().ok()?;
    let b64 = raw.strip_prefix("Basic ")?;
    let bytes = STANDARD.decode(b64.trim()).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let (u, k) = text.split_once(':')?;
    Some((u.to_string(), k.to_string()))
}

async fn request_user(db: &Db, headers: &HeaderMap) -> ApiResult<Option<Identity>> {
    if let Some((u, k)) = basic_auth(headers) {
        return crate::check_key(db, &u, &k).await.map(Some);
    }
    optional_auth(db, headers).await
}

fn challenge(realm: &str) -> Response {
    let mut res = Code::UNAUTHORIZED.into_response();
    res.headers_mut().insert(
        "www-authenticate",
        format!("Basic realm=\"{realm}\"").parse().unwrap(),
    );
    res
}

fn git_response(content_type: &str, body: Vec<u8>) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", content_type)
        .header("cache-control", "no-cache")
        .body(Body::from(body))
        .unwrap_or_else(|_| Code::SERVICE_UNAVAILABLE.into_response())
}

pub(crate) async fn dispatch(
    State(db): State<Db>,
    Path((org, repo, rest)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    match dispatch_inner(&db, &org, &repo, &rest, req).await {
        Ok(r) => r,
        Err(code) => {
            if code == Code::UNAUTHORIZED {
                challenge("Arsenal")
            } else if code == Code::NOT_FOUND {
                hf_error(Code::NOT_FOUND, "RepoNotFound", "Repository not found")
            } else {
                code.into_response()
            }
        }
    }
}

#[allow(clippy::disallowed_methods)] // STREAMING-EXEMPT: Git smart HTTP and LFS bodies are bounded (MAX_BODY) and handed to git or hashed before persist.
async fn dispatch_inner(
    db: &Db,
    org: &str,
    repo_param: &str,
    rest: &str,
    req: Request,
) -> ApiResult<Response> {
    let Some((rtype, ns, name, tail)) = parse_repo(org, repo_param, rest) else {
        return Err(Code::NOT_FOUND);
    };
    let repo_id = format!("{rtype}/{ns}/{name}");
    let meta = repo_meta(db, &rtype, &ns, &name)
        .await?
        .ok_or(Code::NOT_FOUND)?;
    let headers = req.headers().clone();
    let method = req.method().clone();
    let query = req.uri().query().unwrap_or("").to_string();
    let dir = repo_dir(db, &repo_id);
    let user = match request_user(db, &headers).await {
        Ok(u) => u,
        Err(_) if headers.contains_key("authorization") => return Err(Code::UNAUTHORIZED),
        Err(_) => None,
    };
    let read_ok = can_read(db, user.as_ref(), &meta).await?
        && super::gated_ok(db, &meta, user.as_ref()).await?;
    let write_ok = user.as_ref().is_some_and(|u| {
        u.admin
            || meta["owner"] == u.name
            || u.allows(meta["path"].as_str().unwrap_or_default(), "write")
            || u.allows(meta["repository"].as_str().unwrap_or_default(), "write")
    });
    if tail.starts_with("info/lfs/locks") {
        return Ok((
            Code::NOT_FOUND,
            Json(json!({"message": "Locking is not supported"})),
        )
            .into_response());
    }
    if tail == "info/refs" {
        if method != Method::GET {
            return Err(Code::METHOD_NOT_ALLOWED);
        }
        let service = query
            .split('&')
            .find_map(|p| p.strip_prefix("service="))
            .unwrap_or("");
        let protocol = headers
            .get("git-protocol")
            .and_then(|v| v.to_str().ok())
            .map(String::from);
        if service == "git-upload-pack" {
            if !read_ok {
                return Err(Code::NOT_FOUND);
            }
            ensure_bare(&dir).await?;
            let adv = git_cmd(
                &dir,
                &["upload-pack", "--stateless-rpc", "--advertise-refs"],
                None,
                protocol,
            )
            .await?;
            let mut out = pkt("# service=git-upload-pack\n");
            out.extend_from_slice(b"0000");
            out.extend_from_slice(&adv);
            return Ok(git_response(
                "application/x-git-upload-pack-advertisement",
                out,
            ));
        }
        if service == "git-receive-pack" {
            if user.is_none() {
                return Err(Code::UNAUTHORIZED);
            }
            if !write_ok {
                return Err(Code::FORBIDDEN);
            }
            ensure_bare(&dir).await?;
            let adv = git_cmd(
                &dir,
                &["receive-pack", "--stateless-rpc", "--advertise-refs"],
                None,
                protocol,
            )
            .await?;
            let mut out = pkt("# service=git-receive-pack\n");
            out.extend_from_slice(b"0000");
            out.extend_from_slice(&adv);
            return Ok(git_response(
                "application/x-git-receive-pack-advertisement",
                out,
            ));
        }
        return Err(Code::BAD_REQUEST);
    }
    if tail == "git-upload-pack" && method == Method::POST {
        if !read_ok {
            return Err(Code::NOT_FOUND);
        }
        ensure_bare(&dir).await?;
        let protocol = headers
            .get("git-protocol")
            .and_then(|v| v.to_str().ok())
            .map(String::from);
        let body = axum::body::to_bytes(req.into_body(), MAX_BODY)
            .await
            .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
        let out = git_cmd(
            &dir,
            &["upload-pack", "--stateless-rpc"],
            Some(body.to_vec()),
            protocol,
        )
        .await?;
        return Ok(git_response("application/x-git-upload-pack-result", out));
    }
    if tail == "git-receive-pack" && method == Method::POST {
        if user.is_none() {
            return Err(Code::UNAUTHORIZED);
        }
        if !write_ok {
            return Err(Code::FORBIDDEN);
        }
        ensure_bare(&dir).await?;
        let protocol = headers
            .get("git-protocol")
            .and_then(|v| v.to_str().ok())
            .map(String::from);
        let body = axum::body::to_bytes(req.into_body(), MAX_BODY)
            .await
            .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
        let out = git_cmd(
            &dir,
            &["receive-pack", "--stateless-rpc"],
            Some(body.to_vec()),
            protocol,
        )
        .await?;
        let _ = sync_from_bare(db, &meta, &dir, user.as_ref(), "main").await;
        return Ok(git_response("application/x-git-receive-pack-result", out));
    }
    if tail == "info/lfs/objects/batch" && method == Method::POST {
        let body = axum::body::to_bytes(req.into_body(), 8 * 1024 * 1024)
            .await
            .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
        return lfs_batch(
            db,
            &meta,
            &repo_id,
            user.as_ref(),
            read_ok,
            write_ok,
            &headers,
            &body,
        )
        .await;
    }
    if let Some(rest) = tail.strip_prefix("info/lfs/objects/") {
        let (oid, action) = rest.split_once('/').unwrap_or((rest, ""));
        if !digest(oid) {
            return Err(Code::BAD_REQUEST);
        }
        if action == "verify" {
            if method != Method::POST {
                return Err(Code::METHOD_NOT_ALLOWED);
            }
            let body = axum::body::to_bytes(req.into_body(), 1024 * 1024)
                .await
                .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
            let input: Value = serde_json::from_slice(&body).map_err(|_| Code::BAD_REQUEST)?;
            let size = input["size"].as_u64().unwrap_or(0);
            if let Ok(Some((_, rec))) = load(db, "hubLfsUploads", &format!("{repo_id}/{oid}")).await
            {
                if rec["size"].as_u64() != Some(size) {
                    return Err(Code::UNPROCESSABLE_ENTITY);
                }
                if storage::checked(db, oid, size).await.is_err() {
                    return Err(Code::UNPROCESSABLE_ENTITY);
                }
                return Ok((Code::OK, Json(json!({"oid": oid, "size": size}))).into_response());
            }
            return Err(Code::NOT_FOUND);
        }
        if action.is_empty() {
            return lfs_object(
                db,
                &meta,
                &repo_id,
                user.as_ref(),
                read_ok,
                write_ok,
                &headers,
                &method,
                oid,
                req,
            )
            .await;
        }
        return Err(Code::NOT_FOUND);
    }
    Err(Code::NOT_FOUND)
}

fn lfs_token_ok(db_claims: Option<&Value>, oid: &str, repo: &str) -> bool {
    let Some(c) = db_claims else { return false };
    c["oid"] == oid && c["repo"] == repo
}

async fn repo_holds_lfs(db: &Db, meta: &Value, repo: &str, oid: &str) -> ApiResult<bool> {
    if load(db, "hubLfsUploads", &format!("{repo}/{oid}"))
        .await?
        .is_some()
    {
        return Ok(true);
    }
    let ns = meta["namespace"].as_str().unwrap_or_default();
    let name = meta["name"].as_str().unwrap_or_default();
    if meta["type"] == "dataset" {
        for (_, s) in list(db, "hubDatasets").await? {
            if s["ns"] == ns
                && s["name"] == name
                && s["files"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|f| f["sha256"] == oid))
            {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    for (_, s) in list(db, "modelSnapshots").await? {
        if s["path"] == format!("{ns}/{name}")
            && s["manifest"]["files"].as_array().is_some_and(|a| {
                a.iter()
                    .any(|f| f["sha256"] == oid || f["lfs"]["oid"] == oid)
            })
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[allow(clippy::too_many_arguments)]
async fn lfs_batch(
    db: &Db,
    meta: &Value,
    repo: &str,
    user: Option<&Identity>,
    read_ok: bool,
    write_ok: bool,
    headers: &HeaderMap,
    body: &[u8],
) -> ApiResult<Response> {
    let input: Value = serde_json::from_slice(body).map_err(|_| Code::BAD_REQUEST)?;
    let operation = input["operation"].as_str().unwrap_or("");
    if !matches!(operation, "upload" | "download") {
        return Err(Code::BAD_REQUEST);
    }
    if operation == "upload" && !write_ok {
        return Err(if user.is_none() {
            Code::UNAUTHORIZED
        } else {
            Code::FORBIDDEN
        });
    }
    if operation == "download" && !read_ok {
        return Err(if user.is_none() {
            Code::UNAUTHORIZED
        } else {
            Code::NOT_FOUND
        });
    }
    let base = format!(
        "{}/{}{}/{}.git",
        public_url(headers),
        if meta["type"] == "dataset" {
            "datasets/"
        } else {
            ""
        },
        meta["namespace"].as_str().unwrap_or_default(),
        meta["name"].as_str().unwrap_or_default()
    );
    let mut objects = Vec::new();
    for o in input["objects"].as_array().cloned().unwrap_or_default() {
        let oid = o["oid"]
            .as_str()
            .filter(|s| digest(s))
            .ok_or(Code::BAD_REQUEST)?;
        let size = o["size"].as_u64().ok_or(Code::BAD_REQUEST)?;
        let exists = storage::checked(db, oid, size).await.is_ok();
        if operation == "download" {
            if !exists || !repo_holds_lfs(db, meta, repo, oid).await? {
                objects.push(json!({"oid": oid, "size": size, "error": {"code": 404, "message": "Object not found"}}));
                continue;
            }
            let claims = json!({"sub": user.map(|u| u.name.clone()), "repo": repo, "oid": oid, "scope": "lfs.read", "exp": chrono::Utc::now().timestamp() + 3600});
            let tok = super::xet::sign_token(&claims);
            let href = format!("{base}/info/lfs/objects/{oid}?token={tok}");
            objects.push(json!({"oid": oid, "size": size, "actions": {"download": {"href": href, "expires_at": chrono::Utc::now().to_rfc3339()}}}));
        } else {
            let may_reference = exists && super::can_reference_lfs(db, user, meta, oid).await?;
            if may_reference {
                objects.push(json!({"oid": oid, "size": size}));
                continue;
            }
            let claims = json!({"sub": user.map(|u| u.name.clone()), "repo": repo, "oid": oid, "scope": "lfs.write", "exp": chrono::Utc::now().timestamp() + 3600});
            let tok = super::xet::sign_token(&claims);
            let href = format!("{base}/info/lfs/objects/{oid}?token={tok}");
            let verify = format!("{base}/info/lfs/objects/{oid}/verify?token={tok}");
            objects.push(json!({
                "oid": oid, "size": size,
                "actions": {
                    "upload": {"href": href, "expires_at": chrono::Utc::now().to_rfc3339()},
                    "verify": {"href": verify}
                }
            }));
        }
    }
    Ok((
        [(
            axum::http::header::CONTENT_TYPE,
            "application/vnd.git-lfs+json",
        )],
        Json(json!({"transfer": "basic", "objects": objects, "hash_algo": "sha256"})),
    )
        .into_response())
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::disallowed_methods)] // STREAMING-EXEMPT: single LFS object PUT is required to be SHA-256 verified before it is persisted; capped by MAX_BODY.
async fn lfs_object(
    db: &Db,
    meta: &Value,
    repo: &str,
    user: Option<&Identity>,
    read_ok: bool,
    write_ok: bool,
    headers: &HeaderMap,
    method: &Method,
    oid: &str,
    req: Request,
) -> ApiResult<Response> {
    let query = req.uri().query().unwrap_or("").to_string();
    let token = query
        .split('&')
        .find_map(|p| p.strip_prefix("token="))
        .map(unescape);
    let claims = token.as_deref().and_then(super::xet::verify_token);
    let token_scope = claims
        .as_ref()
        .and_then(|c| c["scope"].as_str())
        .unwrap_or("");
    if *method == Method::PUT {
        let tok_ok = token_scope == "lfs.write" && lfs_token_ok(claims.as_ref(), oid, repo);
        if !(write_ok || tok_ok) {
            return Err(if user.is_none() && !tok_ok {
                Code::UNAUTHORIZED
            } else {
                Code::FORBIDDEN
            });
        }
        let body = axum::body::to_bytes(req.into_body(), MAX_BODY)
            .await
            .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
        let actual = hex::encode(Sha256::digest(&body));
        if actual != oid {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        let already = storage::checked(db, oid, body.len() as u64).await.is_ok();
        if !already {
            let temp = tempfile::NamedTempFile::new_in(&db.root).map_err(unavailable)?;
            tokio::fs::write(temp.path(), &body)
                .await
                .map_err(unavailable)?;
            storage::persist(db, temp, oid).await?;
        }
        let actor = user.map(|u| u.name.clone()).or_else(|| {
            claims
                .as_ref()
                .and_then(|c| c["sub"].as_str())
                .map(String::from)
        });
        let _ = save(
            db,
            "hubLfsUploads",
            &format!("{repo}/{oid}"),
            &json!({"repository": repo, "path": oid, "sha256": oid, "oid": oid, "size": body.len(), "actor": actor, "created": now()}),
        )
        .await;
        if let Some(name) = actor.as_deref() {
            if let Ok(Some(rec)) = db.read("accounts", name).await {
                if let Ok(ident) = crate::identity(name, &rec) {
                    super::record_lfs_uploader(db, oid, &ident).await?;
                }
            }
        }
        return Ok((
            StatusCode::OK,
            [("etag", format!("\"{oid}\""))],
            Body::empty(),
        )
            .into_response());
    }
    if !(*method == Method::GET || *method == Method::HEAD) {
        return Err(Code::METHOD_NOT_ALLOWED);
    }
    let tok_ok = token_scope == "lfs.read" && lfs_token_ok(claims.as_ref(), oid, repo);
    if !(read_ok || tok_ok) || !repo_holds_lfs(db, meta, repo, oid).await? {
        return Err(Code::NOT_FOUND);
    }
    let Some(size) = find_blob_size(db, oid).await? else {
        return Err(Code::NOT_FOUND);
    };
    serve_blob(db, oid, size, method, headers).await
}

fn unescape(s: &str) -> String {
    urlencoding::decode(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

async fn find_blob_size(db: &Db, oid: &str) -> ApiResult<Option<u64>> {
    let p = crate::files::blob(db, oid)?;
    if let Ok(meta) = tokio::fs::metadata(&p).await {
        return Ok(Some(meta.len()));
    }
    for (_, s) in list(db, "modelSnapshots").await? {
        for f in s["manifest"]["files"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            if f["sha256"] == oid || f["lfs"]["oid"] == oid {
                if let Some(n) = f["size"].as_u64() {
                    return Ok(Some(n));
                }
            }
        }
    }
    for (_, s) in list(db, "hubDatasets").await? {
        for f in s["files"].as_array().cloned().unwrap_or_default() {
            if f["sha256"] == oid {
                if let Some(n) = f["size"].as_u64() {
                    return Ok(Some(n));
                }
            }
        }
    }
    Ok(None)
}

async fn serve_blob(
    db: &Db,
    oid: &str,
    size: u64,
    method: &Method,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    let mut file = storage::checked(db, oid, size).await?;
    let range = headers
        .get("range")
        .and_then(|v| v.to_str().ok())
        .and_then(|r| r.strip_prefix("bytes="))
        .and_then(|r| r.split_once('-'))
        .and_then(|(a, b)| {
            let start: u64 = a.parse().ok()?;
            let end: u64 = if b.is_empty() {
                size.saturating_sub(1)
            } else {
                b.parse().ok()?
            };
            (start <= end && end < size).then_some((start, end))
        });
    let (start, end) = range.unwrap_or((0, size.saturating_sub(1)));
    let len = if size == 0 { 0 } else { end - start + 1 };
    file.seek(std::io::SeekFrom::Start(start))
        .await
        .map_err(unavailable)?;
    let stream = ReaderStream::new(file.take(len));
    let body = if *method == Method::HEAD {
        Body::empty()
    } else {
        Body::from_stream(stream)
    };
    let status = if range.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let mut res = Response::builder()
        .status(status)
        .header("content-length", len.to_string())
        .header("accept-ranges", "bytes")
        .header("etag", format!("\"{oid}\""))
        .header("content-type", "application/octet-stream")
        .body(body)
        .map_err(unavailable)?;
    if let Some((a, b)) = range {
        res.headers_mut().insert(
            "content-range",
            format!("bytes {a}-{b}/{size}")
                .parse()
                .map_err(|_| unavailable(()))?,
        );
    }
    Ok(res)
}

// ------------------------------------------------ Hub snapshot <-> bare git

use futures::future::BoxFuture;

#[derive(Default)]
struct GitTree {
    files: std::collections::BTreeMap<String, String>,
    dirs: std::collections::BTreeMap<String, GitTree>,
}

impl GitTree {
    fn insert(&mut self, path: &str, oid: String) {
        let mut parts = path.split('/').peekable();
        let mut node = self;
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                node.files.insert(part.to_string(), oid);
                return;
            }
            node = node.dirs.entry(part.to_string()).or_default();
        }
    }
}

fn write_tree<'a>(dir: &'a FsPath, tree: &'a GitTree) -> BoxFuture<'a, ApiResult<String>> {
    Box::pin(async move {
        let mut input = Vec::new();
        for (name, oid) in &tree.files {
            input.extend_from_slice(format!("100644 blob {oid}\t").as_bytes());
            input.extend_from_slice(name.as_bytes());
            input.push(0);
        }
        for (name, sub) in &tree.dirs {
            let sub_oid = write_tree(dir, sub).await?;
            input.extend_from_slice(format!("040000 tree {sub_oid}\t").as_bytes());
            input.extend_from_slice(name.as_bytes());
            input.push(0);
        }
        let out = git_cmd(dir, &["mktree", "-z"], Some(input), None).await?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    })
}

async fn git_hash_bytes(dir: &FsPath, bytes: &[u8]) -> ApiResult<String> {
    let out = git_cmd(
        dir,
        &["hash-object", "-w", "--stdin"],
        Some(bytes.to_vec()),
        None,
    )
    .await?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

async fn git_hash_file(dir: &FsPath, mut file: tokio::fs::File) -> ApiResult<String> {
    let mut child = Command::new("git")
        .args(["hash-object", "-w", "--stdin"])
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(unavailable)?;
    let mut stdin = child.stdin.take().ok_or(Code::SERVICE_UNAVAILABLE)?;
    tokio::io::copy(&mut file, &mut stdin)
        .await
        .map_err(unavailable)?;
    drop(stdin);
    let out = child.wait_with_output().await.map_err(unavailable)?;
    if !out.status.success() {
        return Err(Code::BAD_REQUEST);
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

async fn git_try(dir: &FsPath, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .await
        .ok()?;
    out.status.success().then_some(out.stdout)
}

async fn git_commit_tree(dir: &FsPath, args: &[&str], message: &str) -> ApiResult<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Arsenal Hub")
        .env("GIT_AUTHOR_EMAIL", "hub@arsenal.local")
        .env("GIT_COMMITTER_NAME", "Arsenal Hub")
        .env("GIT_COMMITTER_EMAIL", "hub@arsenal.local")
        .arg("-m")
        .arg(message)
        .output()
        .await
        .map_err(unavailable)?;
    if !out.status.success() {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Materialise a Hub snapshot as a Git commit in the repository's bare repo so
/// `git clone` and `git pull` see API commits.
pub(super) async fn sync_snapshot_to_git(
    db: &Db,
    rtype: &str,
    ns: &str,
    name: &str,
    branch: &str,
    files: &[Value],
    message: &str,
) -> ApiResult<()> {
    let repo_id = format!("{rtype}/{ns}/{name}");
    let dir = repo_dir(db, &repo_id);
    ensure_bare(&dir).await?;
    let mut tree = GitTree::default();
    for f in files {
        let Some(path) = f["path"].as_str() else {
            continue;
        };
        let Some(hash) = f["sha256"].as_str().filter(|s| digest(s)) else {
            continue;
        };
        let size = f["size"].as_u64().unwrap_or(0);
        let oid = if f["lfs"].is_object() {
            let pointer = format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {size}\n"
            );
            git_hash_bytes(&dir, pointer.as_bytes()).await?
        } else {
            let file = storage::checked(db, hash, size).await?;
            git_hash_file(&dir, file).await?
        };
        tree.insert(path, oid);
    }
    let tree_oid = write_tree(&dir, &tree).await?;
    let refname = format!("refs/heads/{branch}");
    let mut args = vec!["commit-tree".to_string(), tree_oid];
    if let Some(old) = git_try(&dir, &["rev-parse", "--verify", "--quiet", &refname])
        .await
        .map(|o| String::from_utf8_lossy(&o).trim().to_string())
        .filter(|s| !s.is_empty())
    {
        args.push("-p".into());
        args.push(old);
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let commit = git_commit_tree(&dir, &argv, message).await?;
    git_cmd(&dir, &["update-ref", &refname, &commit], None, None).await?;
    Ok(())
}

fn parse_lfs_pointer(bytes: &[u8]) -> Option<(String, u64)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    if lines.next()?.trim() != "version https://git-lfs.github.com/spec/v1" {
        return None;
    }
    let mut oid = None;
    let mut size = None;
    for line in lines {
        if let Some(v) = line.trim().strip_prefix("oid sha256:") {
            if digest(v) {
                oid = Some(v.to_string());
            }
        } else if let Some(v) = line.trim().strip_prefix("size ") {
            size = v.trim().parse::<u64>().ok();
        }
    }
    Some((oid?, size?))
}

async fn import_git_blob(
    db: &Db,
    dir: &FsPath,
    oid: &str,
    size: u64,
) -> ApiResult<Option<(Value, Option<String>, bool)>> {
    // Small blobs may be LFS pointers.
    if size <= 4096 {
        let bytes = git_cmd(dir, &["cat-file", "blob", oid], None, None).await?;
        if let Some((lfs_oid, lfs_size)) = parse_lfs_pointer(&bytes) {
            return Ok(Some((
                json!({
                    "size": lfs_size, "sha256": lfs_oid, "oid": oid,
                    "lfs": {"oid": lfs_oid, "size": lfs_size, "pointerSize": bytes.len()}
                }),
                Some(lfs_oid),
                true,
            )));
        }
    }
    let temp = tempfile::NamedTempFile::new_in(&db.root).map_err(unavailable)?;
    let mut output = tokio::fs::File::from_std(temp.reopen().map_err(unavailable)?);
    let mut child = Command::new("git")
        .args(["cat-file", "blob", oid])
        .current_dir(dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(unavailable)?;
    let mut stdout = child.stdout.take().ok_or(Code::SERVICE_UNAVAILABLE)?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = stdout.read(&mut buf).await.map_err(unavailable)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n]).await.map_err(unavailable)?;
        total += n as u64;
    }
    output.flush().await.map_err(unavailable)?;
    drop(output);
    let status = child.wait().await.map_err(unavailable)?;
    if !status.success() {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    let sha = hex::encode(hasher.finalize());
    storage::persist(db, temp, &sha).await?;
    Ok(Some((
        json!({"size": total, "sha256": sha, "oid": oid}),
        Some(sha),
        false,
    )))
}

/// Import the `main` branch of a bare repository into the Hub snapshot tables
/// after a successful `git push`, so the Hub API and Dataset Viewer see it.
pub(super) async fn sync_from_bare(
    db: &Db,
    meta: &Value,
    dir: &FsPath,
    user: Option<&Identity>,
    branch: &str,
) -> ApiResult<()> {
    let refname = format!("refs/heads/{branch}");
    let Some(head) = git_try(dir, &["rev-parse", "--verify", "--quiet", &refname]).await else {
        return Ok(());
    };
    let head = String::from_utf8_lossy(&head).trim().to_string();
    if head.is_empty() || head.len() != 40 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(());
    }
    let listing = git_cmd(dir, &["ls-tree", "-r", "-l", "-z", &head], None, None).await?;
    let mut entries = Vec::new();
    for record in listing.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let Some(tab) = record.iter().position(|b| *b == b'\t') else {
            continue;
        };
        let path = String::from_utf8_lossy(&record[tab + 1..]).into_owned();
        if !crate::files::valid_path(&path) {
            continue;
        }
        let parts: Vec<&str> = std::str::from_utf8(&record[..tab])
            .unwrap_or("")
            .split_whitespace()
            .collect();
        if parts.len() < 4 || parts[1] != "blob" {
            continue;
        }
        let oid = parts[2];
        let size: u64 = parts[3].parse().unwrap_or(0);
        if let Some((mut entry, sha, is_lfs)) = import_git_blob(db, dir, oid, size).await? {
            entry["path"] = json!(path);
            if is_lfs {
                if let (Some(sha), Some(user)) = (sha, user) {
                    let _ = super::record_lfs_uploader(db, &sha, user).await;
                }
            }
            entries.push(entry);
        }
    }
    let ns = meta["namespace"].as_str().unwrap_or_default();
    let name = meta["name"].as_str().unwrap_or_default();
    if meta["type"] == "dataset" {
        super::datasets::sync_snapshot_files(db, ns, name, branch, entries).await?;
    } else {
        super::index::sync_snapshot_files(db, ns, name, user, entries, "git push").await?;
    }
    Ok(())
}
