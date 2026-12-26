//! Byte transport of the peer sync worker: bounded-memory object bodies, a
//! per-peer bandwidth cap, and a stall watchdog.
//!
//! An image layer can be tens of gigabytes. Reading it into memory to send it,
//! under one fixed request timeout, fails twice: the process runs out of memory
//! and a slow link runs out of time. [`object_body`] reads the object in ranges
//! while it sends, so one transfer holds a few megabytes, and [`send_watched`]
//! ends a request only when no byte has moved for a while, however long the
//! whole object takes.

use super::transfer_board::Watch;
use crate::storage::StorageBackend;
use bytes::Bytes;
use futures::stream::{Stream, StreamExt};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

/// How many bytes of a layer the peer has from an interrupted transfer, on its
/// "not held" answer. A peer from before this existed does not send it, and
/// gets the whole layer.
pub(crate) const BLOB_RECEIVED_HEADER: &str = "x-artifact-keeper-blob-received";

/// Cache offer on a missing blob and explicit acceptance on an empty PUT.
pub(crate) const BLOB_CACHE_HEADER: &str = "x-arsenal-cached-blob-size";

/// Opt-in to package cache reuse. Only a reply with the expected SHA-256
/// acknowledges the cached bytes.
pub(crate) const PACKAGE_CACHE_HEADER: &str = "x-arsenal-package-cache";

/// Bytes read from storage per range request.
const READ_PIECE_BYTES: u64 = 8 * 1024 * 1024;
/// Range reads in flight for one object: the piece being sent and the next.
const READ_AHEAD: usize = 2;
/// Bytes handed to the connection at a time, the grain of the bandwidth cap.
const SEND_FRAME_BYTES: usize = 256 * 1024;
/// Attempts per range read before the transfer fails.
const READ_ATTEMPTS: u32 = 3;
/// How long an upload may go without a byte moving before it is ended.
const STALL_TIMEOUT: Duration = Duration::from_secs(300);
/// How long the peer may take to answer once it has the whole body: it still
/// has to hash the object and write it to its own storage.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(1800);
/// Request timeout of a watched upload. The watchdog is the real limit; this
/// only replaces the client's default, which would end a large layer midway.
const WATCHED_REQUEST_TIMEOUT: Duration = Duration::from_secs(24 * 3600);

// ── Bandwidth cap ───────────────────────────────────────────────────────────

/// Paces everything this process sends to one peer to its
/// `max_bandwidth_bps`. All of the peer's transfers share it, so the cap holds
/// for the peer and not per transfer. Each replica paces only its own traffic.
pub(crate) struct PeerPacer {
    /// Bits per second; 0 is unlimited.
    bits_per_sec: AtomicI64,
    /// When the link is free for the next frame.
    free_at: Mutex<Option<Instant>>,
}

impl PeerPacer {
    fn new() -> Self {
        Self {
            bits_per_sec: AtomicI64::new(0),
            free_at: Mutex::new(None),
        }
    }

    /// Set the cap. `None`, zero and negative values are unlimited. Transfers
    /// already running follow the new value from their next frame on.
    pub(crate) fn set_limit(&self, max_bandwidth_bps: Option<i64>) {
        self.bits_per_sec
            .store(max_bandwidth_bps.unwrap_or(0).max(0), Ordering::Relaxed);
    }

    /// Reserve the link for `bytes` and return when they may be sent.
    fn reserve(&self, bytes: u64, now: Instant) -> Instant {
        let rate = self.bits_per_sec.load(Ordering::Relaxed);
        if rate <= 0 {
            return now;
        }
        let mut free_at = self.free_at.lock().unwrap_or_else(|e| e.into_inner());
        let start = free_at.map_or(now, |t| t.max(now));
        *free_at = Some(start + send_time(bytes, rate));
        start
    }

    /// Wait until `bytes` may be sent under the cap.
    pub(crate) async fn admit(&self, bytes: u64) {
        let now = Instant::now();
        let start = self.reserve(bytes, now);
        if start > now {
            tokio::time::sleep_until(start).await;
        }
    }
}

/// How long `bytes` occupy a link of `bits_per_sec` (> 0).
fn send_time(bytes: u64, bits_per_sec: i64) -> Duration {
    Duration::from_secs_f64(bytes as f64 * 8.0 / bits_per_sec as f64)
}

/// The pacer every transfer to `peer_id` shares.
pub(crate) fn pacer_for(peer_id: Uuid) -> Arc<PeerPacer> {
    static PACERS: LazyLock<Mutex<HashMap<Uuid, Arc<PeerPacer>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    PACERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(peer_id)
        .or_insert_with(|| Arc::new(PeerPacer::new()))
        .clone()
}

// ── One sender per object ───────────────────────────────────────────────────

/// Wait until no other transfer of this process is sending the object `key`
/// names, and hold that place until the guard is dropped.
///
/// CI pushes one image under two tags at once (the commit and `latest`). Both
/// tasks would ask the peer for the same layer, both hear "no", and both send
/// it. With this the second asks after the first is done, and skips it.
/// `keep_alive` runs every `keep_alive_every` during the wait, which lasts as
/// long as the other transfer does.
pub(crate) async fn sole_sender<F, Fut>(
    key: String,
    keep_alive_every: Duration,
    keep_alive: F,
) -> tokio::sync::OwnedMutexGuard<()>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    static SENDING: LazyLock<Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let place = {
        let mut sending = SENDING.lock().unwrap_or_else(|e| e.into_inner());
        sending.retain(|_, place| place.strong_count() > 0);
        match sending.get(&key).and_then(Weak::upgrade) {
            Some(place) => place,
            None => {
                let place = Arc::new(tokio::sync::Mutex::new(()));
                sending.insert(key, Arc::downgrade(&place));
                place
            }
        }
    };
    let turn = place.lock_owned();
    tokio::pin!(turn);
    let every = keep_alive_every.max(Duration::from_secs(1));
    loop {
        match tokio::time::timeout(every, &mut turn).await {
            Ok(guard) => return guard,
            Err(_) => keep_alive().await,
        }
    }
}

// ── Object bodies ───────────────────────────────────────────────────────────

/// Progress of one upload, shared by its body and its watchdog.
pub(crate) struct Progress {
    started: Instant,
    /// Milliseconds after `started` at which a byte last moved.
    moved_at_ms: AtomicU64,
    body_sent: AtomicBool,
    /// Why the object could not be read, when that is what ended the upload.
    read_failure: Mutex<Option<String>>,
    /// The transfer this upload belongs to, on the board.
    watch: Option<Arc<Watch>>,
}

impl Progress {
    pub(crate) fn new(watch: Option<Arc<Watch>>) -> Arc<Self> {
        Arc::new(Self {
            started: Instant::now(),
            moved_at_ms: AtomicU64::new(0),
            body_sent: AtomicBool::new(false),
            read_failure: Mutex::new(None),
            watch,
        })
    }

    /// An empty request starts directly in the peer's hash-and-store phase.
    pub(crate) fn waiting_for_peer() -> Arc<Self> {
        let progress = Self::new(None);
        progress.body_sent.store(true, Ordering::Relaxed);
        progress
    }

    /// The storage error that cut the body short, if one did. The connection
    /// only shows an aborted request, which reads like the peer's fault.
    pub(crate) fn read_failure(&self) -> Option<String> {
        self.read_failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn moved(&self) {
        self.moved_at_ms
            .store(self.started.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    /// Why the upload should be ended, if it should.
    fn verdict(&self) -> Option<String> {
        let idle = self.started.elapsed().saturating_sub(Duration::from_millis(
            self.moved_at_ms.load(Ordering::Relaxed),
        ));
        if self.body_sent.load(Ordering::Relaxed) {
            (idle >= ANSWER_TIMEOUT).then(|| {
                format!(
                    "the peer did not answer within {}s of receiving the content",
                    ANSWER_TIMEOUT.as_secs()
                )
            })
        } else {
            (idle >= STALL_TIMEOUT).then(|| format!("no progress for {}s", STALL_TIMEOUT.as_secs()))
        }
    }
}

/// The `(offset, length)` ranges an object of `size` bytes is read in, from
/// byte `from` on.
fn read_ranges(from: u64, size: u64, piece: u64) -> impl Iterator<Item = (u64, usize)> {
    (0..size.saturating_sub(from).div_ceil(piece)).map(move |i| {
        let offset = from + i * piece;
        (offset, piece.min(size - offset) as usize)
    })
}

async fn read_range(
    storage: &dyn StorageBackend,
    key: &str,
    offset: u64,
    length: usize,
) -> Result<Bytes, std::io::Error> {
    let mut attempt = 1;
    loop {
        let failure = match storage.get_range(key, offset, length).await {
            Ok(bytes) if bytes.len() == length => return Ok(bytes),
            Ok(bytes) => format!("got {} of {length} bytes", bytes.len()),
            Err(e) => e.to_string(),
        };
        if attempt >= READ_ATTEMPTS {
            return Err(std::io::Error::other(format!(
                "Failed to read '{key}' at offset {offset}: {failure}"
            )));
        }
        tokio::time::sleep(Duration::from_millis(500) * attempt).await;
        attempt += 1;
    }
}

/// The bytes of a stored object from `from` on as a request body: read in
/// ranges, at most [`READ_AHEAD`] pieces in memory, sent no faster than `pacer`
/// allows.
pub(crate) fn object_body(
    storage: Arc<dyn StorageBackend>,
    key: String,
    from: u64,
    size: u64,
    pacer: Arc<PeerPacer>,
    progress: Arc<Progress>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static {
    async_stream::try_stream! {
        let mut pieces = futures::stream::iter(read_ranges(from, size, READ_PIECE_BYTES))
            .map(|(offset, length)| {
                let (storage, key) = (storage.clone(), key.clone());
                async move { read_range(storage.as_ref(), &key, offset, length).await }
            })
            .buffered(READ_AHEAD);
        while let Some(piece) = pieces.next().await {
            let mut piece = piece.inspect_err(|e| {
                *progress.read_failure.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some(e.to_string());
            })?;
            while !piece.is_empty() {
                let frame = piece.split_to(piece.len().min(SEND_FRAME_BYTES));
                // Waiting for the cap is not a stall.
                progress.moved();
                pacer.admit(frame.len() as u64).await;
                progress.moved();
                if let Some(watch) = &progress.watch {
                    watch.moved(frame.len() as u64);
                }
                yield frame;
            }
        }
        progress.moved();
        progress.body_sent.store(true, Ordering::Relaxed);
    }
}

/// Send an upload whose body reports to `progress`, for as long as bytes keep
/// moving. `keep_alive` runs every `keep_alive_every` while it is in flight, so
/// the caller can hold on to its claim during a transfer of hours.
pub(crate) async fn send_watched<F, Fut>(
    request: reqwest::RequestBuilder,
    progress: &Progress,
    keep_alive_every: Duration,
    keep_alive: F,
) -> Result<reqwest::Response, String>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let send = request.timeout(WATCHED_REQUEST_TIMEOUT).send();
    tokio::pin!(send);
    let every = keep_alive_every.max(Duration::from_secs(1));
    let mut beat = tokio::time::interval_at(Instant::now() + every, every);
    loop {
        tokio::select! {
            result = &mut send => return result.map_err(|e| format!("HTTP request failed: {e}")),
            _ = beat.tick() => {
                if let Some(reason) = progress.verdict() {
                    return Err(format!("HTTP request failed: {reason}"));
                }
                keep_alive().await;
            }
        }
    }
}

#[cfg(ak_test_shard = "services-1")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::filesystem::FilesystemStorage;

    async fn collect(
        body: impl Stream<Item = Result<Bytes, std::io::Error>>,
    ) -> Result<Vec<u8>, std::io::Error> {
        let mut out = Vec::new();
        futures::pin_mut!(body);
        while let Some(frame) = body.next().await {
            let frame = frame?;
            assert!(frame.len() <= SEND_FRAME_BYTES, "frames stay small");
            out.extend_from_slice(&frame);
        }
        Ok(out)
    }

    #[test]
    fn read_ranges_cover_the_object_exactly_once() {
        let ranges = |from, size| read_ranges(from, size, 4).collect::<Vec<_>>();
        assert!(ranges(0, 0).is_empty());
        assert_eq!(ranges(0, 3), vec![(0, 3)]);
        assert_eq!(ranges(0, 8), vec![(0, 4), (4, 4)]);
        assert_eq!(ranges(0, 9), vec![(0, 4), (4, 4), (8, 1)]);
        assert_eq!(ranges(3, 9), vec![(3, 4), (7, 2)]);
        assert_eq!(ranges(8, 9), vec![(8, 1)]);
        assert!(ranges(9, 9).is_empty());
    }

    /// The second sender of an object waits for the first and keeps its claim
    /// alive meanwhile; another object is not held up.
    #[tokio::test(start_paused = true)]
    async fn one_object_has_one_sender_at_a_time() {
        let every = Duration::from_secs(10);
        let beats = AtomicU64::new(0);
        let beat = || async {
            beats.fetch_add(1, Ordering::Relaxed);
        };
        let key = || format!("{}/layer", Uuid::nil());
        let first = sole_sender(key(), every, beat).await;
        let other = sole_sender("another layer".into(), every, beat).await;
        assert_eq!(beats.load(Ordering::Relaxed), 0);

        let second = sole_sender(key(), every, beat);
        tokio::pin!(second);
        let waited = tokio::time::timeout(Duration::from_secs(35), &mut second).await;
        assert!(waited.is_err(), "the first is still sending");
        assert_eq!(beats.load(Ordering::Relaxed), 3);

        drop(first);
        let second = second.await;
        drop((second, other));
        sole_sender(key(), every, beat).await;
        assert_eq!(beats.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn send_time_is_bits_over_rate() {
        assert_eq!(send_time(1_000_000, 8_000_000), Duration::from_secs(1));
        assert_eq!(send_time(0, 8), Duration::ZERO);
    }

    #[test]
    fn an_unlimited_pacer_never_waits() {
        let pacer = PeerPacer::new();
        let now = Instant::now();
        for limit in [None, Some(0), Some(-5)] {
            pacer.set_limit(limit);
            assert_eq!(pacer.reserve(u64::MAX / 16, now), now, "{limit:?}");
        }
    }

    /// Two transfers to one peer share the link: the second one's frame starts
    /// when the first one's is through.
    #[test]
    fn a_capped_pacer_queues_frames_behind_each_other() {
        let pacer = PeerPacer::new();
        pacer.set_limit(Some(8_000));
        let now = Instant::now();
        assert_eq!(pacer.reserve(1_000, now), now);
        assert_eq!(pacer.reserve(500, now), now + Duration::from_secs(1));
        // An idle link does not save up a burst.
        let later = now + Duration::from_secs(60);
        assert_eq!(pacer.reserve(1_000, later), later);
    }

    #[test]
    fn one_peer_has_one_pacer() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        assert!(Arc::ptr_eq(&pacer_for(a), &pacer_for(a)));
        assert!(!Arc::ptr_eq(&pacer_for(a), &pacer_for(b)));
    }

    #[tokio::test]
    async fn object_body_streams_the_stored_bytes_across_pieces() {
        let dir = tempfile::tempdir().unwrap();
        let storage = FilesystemStorage::new(dir.path().to_str().unwrap());
        let size = READ_PIECE_BYTES as usize + SEND_FRAME_BYTES + 7;
        let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        storage
            .put("oci-blobs/x", Bytes::from(bytes.clone()))
            .await
            .unwrap();
        let storage: Arc<dyn StorageBackend> = Arc::new(storage);
        for from in [0, 5, size - 1] {
            let progress = Progress::new(None);
            let body = object_body(
                storage.clone(),
                "oci-blobs/x".to_string(),
                from as u64,
                size as u64,
                Arc::new(PeerPacer::new()),
                progress.clone(),
            );

            assert!(
                collect(body).await.unwrap() == bytes[from..],
                "same bytes, in order, from {from}"
            );
            assert!(progress.body_sent.load(Ordering::Relaxed));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn object_body_fails_when_the_object_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let progress = Progress::new(None);
        let body = object_body(
            Arc::new(FilesystemStorage::new(dir.path().to_str().unwrap())),
            "oci-blobs/gone".to_string(),
            0,
            10,
            Arc::new(PeerPacer::new()),
            progress.clone(),
        );
        let error = collect(body).await.unwrap_err().to_string();
        assert!(error.contains("oci-blobs/gone"), "{error}");
        assert!(!progress.body_sent.load(Ordering::Relaxed));
        assert_eq!(progress.read_failure(), Some(error));
    }

    #[tokio::test(start_paused = true)]
    async fn an_upload_is_ended_for_stalling_not_for_taking_long() {
        let progress = Progress::new(None);
        for _ in 0..100 {
            tokio::time::advance(STALL_TIMEOUT - Duration::from_secs(1)).await;
            assert_eq!(progress.verdict(), None);
            progress.moved();
        }
        tokio::time::advance(STALL_TIMEOUT).await;
        assert!(progress.verdict().unwrap().contains("no progress"));

        // With the body delivered the peer gets time to store it.
        progress.body_sent.store(true, Ordering::Relaxed);
        assert_eq!(progress.verdict(), None);
        tokio::time::advance(ANSWER_TIMEOUT).await;
        assert!(progress.verdict().unwrap().contains("did not answer"));
    }

    #[tokio::test]
    async fn send_watched_keeps_the_claim_alive_while_the_peer_works() {
        use wiremock::{matchers::any, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(201).set_delay(Duration::from_millis(2_500)))
            .mount(&server)
            .await;
        let beats = AtomicU64::new(0);
        let response = send_watched(
            reqwest::Client::new().put(server.uri()).body("x"),
            &Progress::new(None),
            Duration::from_secs(1),
            || async {
                beats.fetch_add(1, Ordering::Relaxed);
            },
        )
        .await
        .unwrap();
        assert_eq!(response.status().as_u16(), 201);
        assert!(beats.load(Ordering::Relaxed) >= 2);
    }
}
