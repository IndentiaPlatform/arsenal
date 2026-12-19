//! Model payloads only. IndentiaDB retains manifests, provenance and release state.
use super::*;
use anyhow::{ensure, Context};
use futures::StreamExt;
use object_store::{
    aws::{AmazonS3, AmazonS3Builder},
    path::Path as Key,
    ObjectStoreExt, WriteMultipart,
};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};

const PART: usize = 64 * 1024 * 1024;
pub(crate) fn configured() -> anyhow::Result<Option<AmazonS3>> {
    let get = |k: &str| {
        std::env::var(k)
            .ok()
            .filter(|v| !v.is_empty() && !v.starts_with("bws://"))
            .with_context(|| format!("Missing {k}"))
    };
    match std::env::var("ARSENAL_MODEL_STORAGE").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("filesystem") => return Ok(None),
        Ok("seaweedfs") => (),
        _ => anyhow::bail!("Unknown model storage"),
    }
    let endpoint = get("ARSENAL_SEAWEEDFS_ENDPOINT")?;
    let url = reqwest::Url::parse(&endpoint)?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/"
            && (url.scheme() == "https" || (local && url.scheme() == "http")),
        "Invalid SeaweedFS S3 endpoint"
    );
    let store = AmazonS3Builder::new()
        .with_endpoint(endpoint.trim_end_matches('/'))
        .with_bucket_name(get("ARSENAL_SEAWEEDFS_BUCKET")?)
        .with_access_key_id(get("ARSENAL_SEAWEEDFS_ACCESS_KEY")?)
        .with_secret_access_key(get("ARSENAL_SEAWEEDFS_SECRET_KEY")?)
        .with_region(
            std::env::var("ARSENAL_SEAWEEDFS_REGION").unwrap_or_else(|_| "us-east-1".into()),
        )
        .with_virtual_hosted_style_request(false)
        .with_allow_http(local)
        .build()?;
    Ok(Some(store))
}
fn key(db: &Db, hash: &str) -> ApiResult<Key> {
    if !digest(hash) {
        return Err(Code::BAD_REQUEST);
    }
    Ok(Key::from(format!(
        "tenants/{}/models/sha256/{}/{hash}",
        db.tenant,
        &hash[..2]
    )))
}

pub(crate) async fn persist(db: &Db, temp: NamedTempFile, hash: &str) -> ApiResult<()> {
    let Some(store) = &db.model_store else {
        let path = files::blob(db, hash)?;
        tokio::fs::create_dir_all(path.parent().ok_or(Code::SERVICE_UNAVAILABLE)?)
            .await
            .map_err(unavailable)?;
        temp.persist(path).map_err(unavailable)?;
        return Ok(());
    };
    let path = key(db, hash)?;
    let mut input = File::from_std(temp.reopen().map_err(unavailable)?);
    let len = input.metadata().await.map_err(unavailable)?.len();
    if len < 8 * 1024 * 1024 {
        let mut bytes = Vec::with_capacity(len as usize);
        input.read_to_end(&mut bytes).await.map_err(unavailable)?;
        store.put(&path, bytes.into()).await.map_err(unavailable)?;
    } else {
        let upload = store.put_multipart(&path).await.map_err(unavailable)?;
        let mut writer = WriteMultipart::new_with_chunk_size(upload, PART);
        let mut buffer = vec![0; 1024 * 1024];
        let transfer: ApiResult<()> = async {
            loop {
                writer.wait_for_capacity(2).await.map_err(unavailable)?;
                let n = input.read(&mut buffer).await.map_err(unavailable)?;
                if n == 0 {
                    break;
                }
                writer.write(&buffer[..n]);
            }
            Ok(())
        }
        .await;
        if let Err(e) = transfer {
            let _ = writer.abort().await;
            return Err(e);
        }
        writer.finish().await.map_err(unavailable)?;
    }
    Ok(())
}

// Verify the complete object before returning even a byte range. Multipart ETags
// are not content digests. The anonymous staging file is dropped with the stream.
pub(crate) async fn checked(db: &Db, hash: &str, size: u64) -> ApiResult<File> {
    let Some(store) = &db.model_store else {
        return files::checked_file(db, hash, size).await;
    };
    let object = store.get(&key(db, hash)?).await.map_err(unavailable)?;
    if object.meta.size != size {
        return Err(Code::UNPROCESSABLE_ENTITY);
    }
    let mut chunks = object.into_stream();
    let mut output = tokio::io::BufWriter::with_capacity(
        1024 * 1024,
        File::from_std(tempfile::tempfile_in(&db.root).map_err(unavailable)?),
    );
    let mut hasher = Sha256::new();
    let mut bytes = 0;
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(unavailable)?;
        bytes += chunk.len() as u64;
        if bytes > size {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        hasher.update(&chunk);
        output.write_all(&chunk).await.map_err(unavailable)?;
    }
    if bytes != size || hex::encode(hasher.finalize()) != hash {
        return Err(Code::UNPROCESSABLE_ENTITY);
    }
    output.flush().await.map_err(unavailable)?;
    let mut output = output.into_inner();
    output.rewind().await.map_err(unavailable)?;
    Ok(output)
}
