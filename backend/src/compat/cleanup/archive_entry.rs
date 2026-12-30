//! Archive entries (REQ-AF-CLEANUP-015): `GET <repo>/<path>.zip!/<entry>`
//! answers the bytes of one entry of a deployed zip.
//!
//! Reached from `compat::content::content()` after the path grant and the
//! curation gate, and only once a native `HEAD` of the archive itself has
//! succeeded for the caller: that probe is the read check (visibility,
//! repository permission, path-scoped grant on the archive's path).
//! The archive is resolved through native `artifacts`; the zip is opened with
//! the ingest guards of `util::bounded_archive` (entry-count ceiling, unsafe
//! names, a capped entry read, the extraction concurrency limit).

use std::io::{Cursor, Read, Seek};

use axum::{
    body::Body,
    http::{header, Method, StatusCode},
    response::{IntoResponse, Response},
};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::bundles::store::source_file;
use crate::util::bounded_archive;

/// The separator between an archive path and an entry inside it.
const SEP: &str = "!/";

/// `(archive path, entry name)` of a path naming an entry of a zip.
pub fn split(path: &str) -> Option<(&str, &str)> {
    let (archive, entry) = path.split_once(SEP)?;
    let archive = archive.trim_start_matches('/');
    let entry = entry.trim_start_matches('/');
    let is_zip = archive.rsplit('/').next().is_some_and(|name| {
        let lower = name.to_ascii_lowercase();
        [".zip", ".jar", ".war", ".ear"]
            .iter()
            .any(|ext| lower.len() > ext.len() && lower.ends_with(ext))
    });
    (is_zip && !entry.is_empty()).then_some((archive, entry))
}

/// What reading an entry gave.
#[derive(Debug, PartialEq)]
pub enum Entry {
    Found(Vec<u8>),
    Missing,
    Refused(String),
}

/// The bytes of `entry` in the zip `reader`, read within the ingest budget.
pub fn read_entry<R: Read + Seek>(reader: R, entry: &str, cap: u64) -> Entry {
    let Ok(mut archive) = zip::ZipArchive::new(reader) else {
        return Entry::Refused("Not a zip archive".into());
    };
    if let Err(e) = bounded_archive::check_zip_entry_count(&archive) {
        return Entry::Refused(e.to_string());
    }
    if bounded_archive::is_unsafe_archive_entry_name(entry) {
        return Entry::Missing;
    }
    let Ok(file) = archive.by_name(entry) else {
        return Entry::Missing;
    };
    if file.is_dir() {
        return Entry::Missing;
    }
    match bounded_archive::read_capped(file, cap, entry) {
        Ok(bytes) => Entry::Found(bytes),
        Err(e) => Entry::Refused(e.to_string()),
    }
}

fn not_found(path: &str) -> Response {
    ArtifactoryError::new(
        StatusCode::NOT_FOUND,
        format!("Could not find resource: {path}"),
    )
    .into_response()
}

/// The answer to an entry read whose archive probe the native route
/// refused: the probe's status (its `WWW-Authenticate` challenge kept), with
/// an Artifactory error body, since a `HEAD` answer has none.
pub fn refusal(probe: Response, path: &str) -> Response {
    let status = probe.status();
    let mut out = if status == StatusCode::NOT_FOUND {
        not_found(path)
    } else {
        let reason = status.canonical_reason().unwrap_or("Forbidden");
        ArtifactoryError::new(status, reason).into_response()
    };
    if let Some(v) = probe.headers().get(header::WWW_AUTHENTICATE) {
        out.headers_mut()
            .insert(header::WWW_AUTHENTICATE, v.clone());
    }
    out
}

/// Serves `path` of repository `repo` when it names an entry of a stored
/// zip; `None` hands the request back to the regular content path.
pub async fn serve(
    state: &SharedState,
    repo: &str,
    path: &str,
    method: &Method,
) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let (archive, entry) = split(path)?;
    let file = match source_file(&state.db, repo, archive).await {
        Ok(Some(f)) => f,
        Ok(None) => return Some(not_found(path)),
        Err(e) => {
            tracing::warn!("archive entry lookup {repo}/{archive}: {e}");
            return Some(not_found(path));
        }
    };
    let cap = bounded_archive::max_ingest_decompressed_bytes();
    if file.size as u64 > cap {
        return Some(
            ArtifactoryError::new(StatusCode::BAD_REQUEST, "Archive too large to browse")
                .into_response(),
        );
    }
    // The extraction permit is held from before the archive is loaded into
    // memory, so the concurrency limit also bounds the buffered archives.
    let permit = match bounded_archive::acquire_ingest_extraction_waiting().await {
        Ok(p) => p,
        Err(e) => {
            return Some(
                ArtifactoryError::new(StatusCode::SERVICE_UNAVAILABLE, e.to_string())
                    .into_response(),
            )
        }
    };
    let bytes = match state.storage_for_repo(&file.storage) {
        Ok(storage) => match storage.get(&file.storage_key).await {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("archive entry read {repo}/{archive}: {e}");
                return Some(not_found(path));
            }
        },
        Err(e) => {
            tracing::warn!("archive entry storage {repo}: {e}");
            return Some(not_found(path));
        }
    };
    let name = entry.to_string();
    // Inflate off the async workers, still holding the permit.
    let read = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        read_entry(Cursor::new(bytes), &name, cap)
    })
    .await
    .map_err(|e| e.to_string());
    let body = match read {
        Ok(Entry::Found(b)) => b,
        Ok(Entry::Missing) => return Some(not_found(path)),
        Ok(Entry::Refused(msg)) => {
            return Some(ArtifactoryError::new(StatusCode::BAD_REQUEST, msg).into_response())
        }
        Err(e) => {
            return Some(ArtifactoryError::new(StatusCode::SERVICE_UNAVAILABLE, e).into_response())
        }
    };
    let mime = mime_guess::from_path(entry).first_or_octet_stream();
    let len = body.len();
    let body = if *method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(body)
    };
    Some(
        (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime.essence_str().to_string()),
                (header::CONTENT_LENGTH, len.to_string()),
            ],
            body,
        )
            .into_response(),
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut out);
            for (name, data) in entries {
                w.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap();
        }
        out.into_inner()
    }

    #[test]
    fn split_names_archive_and_entry() {
        assert_eq!(split("x/t.zip!/a.txt"), Some(("x/t.zip", "a.txt")));
        assert_eq!(
            split("/x/t.JAR!/META-INF/m"),
            Some(("x/t.JAR", "META-INF/m"))
        );
        assert_eq!(split("x/t.zip!/"), None);
        assert_eq!(split("x/t.zip"), None);
        assert_eq!(split("x/t.tar!/a"), None);
        assert_eq!(split("x/.zip!/a"), None);
    }

    #[test]
    fn reads_present_entry() {
        let z = zip_with(&[("a.txt", b"inner\n"), ("d/b.txt", b"b")]);
        assert_eq!(
            read_entry(Cursor::new(&z), "a.txt", 1024),
            Entry::Found(b"inner\n".to_vec())
        );
        assert_eq!(
            read_entry(Cursor::new(&z), "d/b.txt", 1024),
            Entry::Found(b"b".to_vec())
        );
    }

    #[test]
    fn missing_or_unsafe_entry_is_missing() {
        let z = zip_with(&[("a.txt", b"x")]);
        assert_eq!(
            read_entry(Cursor::new(&z), "missing.txt", 1024),
            Entry::Missing
        );
        assert_eq!(
            read_entry(Cursor::new(&z), "../a.txt", 1024),
            Entry::Missing
        );
    }

    #[test]
    fn oversized_entry_and_non_zip_are_refused() {
        let z = zip_with(&[("a.txt", b"0123456789")]);
        assert!(matches!(
            read_entry(Cursor::new(&z), "a.txt", 4),
            Entry::Refused(_)
        ));
        assert!(matches!(
            read_entry(Cursor::new(b"not a zip".to_vec()), "a.txt", 4),
            Entry::Refused(_)
        ));
    }
}
