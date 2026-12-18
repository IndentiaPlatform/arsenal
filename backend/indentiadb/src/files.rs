use super::{
    authenticate,
    db::{digest, sha, unavailable, ApiResult, Db},
    json, Code, Extension, HeaderMap, Identity, Json, State, Value,
};
use axum::{
    body::Body,
    extract::Path,
    http::Method,
    response::{IntoResponse, Response},
};
use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};
use tokio_util::io::ReaderStream;

pub fn valid_repo(repo: &str) -> bool {
    repo.len() <= 255
        && repo.starts_with(|c: char| c.is_ascii_alphanumeric())
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
pub fn valid_path(path: &str) -> bool {
    path.len() <= 2048
        && !path.bytes().any(|b| b.is_ascii_control() || b == b'\\')
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}
pub fn visible(row: &Value) -> bool {
    matches!(row["quarantine"].as_str(), Some("clean" | "released"))
        || (row["quarantine"] == "not_quarantined"
            && row["sourceUnheld"] == true
            && row["sha256"].is_string()
            && row["verifiedDownload"] == row["sha256"])
}
pub fn metadata(row: &Value) -> Value {
    json!({"repository":row["repository"],"path":row["path"],"sha256":row["sha256"],"size":row["size"],"quarantine":row["quarantine"]})
}
fn permit(user: &Identity, repo: &str, path: &str, action: &str) -> ApiResult<()> {
    if !valid_repo(repo) || !valid_path(path) {
        return Err(Code::BAD_REQUEST);
    }
    if !user.allows(repo, action) {
        return Err(Code::FORBIDDEN);
    }
    Ok(())
}
fn checksum(headers: &HeaderMap) -> ApiResult<&str> {
    headers
        .get("x-checksum-sha256")
        .and_then(|v| v.to_str().ok())
        .filter(|v| digest(v))
        .ok_or(Code::BAD_REQUEST)
}
pub(super) fn blob(db: &Db, hash: &str) -> ApiResult<std::path::PathBuf> {
    if !digest(hash) {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    Ok(db.root.join(&db.tenant).join(&hash[..2]).join(hash))
}
pub(super) async fn resolve(db: &Db, repo: &str, path: &str) -> ApiResult<(Option<String>, Value)> {
    let key = format!("{repo}/{path}");
    let ns = &db.ns;
    let live = db
        .select(&format!(
            "SELECT ?v WHERE {{ GRAPH <{ns}objects> {{ <{ns}objects/{}> a:value ?v }} }} LIMIT 2",
            sha(&key)
        ))
        .await?;
    if live.len() > 1 {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    let (previous, row) = if let Some(value) = live.first() {
        let raw = value.get("v").ok_or(Code::SERVICE_UNAVAILABLE)?;
        let rec: Value = serde_json::from_str(raw).map_err(unavailable)?;
        if rec["key"] != key || !rec["version"].is_string() {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        (Some(raw.clone()), rec["data"].clone())
    } else if let Some(c) = &db.catalog {
        db.ready().await?;
        let rows=db.select(&format!("SELECT ?r WHERE {{ GRAPH <{ns}catalog/{c}> {{ <{ns}artifact/{}> a:record ?r }} }} LIMIT 2",sha(&key))).await?;
        if rows.len() > 1 {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        let Some(value) = rows.first() else {
            return Ok((None, Value::Null));
        };
        (
            None,
            serde_json::from_str(value.get("r").ok_or(Code::SERVICE_UNAVAILABLE)?)
                .map_err(unavailable)?,
        )
    } else {
        return Ok((None, Value::Null));
    };
    if row["repository"] != repo || row["path"] != path {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    Ok((previous, row))
}

pub(super) async fn checked_file(db: &Db, hash: &str, size: u64) -> ApiResult<File> {
    let mut input = File::open(blob(db, hash)?).await.map_err(unavailable)?;
    let mut out = File::from_std(tempfile::tempfile_in(&db.root).map_err(unavailable)?);
    let mut hasher = Sha256::new();
    let mut bytes = 0;
    let mut buf = vec![0; 65536];
    loop {
        let n = input.read(&mut buf).await.map_err(unavailable)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if bytes > size {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n]).await.map_err(unavailable)?;
    }
    if bytes != size || hex::encode(hasher.finalize()) != hash {
        return Err(Code::UNPROCESSABLE_ENTITY);
    }
    out.rewind().await.map_err(unavailable)?;
    Ok(out)
}

pub(super) async fn download(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((repo, path)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> ApiResult<Response> {
    permit(&user, &repo, &path, "read")?;
    let (_, row) = resolve(&db, &repo, &path).await?;
    if !visible(&row) {
        return Err(Code::NOT_FOUND);
    }
    let hash = row["sha256"]
        .as_str()
        .filter(|h| digest(h))
        .ok_or(Code::SERVICE_UNAVAILABLE)?;
    let size = row["size"].as_u64().ok_or(Code::SERVICE_UNAVAILABLE)?;
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        let file = checked_file(&db, hash, size).await?;
        permit(&authenticate(&db, &headers).await?, &repo, &path, "read")?;
        let (_, now) = resolve(&db, &repo, &path).await?;
        if !visible(&now) || now["sha256"] != hash {
            return Err(Code::NOT_FOUND);
        }
        Body::from_stream(ReaderStream::new(file))
    };
    Response::builder()
        .header("Content-Type", "application/octet-stream")
        .header("Content-Disposition", "attachment")
        .header("Content-Length", size)
        .header("X-Checksum-Sha256", hash)
        .header("ETag", format!("\"{hash}\""))
        .body(body)
        .map_err(unavailable)
}

pub(super) async fn upload(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((repo, path)): Path<(String, String)>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    permit(&user, &repo, &path, "write")?;
    let hash = checksum(&headers)?;
    let size = headers
        .get("content-length")
        .and_then(|s| s.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or(Code::LENGTH_REQUIRED)?;
    if size > 1024 * 1024 * 1024 {
        return Err(Code::PAYLOAD_TOO_LARGE);
    }
    let (old, row) = resolve(&db, &repo, &path).await?;
    if !row.is_null() && row["quarantine"] != "deleted" {
        return Err(Code::CONFLICT);
    }
    let dest = blob(&db, hash)?;
    let parent = dest.parent().ok_or(Code::SERVICE_UNAVAILABLE)?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(unavailable)?;
    let temp = tempfile::NamedTempFile::new_in(parent).map_err(unavailable)?;
    let mut out = File::from_std(temp.reopen().map_err(unavailable)?);
    let mut stream = body.into_data_stream();
    let mut bytes = 0;
    let mut hasher = Sha256::new();
    while let Some(chunk) = stream.next().await {
        let buf = chunk.map_err(|_| Code::BAD_REQUEST)?;
        bytes += buf.len() as u64;
        if bytes > size {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        hasher.update(&buf);
        out.write_all(&buf).await.map_err(unavailable)?;
    }
    if bytes != size || hex::encode(hasher.finalize()) != hash {
        return Err(Code::UNPROCESSABLE_ENTITY);
    }
    out.flush().await.map_err(unavailable)?;
    out.sync_all().await.map_err(unavailable)?;
    permit(&authenticate(&db, &headers).await?, &repo, &path, "write")?;
    if let Err(e) = temp.persist_noclobber(&dest) {
        if e.error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        checked_file(&db, hash, size).await?;
    }
    let data = json!({"id":uuid::Uuid::new_v4(),"createdAt":chrono::Utc::now(),"repository":repo,"path":path,"size":size,"sha256":hash,"quarantine":"unscanned"});
    db.write("objects", &format!("{repo}/{path}"), old.as_deref(), &data)
        .await?;
    Ok((Code::CREATED, Json(metadata(&data))).into_response())
}

pub(super) async fn delete(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((repo, path)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    permit(&user, &repo, &path, "delete")?;
    let hash = checksum(&headers)?;
    let (old, mut row) = resolve(&db, &repo, &path).await?;
    if row["sha256"] != hash || row["quarantine"] == "deleted" {
        return Err(Code::CONFLICT);
    }
    row["quarantine"] = json!("deleted");
    db.write("objects", &format!("{repo}/{path}"), old.as_deref(), &row)
        .await?;
    Ok(Json(metadata(&row)))
}
