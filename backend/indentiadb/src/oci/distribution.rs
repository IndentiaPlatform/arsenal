use super::*;
use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, Method},
    response::{IntoResponse, Response},
    routing::any,
    Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};
use tokio_util::io::ReaderStream;

pub(crate) fn routes() -> Router<Db> {
    Router::new()
        .route("/v2/", any(handle))
        .route("/v2", any(handle))
        .route("/v2/{*path}", any(handle))
}
async fn client(db: &Db, headers: &HeaderMap) -> Result<Identity> {
    crate::session::same_origin(headers)?;
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .ok_or(Code::UNAUTHORIZED)?;
    if let Some(b) = auth.strip_prefix("Basic ") {
        let data = STANDARD.decode(b).map_err(|_| Code::UNAUTHORIZED)?;
        let (user, key) = std::str::from_utf8(&data)
            .ok()
            .and_then(|s| s.split_once(':'))
            .ok_or(Code::UNAUTHORIZED)?;
        crate::check_key(db, user, key).await
    } else {
        crate::authenticate(db, headers).await
    }
}
async fn handle(State(db): State<Db>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    if crate::hub::ollama::wants(&db, req.method(), &path).await {
        let mut r = crate::hub::ollama::handle_http(&db, req).await;
        r.headers_mut().insert(
            "docker-distribution-api-version",
            "registry/2.0".parse().unwrap(),
        );
        return r;
    }
    let mut res = match dispatch(&db, req).await {
        Ok(r) => r,
        Err(code) => {
            let reason = match code {
                Code::UNAUTHORIZED => "UNAUTHORIZED",
                DENY => "DENIED",
                MISSING => "MANIFEST_UNKNOWN",
                STALE => "CONFLICT",
                BAD => "DIGEST_INVALID",
                _ => "UNKNOWN",
            };
            let mut r = (
                code,
                Json(json!({"errors":[{"code":reason,"message":code.canonical_reason()}]})),
            )
                .into_response();
            if code == Code::UNAUTHORIZED {
                r.headers_mut().insert(
                    "www-authenticate",
                    "Basic realm=\"Arsenal\"".parse().unwrap(),
                );
            }
            r
        }
    };
    res.headers_mut().insert(
        "docker-distribution-api-version",
        "registry/2.0".parse().unwrap(),
    );
    res
}
fn reply(code: Code, location: String, d: &str) -> Result<Response> {
    Response::builder()
        .status(code)
        .header("Location", location)
        .header("Docker-Content-Digest", d)
        .body(Body::empty())
        .map_err(unavailable)
}
fn page(mut entries: Vec<String>, q: &Map<String, String>) -> Result<Vec<String>> {
    entries.sort();
    if let Some(last) = q.get("last") {
        entries.retain(|s| s > last)
    }
    if let Some(n) = q.get("n") {
        entries.truncate(n.parse::<usize>().map_err(|_| BAD)?);
    }
    Ok(entries)
}
async fn dispatch(db: &Db, req: Request) -> Result<Response> {
    let u = client(db, req.headers()).await?;
    let (parts, body) = req.into_parts();
    let method = parts.method;
    let read = method == Method::GET || method == Method::HEAD;
    let path = parts.uri.path().trim_end_matches('/');
    let Query(q) = Query::<Map<String, String>>::try_from_uri(&parts.uri).map_err(|_| BAD)?;
    if path == "/v2" && read {
        return Ok(Json(json!({})).into_response());
    }
    if path == "/v2/_catalog" && read {
        let mut names = vec![];
        for ns in all(db).await? {
            for name in ns.org.repos.keys() {
                if ns.org.access(&u, name, false).is_ok() {
                    names.push(format!("{}/{name}", ns.org.name));
                }
            }
        }
        return Ok(Json(json!({"repositories":page(names,&q)?})).into_response());
    }
    let mut seg = path.strip_prefix("/v2/").ok_or(MISSING)?.splitn(3, '/');
    let org = seg.next().ok_or(MISSING)?;
    let repo = seg.next().filter(|s| component(s)).ok_or(MISSING)?;
    let op = seg.next().ok_or(MISSING)?;
    let mut ns = Namespace::load(db, org).await?;
    let r = ns.org.access(&u, repo, !read)?;
    let name = format!("{org}/{repo}");
    if op == "tags/list" && read {
        let tags = page(
            r.tags
                .iter()
                .filter(|(_, t)| t.live())
                .map(|(k, _)| k.clone())
                .collect(),
            &q,
        )?;
        return Ok(Json(json!({"name":name,"tags":tags})).into_response());
    }
    if let Some(target) = op.strip_prefix("referrers/").filter(|_| read) {
        image::hash(target)?;
        let refs:Vec<_>=r.images.iter().filter(|(_,v)|v.subject.as_deref()==Some(target)).map(|(key,v)|json!({"digest":key,"mediaType":v.media_type,"size":v.size,"artifactType":v.artifact_type})).collect();
        return Ok((
            [("content-type", image::INDEX)],
            Json(json!({"schemaVersion":2,"mediaType":image::INDEX,"manifests":refs})),
        )
            .into_response());
    }
    if op == "blobs/uploads" || op.starts_with("blobs/uploads/") {
        let id = if method == Method::POST && op == "blobs/uploads" {
            Uuid::new_v4().to_string()
        } else {
            let s = op.strip_prefix("blobs/uploads/").ok_or(BAD)?;
            Uuid::parse_str(s).map_err(|_| BAD)?.to_string()
        };
        let base = format!("/v2/{name}/blobs/uploads/{id}");
        let dir = db.root.join(&db.tenant).join("oci-staging");
        fs::create_dir_all(&dir).await.map_err(unavailable)?;
        let dest = dir.join(sha(json!([name, u.name, u.version, id]).to_string()));
        if method == Method::DELETE {
            fs::remove_file(dest).await.map_err(|_| MISSING)?;
            return Ok(Code::NO_CONTENT.into_response());
        }
        require(
            matches!(
                method,
                Method::POST | Method::PATCH | Method::PUT | Method::GET
            ),
            BAD,
        )?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(method == Method::POST)
            .open(&dest)
            .await
            .map_err(|_| MISSING)?
            .into_std()
            .await;
        file.try_lock().map_err(|_| STALE)?;
        let mut file = fs::File::from_std(file);
        let mut size = file
            .seek(std::io::SeekFrom::End(0))
            .await
            .map_err(unavailable)?;
        if let Some(range) = parts.headers.get("content-range") {
            let start = range
                .to_str()
                .ok()
                .and_then(|s| s.split_once('-'))
                .and_then(|(n, _)| n.parse::<u64>().ok());
            require(start == Some(size), Code::RANGE_NOT_SATISFIABLE)?;
        }
        if !read {
            let mut stream = body.into_data_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| BAD)?;
                size += chunk.len() as u64;
                if size > 1024 * 1024 * 1024 || (ns.org.quota != 0 && size > ns.org.quota) {
                    fs::remove_file(&dest).await.map_err(unavailable)?;
                    return Err(LIMIT);
                }
                file.write_all(&chunk).await.map_err(unavailable)?;
            }
            file.flush().await.map_err(unavailable)?;
        }
        if method == Method::PUT || (method == Method::POST && q.contains_key("digest")) {
            let d = q.get("digest").ok_or(BAD)?;
            let h = image::hash(d)?;
            file.rewind().await.map_err(unavailable)?;
            let mut hasher = Sha256::new();
            let mut buf = vec![0; 65536];
            loop {
                let n = file.read(&mut buf).await.map_err(unavailable)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            if hex::encode(hasher.finalize()) != h {
                fs::remove_file(&dest).await.map_err(unavailable)?;
                return Err(BAD);
            }
            file.sync_all().await.map_err(unavailable)?;
            let permanent = files::blob(db, h)?;
            fs::create_dir_all(permanent.parent().ok_or(BAD)?)
                .await
                .map_err(unavailable)?;
            // Concurrent clients commonly push several layers at once.
            for attempt in 0..12 {
                let fresh = client(db, &parts.headers).await?;
                ns = Namespace::load(db, org).await?;
                ns.org.access(&fresh, repo, true)?;
                ns.org
                    .repos
                    .get_mut(repo)
                    .ok_or(MISSING)?
                    .blobs
                    .insert(d.clone(), size);
                if ns.org.quota != 0 && ns.org.size() > ns.org.quota {
                    if attempt == 0 {
                        fs::remove_file(&dest).await.map_err(unavailable)?;
                    }
                    return Err(Code::INSUFFICIENT_STORAGE);
                }
                if attempt == 0 {
                    // Unlink the resumable name before publishing a permanent digest.
                    // A failed conditional write must never leave a writable alias.
                    let upload =
                        tempfile::TempPath::try_from_path(dest.clone()).map_err(unavailable)?;
                    if let Err(e) = upload.persist_noclobber(&permanent) {
                        require(
                            e.error.kind() == std::io::ErrorKind::AlreadyExists,
                            Code::SERVICE_UNAVAILABLE,
                        )?;
                        files::checked_file(db, h, size).await?;
                    }
                }
                match ns.commit(db, &fresh, repo, "upload", d, true).await {
                    Err(STALE) => continue,
                    other => other?,
                }
                return reply(Code::CREATED, format!("/v2/{name}/blobs/{d}"), d);
            }
            return Err(STALE);
        }
        return Response::builder()
            .status(if read {
                Code::NO_CONTENT
            } else {
                Code::ACCEPTED
            })
            .header("Location", base)
            .header("Docker-Upload-UUID", id)
            .header("Range", format!("0-{}", size.saturating_sub(1)))
            .body(Body::empty())
            .map_err(unavailable);
    }
    let (resource, reference) = op.split_once('/').ok_or(MISSING)?;
    if resource == "manifests" && method == Method::PUT {
        let mut stream = body.into_data_stream();
        let mut buf = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| BAD)?;
            require(buf.len() + chunk.len() <= 4 * 1024 * 1024, LIMIT)?;
            buf.extend_from_slice(&chunk);
        }
        let kind = parts
            .headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or(image::MANIFEST);
        let d = image::publish(
            db,
            ns.org.repos.get_mut(repo).ok_or(MISSING)?,
            &u,
            reference,
            &buf,
            kind,
        )
        .await?;
        ns.propagate(repo, &u)?;
        ns.commit(db, &u, repo, "push", &format!("{reference} · {d}"), true)
            .await?;
        return reply(Code::CREATED, format!("/v2/{name}/manifests/{d}"), &d);
    }
    if resource == "manifests" && method == Method::DELETE && valid_tag(reference) {
        ns.org
            .repos
            .get_mut(repo)
            .ok_or(MISSING)?
            .change(&u, reference, None, "delete")?;
        ns.commit(db, &u, repo, "delete", reference, true).await?;
        return Ok(Code::ACCEPTED.into_response());
    }
    require(read, Code::METHOD_NOT_ALLOWED)?;
    let (digest, size, kind) = match resource {
        "manifests" => {
            let d = r.target(reference)?;
            let img = r.images.get(&d).ok_or(MISSING)?;
            (d, img.size, img.media_type.as_str())
        }
        "blobs" => (
            reference.into(),
            *r.blobs.get(reference).ok_or(MISSING)?,
            "application/octet-stream",
        ),
        _ => return Err(MISSING),
    };
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        let file = files::checked_file(db, image::hash(&digest)?, size).await?;
        if resource == "manifests" {
            ns.commit(
                db,
                &u,
                repo,
                "pull",
                &format!("{reference} · {digest}"),
                false,
            )
            .await?;
        }
        Body::from_stream(ReaderStream::new(file))
    };
    Response::builder()
        .header("Content-Type", kind)
        .header("Content-Length", size)
        .header("Docker-Content-Digest", digest)
        .body(body)
        .map_err(unavailable)
}
