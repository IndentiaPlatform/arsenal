//! What this process is sending to and receiving from its peers right now, and
//! how much of both in the last quarter of an hour.
//!
//! The database knows a transfer as a task that is queued, running or done.
//! This holds what is in between: how far a layer is, how fast it goes, and
//! where it went on after a connection dropped. It lives in memory, so it
//! costs a transfer nothing, starts empty after a restart, and covers this
//! process only.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use tokio::time::Instant;
use utoipa::ToSchema;
use uuid::Uuid;

/// What a sender says about the object in a replication request: its own name,
/// the repository and what the object belongs to. For display only.
pub(crate) const TRANSFER_HEADER: &str = "x-artifact-keeper-transfer";

/// Length of one step of the history.
pub(crate) const STEP: Duration = Duration::from_secs(10);
/// Steps of history that are kept: 15 minutes.
const STEPS: usize = 90;
/// How long an interrupted transfer stays listed. The next chunk or the next
/// try of a layer takes its place within that time.
const LINGER: Duration = Duration::from_secs(15);
/// Shortest time a speed is measured over.
const MIN_MEASURE: Duration = Duration::from_secs(1);
/// A transfer that moved nothing for this long is slowing down or stalled.
const QUIET: Duration = Duration::from_secs(5);
/// Longest text taken from a request.
const MAX_TEXT: usize = 512;
/// Transfers listed per direction; more than that no one can read.
const MAX_LISTED: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Direction {
    Sending,
    Receiving,
}

/// What is being transferred.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Subject {
    /// The peer it goes to, for a transfer this instance sends.
    pub(crate) peer_id: Option<Uuid>,
    /// What the sender calls itself, for a transfer this instance receives.
    pub(crate) peer_name: Option<String>,
    pub(crate) repository: String,
    /// The image and tag, or the path of the file.
    pub(crate) name: String,
    /// The digest of the layer, for an image.
    pub(crate) digest: Option<String>,
    /// Which layer of how many this is, where that is known.
    pub(crate) layer: Option<(usize, usize)>,
}

/// One transfer as the page shows it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LiveTransfer {
    pub id: Uuid,
    pub peer_id: Option<Uuid>,
    pub peer_name: Option<String>,
    pub repository: String,
    /// The image and tag, or the path of the file.
    pub name: String,
    /// The digest of the layer, for an image.
    pub digest: Option<String>,
    /// Which layer of the image this is, from 1, and how many there are.
    pub layer: Option<usize>,
    pub layers: Option<usize>,
    pub size_bytes: Option<u64>,
    pub done_bytes: u64,
    /// The byte an interrupted transfer went on from.
    pub resumed_from_bytes: Option<u64>,
    pub bytes_per_second: u64,
    pub running_seconds: u64,
    /// `active`, `finishing` (all bytes are across, the receiver is checking
    /// and storing them) or `interrupted` (waiting for the next try).
    pub state: &'static str,
}

/// Bytes that moved in one step of the history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct TransferStep {
    /// Unix seconds at the end of the step.
    pub at: i64,
    pub sent_bytes: u64,
    pub received_bytes: u64,
}

/// Measures speed over the last second or so.
#[derive(Debug, Clone, Copy)]
struct Speed {
    since: Instant,
    bytes: u64,
    /// The last measurement and how long it took.
    per_second: f64,
    took: Duration,
}

impl Speed {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            bytes: 0,
            per_second: 0.0,
            took: Duration::ZERO,
        }
    }

    fn add(&mut self, bytes: u64, now: Instant) {
        self.bytes += bytes;
        let took = now.saturating_duration_since(self.since);
        if took >= MIN_MEASURE {
            *self = Self {
                since: now,
                bytes: 0,
                per_second: self.bytes as f64 / took.as_secs_f64(),
                took,
            };
        }
    }

    /// The last measurement, or the lower speed since then once the transfer
    /// has been quiet for longer than its own rhythm explains: a file sent in
    /// chunks reports only after each chunk.
    fn read(&self, now: Instant) -> u64 {
        let quiet = now.saturating_duration_since(self.since);
        let per_second = if self.took.is_zero() {
            self.bytes as f64 / quiet.max(MIN_MEASURE).as_secs_f64()
        } else if quiet > QUIET.max(self.took * 2) {
            self.per_second.min(self.bytes as f64 / quiet.as_secs_f64())
        } else {
            self.per_second
        };
        per_second.round() as u64
    }
}

#[derive(Debug)]
struct Entry {
    direction: Direction,
    subject: Subject,
    size: Option<u64>,
    done: u64,
    resumed_from: Option<u64>,
    started: Instant,
    speed: Speed,
    ended: Option<Instant>,
}

impl Entry {
    fn complete(&self) -> bool {
        self.size.is_some_and(|size| self.done >= size)
    }

    fn gone(&self, now: Instant) -> bool {
        self.ended
            .is_some_and(|at| self.complete() || now.saturating_duration_since(at) >= LINGER)
    }

    fn view(&self, id: Uuid, now: Instant) -> LiveTransfer {
        let state = match (self.ended, self.complete()) {
            (Some(_), _) => "interrupted",
            (None, true) => "finishing",
            (None, false) => "active",
        };
        LiveTransfer {
            id,
            peer_id: self.subject.peer_id,
            peer_name: self.subject.peer_name.clone(),
            repository: self.subject.repository.clone(),
            name: self.subject.name.clone(),
            digest: self.subject.digest.clone(),
            layer: self.subject.layer.map(|(at, _)| at),
            layers: self.subject.layer.map(|(_, of)| of),
            size_bytes: self.size,
            done_bytes: self.done,
            resumed_from_bytes: self.resumed_from,
            bytes_per_second: if state == "active" {
                self.speed.read(now)
            } else {
                0
            },
            running_seconds: now.saturating_duration_since(self.started).as_secs(),
            state,
        }
    }
}

/// Which step a slot of the ring holds, and its bytes.
#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    step: u64,
    sent: u64,
    received: u64,
}

#[derive(Debug)]
struct State {
    entries: HashMap<Uuid, Entry>,
    history: [Slot; STEPS],
}

#[derive(Debug)]
pub(crate) struct Board {
    born: Instant,
    state: Mutex<State>,
}

/// The board of this process.
pub(crate) fn board() -> &'static Board {
    static BOARD: LazyLock<Board> = LazyLock::new(Board::new);
    &BOARD
}

impl Board {
    fn new() -> Self {
        Self {
            // Step 0 stays unused, so an empty slot is never a current one.
            born: Instant::now(),
            state: Mutex::new(State {
                entries: HashMap::new(),
                history: [Slot::default(); STEPS],
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn step(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.born).as_secs() / STEP.as_secs() + 1
    }

    /// List a transfer until the returned guard is dropped. One that was
    /// interrupted a moment ago and is now tried again keeps its start and its
    /// speed.
    pub(crate) fn begin(
        &'static self,
        direction: Direction,
        subject: Subject,
        size: Option<u64>,
        from: u64,
    ) -> Watch {
        let now = Instant::now();
        let mut state = self.state();
        state.entries.retain(|_, entry| !entry.gone(now));
        let before = state
            .entries
            .iter()
            .find(|(_, e)| e.ended.is_some() && e.direction == direction && e.subject == subject)
            .map(|(id, _)| *id)
            .and_then(|id| state.entries.remove(&id));
        let id = Uuid::new_v4();
        let mut entry = Entry {
            direction,
            subject,
            size,
            done: from,
            resumed_from: None,
            started: now,
            speed: Speed::new(now),
            ended: None,
        };
        if let Some(before) = before {
            entry.started = before.started;
            entry.speed = before.speed;
            entry.resumed_from = before.resumed_from;
        }
        state.entries.insert(id, entry);
        Watch { board: self, id }
    }

    /// The transfers in one direction, the longest running first.
    pub(crate) fn live(&self, direction: Direction) -> Vec<LiveTransfer> {
        let now = Instant::now();
        let mut state = self.state();
        state.entries.retain(|_, entry| !entry.gone(now));
        let mut listed: Vec<_> = state
            .entries
            .iter()
            .filter(|(_, entry)| entry.direction == direction)
            .collect();
        listed.sort_by_key(|(id, entry)| (entry.started, **id));
        listed
            .into_iter()
            .take(MAX_LISTED)
            .map(|(id, entry)| entry.view(*id, now))
            .collect()
    }

    /// The finished steps of the last 15 minutes, oldest first. `unix_now` is
    /// the wall clock at this moment.
    pub(crate) fn history(&self, unix_now: i64) -> Vec<TransferStep> {
        let now = Instant::now();
        let current = self.step(now);
        let into_step = now.saturating_duration_since(self.born).as_secs() % STEP.as_secs();
        let current_began = unix_now - into_step as i64;
        let state = self.state();
        (current.saturating_sub(STEPS as u64 - 1).max(1)..current)
            .map(|step| {
                let slot = state.history[step as usize % STEPS];
                let slot = if slot.step == step {
                    slot
                } else {
                    Slot::default()
                };
                TransferStep {
                    at: current_began - ((current - step - 1) * STEP.as_secs()) as i64,
                    sent_bytes: slot.sent,
                    received_bytes: slot.received,
                }
            })
            .collect()
    }
}

/// Keeps one transfer on the board. Dropping it takes the transfer off, or
/// marks it interrupted when bytes are missing.
#[derive(Debug)]
pub(crate) struct Watch {
    board: &'static Board,
    id: Uuid,
}

impl Watch {
    /// `bytes` more are across.
    pub(crate) fn moved(&self, bytes: u64) {
        let now = Instant::now();
        let step = self.board.step(now);
        let mut state = self.board.state();
        let Some(entry) = state.entries.get_mut(&self.id) else {
            return;
        };
        entry.done += bytes;
        entry.speed.add(bytes, now);
        let direction = entry.direction;
        let slot = &mut state.history[step as usize % STEPS];
        if slot.step != step {
            *slot = Slot {
                step,
                ..Slot::default()
            };
        }
        match direction {
            Direction::Sending => slot.sent += bytes,
            Direction::Receiving => slot.received += bytes,
        }
    }

    /// The transfer goes on from byte `from`, after an interruption.
    pub(crate) fn resumed_at(&self, from: u64) {
        if let Some(entry) = self.board.state().entries.get_mut(&self.id) {
            entry.done = from;
            entry.resumed_from = (from > 0).then_some(from);
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let now = Instant::now();
        if let Some(entry) = self.board.state().entries.get_mut(&self.id) {
            entry.ended = Some(now);
        }
    }
}

// ── What the sender tells the receiver ──────────────────────────────────────

static INSTANCE_NAME: OnceLock<String> = OnceLock::new();

/// Set the name this instance gives itself towards its peers, once at start.
pub fn name_this_instance(name: &str) {
    let _ = INSTANCE_NAME.set(name.to_string());
}

/// The value of [`TRANSFER_HEADER`] for a transfer this instance sends.
pub(crate) fn describe(subject: &Subject) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("from", INSTANCE_NAME.get().map_or("", String::as_str))
        .append_pair("repository", &subject.repository)
        .append_pair("name", clipped(&subject.name))
        .finish()
}

/// What a replication request carries, from its path and [`TRANSFER_HEADER`].
/// An older sender does not send the header; its path is shown instead.
pub(crate) fn subject_of(path: &str, header: Option<&str>) -> Subject {
    let mut subject = Subject {
        name: clipped(path).to_string(),
        digest: path
            .split_once("/oci/blobs/")
            .map(|(_, digest)| clipped(digest).replace("%3A", ":")),
        ..Subject::default()
    };
    for (key, value) in url::form_urlencoded::parse(header.unwrap_or_default().as_bytes()) {
        let value = clipped(&value);
        if value.is_empty() {
            continue;
        }
        match key.as_ref() {
            "from" => subject.peer_name = Some(value.to_string()),
            "repository" => subject.repository = value.to_string(),
            "name" => subject.name = value.to_string(),
            _ => {}
        }
    }
    subject
}

/// At most [`MAX_TEXT`] bytes of `text`, cut between characters.
fn clipped(text: &str) -> &str {
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(ak_test_shard = "services-1")]
#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    fn new_board() -> &'static Board {
        Box::leak(Box::new(Board::new()))
    }

    fn layer(name: &str) -> Subject {
        Subject {
            repository: "docker-hosted".into(),
            name: name.into(),
            digest: Some("sha256:ab".into()),
            ..Subject::default()
        }
    }

    async fn wait(seconds: u64) {
        tokio::time::advance(Duration::from_secs(seconds)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_transfer_shows_its_progress_and_speed_until_it_is_done() {
        let board = new_board();
        let watch = board.begin(Direction::Sending, layer("app:1"), Some(10 * MIB), 0);
        for _ in 0..4 {
            wait(1).await;
            watch.moved(2 * MIB);
        }
        let seen = &board.live(Direction::Sending)[0];
        assert_eq!(
            (seen.done_bytes, seen.size_bytes),
            (8 * MIB, Some(10 * MIB))
        );
        assert_eq!(seen.bytes_per_second, 2 * MIB);
        assert_eq!((seen.running_seconds, seen.state), (4, "active"));
        assert!(board.live(Direction::Receiving).is_empty());

        watch.moved(2 * MIB);
        assert_eq!(board.live(Direction::Sending)[0].state, "finishing");
        drop(watch);
        assert!(board.live(Direction::Sending).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_interrupted_transfer_stays_listed_until_it_goes_on() {
        let board = new_board();
        let watch = board.begin(Direction::Receiving, layer("app:1"), Some(10 * MIB), 0);
        wait(2).await;
        watch.moved(4 * MIB);
        drop(watch);
        let seen = &board.live(Direction::Receiving)[0];
        assert_eq!((seen.state, seen.bytes_per_second), ("interrupted", 0));

        wait(3).await;
        let again = board.begin(
            Direction::Receiving,
            layer("app:1"),
            Some(10 * MIB),
            4 * MIB,
        );
        again.resumed_at(4 * MIB);
        let listed = board.live(Direction::Receiving);
        assert_eq!(listed.len(), 1, "the next try takes its place");
        assert_eq!(listed[0].resumed_from_bytes, Some(4 * MIB));
        assert_eq!(listed[0].done_bytes, 4 * MIB);
        assert_eq!(listed[0].running_seconds, 5);

        drop(again);
        wait(LINGER.as_secs()).await;
        assert!(board.live(Direction::Receiving).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn two_transfers_of_one_layer_are_listed_apart_while_both_run() {
        let board = new_board();
        let _a = board.begin(Direction::Receiving, layer("app:1"), Some(MIB), 0);
        let _b = board.begin(Direction::Receiving, layer("app:1"), Some(MIB), 0);
        assert_eq!(board.live(Direction::Receiving).len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn the_speed_drops_when_nothing_moves_but_not_between_chunks() {
        let board = new_board();
        let stalled = board.begin(Direction::Sending, layer("stalled"), Some(100 * MIB), 0);
        wait(1).await;
        stalled.moved(10 * MIB);
        assert_eq!(board.live(Direction::Sending)[0].bytes_per_second, 10 * MIB);
        wait(20).await;
        assert_eq!(board.live(Direction::Sending)[0].bytes_per_second, 0);

        let board = new_board();
        let chunked = board.begin(Direction::Sending, layer("chunked"), Some(200 * MIB), 0);
        wait(10).await;
        chunked.moved(50 * MIB);
        wait(15).await;
        assert_eq!(board.live(Direction::Sending)[0].bytes_per_second, 5 * MIB);
    }

    #[tokio::test(start_paused = true)]
    async fn the_history_has_every_finished_step_with_quiet_ones_as_zero() {
        let board = new_board();
        assert!(board.history(1_000).is_empty(), "no step is finished yet");
        let out = board.begin(Direction::Sending, layer("a"), None, 0);
        let into = board.begin(Direction::Receiving, layer("b"), None, 0);
        out.moved(5);
        wait(10).await;
        wait(10).await;
        out.moved(7);
        into.moved(3);
        wait(12).await;
        let step = |at, sent_bytes, received_bytes| TransferStep {
            at,
            sent_bytes,
            received_bytes,
        };
        assert_eq!(
            board.history(1_032),
            vec![step(1_010, 5, 0), step(1_020, 0, 0), step(1_030, 7, 3)]
        );

        // Old bytes do not come back when the ring goes round.
        wait(STEP.as_secs() * STEPS as u64).await;
        let later = board.history(2_000);
        assert_eq!(later.len(), STEPS - 1);
        assert!(later.iter().all(|s| s.sent_bytes + s.received_bytes == 0));
        assert!(later.windows(2).all(|w| w[1].at - w[0].at == 10));
    }

    #[test]
    fn the_receiver_reads_what_the_sender_describes() {
        let sent = Subject {
            repository: "docker-hosted".into(),
            name: "café/app:1&2".into(),
            ..Subject::default()
        };
        let header = describe(&sent);
        assert!(header.is_ascii());
        let path = "/api/v1/repositories/docker-hosted/oci/blobs/sha256%3Aab";
        let read = subject_of(path, Some(&header));
        assert_eq!((read.repository, read.name), (sent.repository, sent.name));
        assert_eq!(read.digest.as_deref(), Some("sha256:ab"));

        let named = subject_of(path, Some("from=HTZ&name=app%3A1"));
        assert_eq!(named.peer_name.as_deref(), Some("HTZ"));

        let older = subject_of("/api/v1/repositories/files/artifacts/a.bin", None);
        assert_eq!(older.name, "/api/v1/repositories/files/artifacts/a.bin");
        assert_eq!((older.peer_name, older.digest), (None, None));
    }

    #[test]
    fn long_text_is_cut_between_characters() {
        let long = "é".repeat(MAX_TEXT);
        assert_eq!(clipped(&long).len(), MAX_TEXT);
        assert_eq!(clipped(&format!("a{long}")).len(), MAX_TEXT - 1);
        assert_eq!(clipped("short"), "short");
    }
}
