//! Staging of an image layer that a replication peer sends.
//!
//! A layer can take hours over a site-to-site link, and the link can drop. The
//! part that arrived stays in the upload staging directory under a name derived
//! from the repository and the digest. The sender asks how much there is (the
//! [`BLOB_RECEIVED_HEADER`] of a "do you hold this" answer) and goes on from
//! that byte. Nothing is trusted because of where it came from: the caller
//! compares the digest of the whole layer before it stores anything, and a
//! part that does not add up is deleted. A part nobody finishes is removed by
//! the hourly sweep of staging files older than 24 hours.
//!
//! The file is locked while a request writes to it. A second request for the
//! same layer stages its own copy, as every upload did before.

use super::incus::temp_upload_path;
use super::oci_v2::oci_error;
use super::proxy_helpers::{self, StagedUpload};
use crate::api::SharedState;
use crate::services::peer_transfer::BLOB_RECEIVED_HEADER;
use axum::http::{header::CONTENT_RANGE, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

/// A layer that arrived completely. Dropping it deletes the staged file.
pub(super) struct ReceivedBlob {
    pub(super) staged: StagedUpload,
    pub(super) sha256: String,
    /// Holds the lock on the staged file until it is stored or deleted.
    _claim: Option<File>,
}

impl ReceivedBlob {
    /// Leave the staged file for the sender's next attempt.
    pub(super) fn keep(self) {
        self.staged.keep();
    }
}

/// Where the part of `digest` that arrived for this repository is kept.
fn partial_path(storage_path: &str, repo_id: Uuid, digest: &str) -> PathBuf {
    let name = Sha256::new()
        .chain_update(repo_id.as_bytes())
        .chain_update(digest.to_ascii_lowercase())
        .finalize();
    let mut id = [0u8; 16];
    id.copy_from_slice(&name[..16]);
    temp_upload_path(storage_path, &Uuid::from_bytes(id))
}

/// `404`, with how many bytes of the layer are here already.
pub(super) async fn not_held(state: &SharedState, repo_id: Uuid, digest: &str) -> Response {
    let path = partial_path(&state.config.storage_path, repo_id, digest);
    let received = blocking(move || Ok(received_bytes(&path)))
        .await
        .unwrap_or(0);
    (
        StatusCode::NOT_FOUND,
        [(BLOB_RECEIVED_HEADER, received.to_string())],
    )
        .into_response()
}

/// The bytes of a part no request is writing to.
fn received_bytes(path: &Path) -> u64 {
    let Ok(file) = File::open(path) else {
        return 0;
    };
    if file.try_lock_shared().is_err() {
        return 0;
    }
    file.metadata().map_or(0, |m| m.len())
}

/// The first byte this request carries: 0 without a `Content-Range`. The range
/// has to run to the end of the layer.
#[allow(clippy::result_large_err)]
pub(super) fn first_byte(headers: &HeaderMap) -> Result<u64, Response> {
    let Some(value) = headers.get(CONTENT_RANGE) else {
        return Ok(0);
    };
    value
        .to_str()
        .ok()
        .and_then(parse_tail_range)
        .ok_or_else(|| {
            oci_error(
                StatusCode::BAD_REQUEST,
                "BLOB_UPLOAD_INVALID",
                "Content-Range must be 'bytes <first>-<last>/<size>' and end at the last byte",
            )
        })
}

fn parse_tail_range(value: &str) -> Option<u64> {
    let (range, size) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = range.split_once('-')?;
    let (first, last, size): (u64, u64, u64) =
        (first.parse().ok()?, last.parse().ok()?, size.parse().ok()?);
    (first <= last && last.checked_add(1) == Some(size)).then_some(first)
}

/// Stage the bytes of `digest` from byte `from` on, behind what arrived before.
#[allow(clippy::result_large_err)]
pub(super) async fn receive<S, E>(
    state: &SharedState,
    repo_id: Uuid,
    digest: &str,
    from: u64,
    stream: S,
) -> Result<ReceivedBlob, Response>
where
    S: Stream<Item = Result<Bytes, E>>,
    E: std::error::Error + 'static,
{
    let path = partial_path(&state.config.storage_path, repo_id, digest);
    let claimed = {
        let path = path.clone();
        blocking(move || claim(&path, from))
            .await
            .map_err(|e| proxy_helpers::spool_error("Staging file", &e))?
    };
    match claimed {
        Claim::Ours(file) => {
            append(path, file, from, state.config.max_upload_size_bytes, stream).await
        }
        Claim::Busy if from == 0 => stage_separately(state, stream).await,
        Claim::Busy | Claim::Short => Err(oci_error(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "BLOB_UPLOAD_INVALID",
            "the bytes before this range are not here",
        )),
    }
}

/// Check a complete stream without overwriting an interrupted network upload.
pub(super) async fn stage_separately<S, E>(
    state: &SharedState,
    stream: S,
) -> Result<ReceivedBlob, Response>
where
    S: Stream<Item = Result<Bytes, E>>,
    E: std::error::Error + 'static,
{
    let (staged, digests) = proxy_helpers::stage_stream_content_addressed(state, stream).await?;
    Ok(ReceivedBlob {
        staged,
        sha256: digests.sha256,
        _claim: None,
    })
}

enum Claim {
    /// Locked, cut to the requested offset and positioned there.
    Ours(File),
    /// Another request has it, or this filesystem cannot lock.
    Busy,
    /// Fewer bytes are here than the request continues from.
    Short,
}

fn claim(path: &Path, from: u64) -> std::io::Result<Claim> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let opened = OpenOptions::new()
        .read(true)
        .write(true)
        .create(from == 0)
        .truncate(false)
        .open(path);
    let mut file = match opened {
        Err(e) if from > 0 && e.kind() == std::io::ErrorKind::NotFound => return Ok(Claim::Short),
        opened => opened?,
    };
    if file.try_lock().is_err() {
        return Ok(Claim::Busy);
    }
    if file.metadata()?.len() < from {
        return Ok(Claim::Short);
    }
    file.set_len(from)?;
    file.seek(SeekFrom::Start(from))?;
    Ok(Claim::Ours(file))
}

/// Write the body to the claimed file. A broken connection leaves what arrived
/// for the next attempt; any other failure deletes it.
#[allow(clippy::result_large_err)]
async fn append<S, E>(
    path: PathBuf,
    file: File,
    from: u64,
    max: u64,
    stream: S,
) -> Result<ReceivedBlob, Response>
where
    S: Stream<Item = Result<Bytes, E>>,
    E: std::error::Error + 'static,
{
    let failed = |label: &'static str, e: std::io::Error| {
        let _ = std::fs::remove_file(&path);
        proxy_helpers::spool_error(label, &e)
    };
    // A clone shares the lock, which lasts until the last one is closed.
    let lock = file.try_clone().map_err(|e| failed("Staging file", e))?;
    let mut file = tokio::fs::File::from_std(file);
    // The first bytes of a continued layer are hashed with the rest at the
    // end, so the sender is not kept waiting for that before it can send.
    let mut hasher = (from == 0).then(Sha256::new);
    let mut written = from;

    tokio::pin!(stream);
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(e) => {
                let _ = file.flush().await;
                return Err(proxy_helpers::upload_body_error_response(&e, written, max));
            }
        };
        written = written.saturating_add(chunk.len() as u64);
        if max != 0 && written > max {
            let _ = std::fs::remove_file(&path);
            return Err(proxy_helpers::upload_too_large_response(max));
        }
        if let Some(hasher) = &mut hasher {
            hasher.update(&chunk);
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| failed("Staging write", e))?;
    }
    file.flush().await.map_err(|e| failed("Staging flush", e))?;
    file.sync_all()
        .await
        .map_err(|e| failed("Staging sync", e))?;

    let sha256 = match hasher {
        Some(hasher) => format!("{:x}", hasher.finalize()),
        None => {
            let path = path.clone();
            blocking(move || sha256_of(&path))
                .await
                .map_err(|e| failed("Staging read", e))?
        }
    };
    Ok(ReceivedBlob {
        staged: StagedUpload::at(path.clone(), written as i64),
        sha256,
        _claim: Some(lock),
    })
}

fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(format!("{:x}", hasher.finalize())),
            n => hasher.update(&buffer[..n]),
        }
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e)))
}

#[cfg(ak_test_shard = "handlers-1")]
#[cfg(test)]
mod tests {
    use super::*;

    const DATA: &[u8] = b"0123456789";

    fn body(parts: Vec<Result<&'static [u8], ()>>) -> impl Stream<Item = std::io::Result<Bytes>> {
        futures::stream::iter(parts.into_iter().map(|part| {
            part.map(Bytes::from_static)
                .map_err(|()| std::io::ErrorKind::ConnectionReset.into())
        }))
    }

    async fn stage(
        path: &Path,
        from: u64,
        max: u64,
        parts: Vec<Result<&'static [u8], ()>>,
    ) -> Result<ReceivedBlob, StatusCode> {
        let Claim::Ours(file) = claim(path, from).unwrap() else {
            panic!("the file is free and long enough");
        };
        append(path.to_path_buf(), file, from, max, body(parts))
            .await
            .map_err(|response| response.status())
    }

    #[test]
    fn a_range_must_run_to_the_end_of_the_layer() {
        assert_eq!(parse_tail_range("bytes 0-9/10"), Some(0));
        assert_eq!(parse_tail_range("bytes 9-9/10"), Some(9));
        for refused in [
            "bytes 0-8/10",
            "bytes 9-8/9",
            "bytes 0-9/*",
            "bytes 0-18446744073709551615/0",
            "0-9/10",
            "",
        ] {
            assert_eq!(parse_tail_range(refused), None, "{refused}");
        }
        assert_eq!(first_byte(&HeaderMap::new()).unwrap(), 0);
    }

    #[test]
    fn a_part_belongs_to_one_repository_and_digest() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let path = partial_path("/data", a, "sha256:ab");
        assert_eq!(path, partial_path("/data", a, "sha256:AB"));
        assert_ne!(path, partial_path("/data", b, "sha256:ab"));
        assert_ne!(path, partial_path("/data", a, "sha256:cd"));
        // The hourly sweep recognises it.
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(crate::api::handlers::incus::is_staging_file(name));
    }

    #[tokio::test]
    async fn a_cut_transfer_keeps_what_arrived_and_continues() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("incoming/part");
        assert_eq!(received_bytes(&path), 0);

        let cut = stage(&path, 0, 0, vec![Ok(&DATA[..4]), Ok(&DATA[4..6]), Err(())]).await;
        assert!(cut.is_err());
        assert_eq!(received_bytes(&path), 6);

        // The sender may go back a little; what it sends then counts.
        let whole = stage(&path, 5, 0, vec![Ok(&DATA[5..])]).await.unwrap();
        assert_eq!(whole.staged.size_bytes(), 10);
        assert_eq!(whole.sha256, format!("{:x}", Sha256::digest(DATA)));
        assert_eq!(std::fs::read(whole.staged.path()).unwrap(), DATA);

        // Kept when it could not be stored, deleted otherwise.
        whole.keep();
        assert_eq!(received_bytes(&path), 10);
        drop(stage(&path, 9, 0, vec![Ok(&DATA[9..])]).await.unwrap());
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn a_layer_over_the_size_limit_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("part");
        let refused = stage(&path, 0, 8, vec![Ok(&DATA[..6]), Ok(&DATA[6..])]).await;
        assert_eq!(refused.err(), Some(StatusCode::PAYLOAD_TOO_LARGE));
        assert!(!path.exists());
    }

    /// While one request writes, another neither continues nor truncates it,
    /// and the sender is told nothing is here.
    #[tokio::test]
    async fn a_part_being_written_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("part");
        assert!(matches!(claim(&path, 1).unwrap(), Claim::Short));
        assert!(!path.exists());

        let whole = stage(&path, 0, 0, vec![Ok(DATA)]).await.unwrap();
        for from in [0, 5] {
            assert!(matches!(claim(&path, from).unwrap(), Claim::Busy));
        }
        assert_eq!(received_bytes(&path), 0);
        whole.keep();
        assert!(matches!(claim(&path, 11).unwrap(), Claim::Short));
        assert_eq!(received_bytes(&path), 10);
    }
}
