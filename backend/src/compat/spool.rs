//! Uploads held on disk instead of in memory (#1608).
//!
//! Many publish protocols can only be answered after looking inside the
//! package (its manifest names the path it is stored under), and some send it
//! wrapped in a form or a document. The handlers therefore need the whole
//! upload at hand. [`hold`] writes it to an unlinked temporary file as it
//! arrives and hands it out as [`Bytes`] over a read-only memory map: the
//! parsers keep working on a slice, while the pages belong to the file, so
//! the kernel can drop them under memory pressure. An upload takes at most a
//! few times [`SPILL`] on the heap, and one smaller than that never touches
//! the disk.
//!
//! Passing such bytes on as one body frame would undo that: a multipart
//! parser copies each frame it is given. [`body`] and [`chunks`] hand them
//! on in [`CHUNK`]-sized slices.

use std::{
    collections::VecDeque,
    convert::Infallible,
    fs::File,
    io::{self, Read, Write},
    pin::Pin,
    task::{Context, Poll},
};

use axum::body::Body;
use bytes::{Buf, Bytes, BytesMut};
use futures::{Stream, StreamExt};

/// The heap an upload may take before it goes to disk, and the size of the
/// writes that follow.
pub(crate) const SPILL: usize = 1 << 20;
/// The largest frame [`body`] and [`chunks`] hand on.
pub(crate) const CHUNK: usize = 64 << 10;

/// Why an upload could not be held.
#[derive(Debug)]
pub(crate) enum SpoolError {
    /// More bytes than the caller allows.
    TooLarge,
    /// The sender stopped or sent a malformed stream.
    Read,
    /// The temporary file could not be written.
    Disk(io::Error),
}

/// Collects bytes on the heap up to [`SPILL`], in a temporary file beyond.
#[derive(Default)]
struct Writer {
    head: Vec<u8>,
    file: Option<File>,
}

impl Write for Writer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.head.len() + data.len() >= SPILL {
            self.spill()?;
            if data.len() >= SPILL {
                // `spill` opened the file.
                if let Some(file) = self.file.as_mut() {
                    file.write_all(data)?;
                }
                return Ok(data.len());
            }
        }
        self.head.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Writer {
    /// Moves what is on the heap to the file.
    fn spill(&mut self) -> io::Result<()> {
        let file = match self.file.as_mut() {
            Some(file) => file,
            None => self.file.insert(tempfile::tempfile()?),
        };
        file.write_all(&self.head)?;
        self.head.clear();
        Ok(())
    }

    fn finish(mut self) -> io::Result<Bytes> {
        if self.file.is_none() {
            return Ok(Bytes::from(self.head));
        }
        self.spill()?;
        let Some(file) = self.file else {
            return Ok(Bytes::new());
        };
        // SAFETY: the file was created unlinked by `tempfile`, so no other
        // process can open it by name, and this handle, its only one, is
        // dropped here without another write. Nothing can truncate or change
        // the file while the map lives.
        let map = unsafe { memmap2::Mmap::map(&file) }?;
        Ok(Bytes::from_owner(map))
    }
}

/// Runs a blocking step of the spool off the async threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, SpoolError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| SpoolError::Disk(io::Error::other(e)))?
        .map_err(SpoolError::Disk)
}

/// The whole of `stream`, at most `max` bytes.
pub(crate) async fn hold_stream<S, E>(mut stream: S, max: usize) -> Result<Bytes, SpoolError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let mut writer = Writer::default();
    let mut pending = BytesMut::new();
    let mut len = 0usize;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| SpoolError::Read)?;
        len = len.saturating_add(chunk.len());
        if len > max {
            return Err(SpoolError::TooLarge);
        }
        for part in Slices::new([chunk]) {
            pending.extend_from_slice(&part);
            if pending.len() >= SPILL {
                let full = pending.split().freeze();
                writer = blocking(move || {
                    writer.write_all(&full)?;
                    Ok(writer)
                })
                .await?;
            }
        }
    }
    if len < SPILL {
        return Ok(pending.freeze());
    }
    blocking(move || {
        writer.write_all(&pending)?;
        writer.finish()
    })
    .await
}

/// The whole of a request or response body, at most `max` bytes.
pub(crate) async fn hold(body: Body, max: usize) -> Result<Bytes, SpoolError> {
    hold_stream(body.into_data_stream(), max).await
}

/// The base64 text `encoded`, decoded. `None` when it is not valid base64, or
/// (logged) when the result could not be written. Blocking.
pub(crate) fn decode_base64(encoded: impl Read) -> Option<Bytes> {
    let engine = &base64::engine::general_purpose::STANDARD;
    let mut decoder = base64::read::DecoderReader::new(encoded, engine);
    let mut writer = Writer::default();
    io::copy(&mut decoder, &mut writer)
        .and_then(|_| writer.finish())
        .inspect_err(|e| {
            if e.kind() != io::ErrorKind::InvalidData {
                tracing::error!(error = %e, "decoded content could not be written to temporary storage");
            }
        })
        .ok()
}

/// A reader that leaves out ASCII whitespace.
pub(crate) struct Compact<R>(pub R);

impl<R: Read> Read for Compact<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.0.read(buf)?;
            if n == 0 {
                return Ok(0);
            }
            let mut kept = 0;
            for i in 0..n {
                if !buf[i].is_ascii_whitespace() {
                    buf[kept] = buf[i];
                    kept += 1;
                }
            }
            // A read of nothing but whitespace is not the end.
            if kept > 0 || buf.is_empty() {
                return Ok(kept);
            }
        }
    }
}

/// The first part named `name` of the multipart form `form`, which
/// `content_type` describes. `None` when there is none or the form is
/// malformed.
pub(crate) async fn form_file(content_type: &str, form: Bytes, name: &str) -> Option<Bytes> {
    let max = form.len();
    let mut form = multipart(content_type, form)?;
    loop {
        let field = form.next_field().await.ok()??;
        if field.name() == Some(name) {
            return hold_stream(field, max).await.ok();
        }
    }
}

/// A parser for the multipart form `form`, fed in small slices.
pub(crate) fn multipart(content_type: &str, form: Bytes) -> Option<multer::Multipart<'static>> {
    let boundary = multer::parse_boundary(content_type).ok()?;
    Some(multer::Multipart::new(chunks(form), boundary))
}

/// Pieces of content cut into slices of at most [`CHUNK`] bytes.
struct Slices(VecDeque<Bytes>);

impl Slices {
    fn new(pieces: impl IntoIterator<Item = Bytes>) -> Self {
        Self(pieces.into_iter().filter(|p| !p.is_empty()).collect())
    }
}

impl Iterator for Slices {
    type Item = Bytes;

    fn next(&mut self) -> Option<Bytes> {
        let piece = self.0.front_mut()?;
        let slice = piece.split_to(piece.len().min(CHUNK));
        if !piece.has_remaining() {
            self.0.pop_front();
        }
        Some(slice)
    }
}

impl http_body::Body for Slices {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, Infallible>>> {
        Poll::Ready(self.get_mut().next().map(|b| Ok(http_body::Frame::data(b))))
    }

    fn is_end_stream(&self) -> bool {
        self.0.is_empty()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::SizeHint::with_exact(self.0.iter().map(|p| p.len() as u64).sum())
    }
}

/// `bytes` as a stream of small slices.
pub(crate) fn chunks(bytes: Bytes) -> impl Stream<Item = Result<Bytes, Infallible>> + Send {
    futures::stream::iter(Slices::new([bytes]).map(Ok))
}

/// `bytes` as a body of small frames with a known length.
pub(crate) fn body(bytes: Bytes) -> Body {
    body_of([bytes])
}

/// `pieces` one after the other as one body, without joining them.
pub(crate) fn body_of(pieces: impl IntoIterator<Item = Bytes>) -> Body {
    Body::new(Slices::new(pieces))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use http_body_util::BodyExt;

    fn content(len: usize) -> Bytes {
        (0..len).map(|i| (i % 251) as u8).collect::<Vec<_>>().into()
    }

    async fn joined(body: Body) -> Bytes {
        body.collect().await.unwrap().to_bytes()
    }

    #[tokio::test]
    async fn uploads_come_back_unchanged_on_both_sides_of_the_spill() {
        for len in [0, 1, CHUNK, SPILL - 1, SPILL, SPILL + 1, 3 * SPILL + 7] {
            let sent = content(len);
            let held = hold(body(sent.clone()), len).await.unwrap();
            assert!(held == sent, "{len}");
            // One large frame, as an in-process caller may send it.
            let held = hold(Body::from(sent.clone()), len).await.unwrap();
            assert!(held == sent, "{len} in one frame");
        }
    }

    #[test]
    fn a_large_upload_leaves_the_heap() {
        let mut writer = Writer::default();
        for _ in 0..40 {
            writer.write_all(&content(100_000)).unwrap();
            assert!(writer.head.len() <= SPILL && writer.head.capacity() <= 2 * SPILL);
        }
        assert!(writer.file.is_some());
        assert_eq!(writer.finish().unwrap().len(), 4_000_000);
    }

    #[tokio::test]
    async fn the_limit_counts_every_byte() {
        for max in [10, 2 * SPILL] {
            assert_eq!(hold(body(content(max)), max).await.unwrap().len(), max);
            assert!(matches!(
                hold(body(content(max + 1)), max).await,
                Err(SpoolError::TooLarge)
            ));
        }
    }

    #[tokio::test]
    async fn a_broken_stream_is_refused() {
        let broken = futures::stream::iter([Ok(content(5)), Err(io::Error::other("gone"))]);
        assert!(matches!(
            hold(Body::from_stream(broken), 100).await,
            Err(SpoolError::Read)
        ));
    }

    #[tokio::test]
    async fn bodies_know_their_length_and_have_small_frames() {
        use http_body::Body as _;
        let pieces = [content(3), Bytes::new(), content(CHUNK + 1)];
        let mut sent = body_of(pieces.clone());
        assert_eq!(sent.size_hint().exact(), Some(CHUNK as u64 + 4));
        let mut got = Vec::new();
        while let Some(frame) = sent.frame().await {
            let data = frame.unwrap().into_data().unwrap();
            assert!(data.len() <= CHUNK);
            got.extend_from_slice(&data);
        }
        assert!(got == pieces.concat());
        assert!(joined(body(Bytes::new())).await.is_empty());
    }

    #[test]
    fn base64_is_decoded_with_and_without_line_breaks() {
        let plain = content(2 * SPILL + 5);
        let text = base64::engine::general_purpose::STANDARD.encode(&plain);
        assert!(decode_base64(text.as_bytes()).unwrap() == plain);
        let lines: Vec<u8> = text
            .as_bytes()
            .chunks(76)
            .flat_map(|l| l.iter().copied().chain(*b"\r\n"))
            .collect();
        assert!(decode_base64(Compact(&lines[..])).unwrap() == plain);
        assert!(decode_base64(&lines[..]).is_none());
        for bad in ["!!", "aGk", "a==="] {
            assert!(decode_base64(bad.as_bytes()).is_none(), "{bad}");
        }
        assert_eq!(decode_base64(&b""[..]).as_deref(), Some(&b""[..]));
    }

    #[tokio::test]
    async fn a_form_part_is_found_by_name() {
        let file = content(SPILL + 9);
        let mut form =
            b"--B\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nx\r\n--B\r\nContent-Disposition: \
              form-data; name=\"file\"; filename=\"f\"\r\n\r\n"
                .to_vec();
        form.extend_from_slice(&file);
        form.extend_from_slice(b"\r\n--B--\r\n");
        let form = Bytes::from(form);
        let kind = "multipart/form-data; boundary=B";
        assert!(form_file(kind, form.clone(), "file").await.unwrap() == file);
        assert_eq!(
            form_file(kind, form.clone(), "a").await.as_deref(),
            Some(&b"x"[..])
        );
        assert!(form_file(kind, form.clone(), "zz").await.is_none());
        assert!(form_file("text/plain", form, "file").await.is_none());
    }
}
