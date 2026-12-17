//! The fast start store: per file, the bytes of its head and tail on disk.
//!
//! Layout of the store folder, per entry (`<key>` is the file's layout key):
//! - `<key>.head`: the file's bytes before its tail base, at their own offsets;
//! - `<key>.tail`: the bytes from the tail base on, at `offset - tail base`;
//! - `<key>.meta`: JSON with the file size, the filled ranges and the times.
//!
//! The tail base is `size - MAX_TAIL_BYTES` (0 for a smaller file), so a
//! change of the tail setting never moves stored bytes. Both data files are
//! sparse: only the filled ranges take space.
//!
//! One writer thread does every file change. Readers see a range only once
//! its bytes are on disk, and check after a read that the entry did not go
//! away meanwhile ([`Entry::gen`]). Writes never block a reader: the queue is
//! bounded and a full queue drops the bytes (counted in
//! [`Stats::skipped_bytes`]); a later read fills the gap.
//!
//! Download ahead ([`Store::put`]) waits for queue space instead, and never
//! pushes out what was played: an entry it makes has `last_used` 0 (never
//! played) until a stream opens it, so the budget drops it before any played
//! entry; it fills only free budget; and it never changes `last_used`.
//!
//! Tests wait for the writer with [`Store::flushed`].

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::{Settings, MAX_TAIL_BYTES, MIB};

/// Chunks the writer queue holds.
pub(super) const QUEUE: usize = 64;
/// The largest chunk sent to the writer, and the largest disk read.
pub(super) const CHUNK: usize = MIB as usize;
/// How long changed meta may wait before it is written.
const FLUSH_EVERY: Duration = Duration::from_secs(2);
/// How often the max age sweep runs.
const SWEEP_EVERY: Duration = Duration::from_secs(3600);

const DAY_SECS: i64 = 86_400;

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Sorted, merged, half-open byte ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Ranges(Vec<(u64, u64)>);

impl Ranges {
    pub(super) fn from_vec(mut v: Vec<(u64, u64)>) -> Ranges {
        v.retain(|(a, b)| a < b);
        v.sort_unstable();
        let mut out: Vec<(u64, u64)> = Vec::with_capacity(v.len());
        for (a, b) in v {
            match out.last_mut() {
                Some(last) if a <= last.1 => last.1 = last.1.max(b),
                _ => out.push((a, b)),
            }
        }
        Ranges(out)
    }

    pub(super) fn as_slice(&self) -> &[(u64, u64)] {
        &self.0
    }

    pub(super) fn total(&self) -> u64 {
        self.0.iter().map(|(a, b)| b - a).sum()
    }

    /// Adds `a..b`; returns the bytes it newly covers.
    pub(super) fn insert(&mut self, a: u64, b: u64) -> u64 {
        if a >= b {
            return 0;
        }
        let before = self.total();
        let mut v = std::mem::take(&mut self.0);
        v.push((a, b));
        *self = Ranges::from_vec(v);
        self.total() - before
    }

    /// The end of the range that holds `pos`.
    pub(super) fn run_end(&self, pos: u64) -> Option<u64> {
        self.0
            .iter()
            .find(|(a, b)| *a <= pos && pos < *b)
            .map(|(_, b)| *b)
    }

    /// The start of the first range after `pos`.
    pub(super) fn next_start(&self, pos: u64) -> Option<u64> {
        self.0.iter().map(|(a, _)| *a).find(|a| *a > pos)
    }

    /// Whether `a..b` is filled.
    pub(super) fn covers(&self, a: u64, b: u64) -> bool {
        a >= b || self.run_end(a).is_some_and(|end| end >= b)
    }

    /// The parts of `a..b` not filled.
    pub(super) fn missing(&self, a: u64, b: u64) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let mut at = a;
        for &(s, e) in &self.0 {
            if e <= at {
                continue;
            }
            if s >= b {
                break;
            }
            if s > at {
                out.push((at, s.min(b)));
            }
            at = at.max(e);
            if at >= b {
                break;
            }
        }
        if at < b {
            out.push((at, b));
        }
        out
    }

    /// The parts inside `scope`.
    pub(super) fn intersect(&self, scope: &[(u64, u64)]) -> Ranges {
        let mut out = Vec::new();
        for &(s, e) in &self.0 {
            for &(a, b) in scope {
                let (x, y) = (s.max(a), e.min(b));
                if x < y {
                    out.push((x, y));
                }
            }
        }
        Ranges::from_vec(out)
    }
}

/// The bytes of a file of `size` the store keeps with these head and tail
/// sizes: the whole file when it is no bigger than both.
pub(super) fn scope(size: u64, head: u64, tail: u64) -> Vec<(u64, u64)> {
    if size == 0 {
        return Vec::new();
    }
    if size <= head.saturating_add(tail) {
        return vec![(0, size)];
    }
    let mut out = vec![(0, head)];
    if tail > 0 {
        out.push((size - tail, size));
    }
    out
}

/// Where a file's tail file starts.
pub(super) fn tail_base(size: u64) -> u64 {
    size.saturating_sub(MAX_TAIL_BYTES)
}

/// Which data file a byte sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Head,
    Tail,
}

impl Part {
    fn ext(self) -> &'static str {
        match self {
            Part::Head => "head",
            Part::Tail => "tail",
        }
    }
}

/// `a..b` of a file of `size` split by data file: (part, file offset,
/// range start, range end).
fn split(size: u64, a: u64, b: u64) -> Vec<(Part, u64, u64, u64)> {
    let base = tail_base(size);
    let mut out = Vec::new();
    if a < base {
        out.push((Part::Head, a, a, b.min(base)));
    }
    if b > base {
        let x = a.max(base);
        out.push((Part::Tail, x - base, x, b));
    }
    out
}

/// One stored file.
#[derive(Debug, Clone)]
struct Entry {
    size: u64,
    head_len: u64,
    tail_len: u64,
    ranges: Ranges,
    last_used: i64,
    created_at: i64,
    /// Changes when the entry is made again, so a reader can tell its
    /// bytes may be gone.
    gen: u64,
    dirty: bool,
}

/// An entry's `.meta` file.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Meta {
    file_size: u64,
    tail_base: u64,
    head_len: u64,
    tail_len: u64,
    head_ranges: Vec<(u64, u64)>,
    tail_ranges: Vec<(u64, u64)>,
    last_used: i64,
    created_at: i64,
}

impl Entry {
    /// Whether the entry holds its whole head and tail for `settings`.
    fn full(&self, settings: &Settings) -> bool {
        scope(
            self.size,
            settings.fast_start_head_bytes,
            settings.fast_start_tail_bytes,
        )
        .iter()
        .all(|&(a, b)| self.ranges.covers(a, b))
    }

    fn meta(&self) -> Meta {
        let base = tail_base(self.size);
        let head = self.ranges.intersect(&[(0, base)]);
        let tail = self.ranges.intersect(&[(base, self.size)]);
        Meta {
            file_size: self.size,
            tail_base: base,
            head_len: self.head_len,
            tail_len: self.tail_len,
            head_ranges: head.0,
            tail_ranges: tail.0,
            last_used: self.last_used,
            created_at: self.created_at,
        }
    }
}

#[derive(Default)]
struct Index {
    entries: HashMap<String, Entry>,
    /// Sum of the entries' filled bytes.
    bytes: u64,
    /// Files a read zero-filled an article of: never stored again while
    /// the store runs.
    poisoned: HashSet<String>,
    /// Entries whose files the writer deletes.
    remove: Vec<String>,
    /// The writer deletes every file.
    clear: bool,
    /// The head, tail, budget or max age changed.
    rescope: bool,
    /// Some entry has meta to write.
    dirty: bool,
}

impl Index {
    /// The stored bytes, the entries, the full ones and the ones never
    /// played, as [`Stats`] without the read counters.
    fn counts(&self, settings: &Settings) -> Stats {
        Stats {
            bytes: self.bytes,
            files: self.entries.len() as u64,
            full_files: self.entries.values().filter(|e| e.full(settings)).count() as u64,
            ahead_files: self.entries.values().filter(|e| e.last_used == 0).count() as u64,
            ..Stats::default()
        }
    }

    fn take(&mut self, key: &str) -> Option<Entry> {
        let entry = self.entries.remove(key)?;
        self.bytes -= entry.ranges.total();
        Some(entry)
    }
}

struct Shared {
    dir: PathBuf,
    index: Mutex<Index>,
    settings: Mutex<Settings>,
    gen: AtomicU64,
    hit_bytes: AtomicU64,
    miss_bytes: AtomicU64,
    skipped_bytes: AtomicU64,
    /// [`Store::remove`] asked for the folder to go; the writer sends on
    /// it once the folder is gone.
    removal: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    /// The folder is gone: the writer touches the disk no more.
    removed: AtomicBool,
}

impl Shared {
    fn index(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn settings(&self) -> Settings {
        *self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn path(&self, key: &str, ext: &str) -> PathBuf {
        self.dir.join(format!("{key}.{ext}"))
    }

    fn next_gen(&self) -> u64 {
        self.gen.fetch_add(1, Ordering::Relaxed)
    }
}

enum Msg {
    Chunk {
        key: String,
        size: u64,
        at: u64,
        data: Vec<u8>,
        /// Download ahead: see [`Store::put`].
        ahead: bool,
    },
    Wake,
    /// [`Store::flushed`]: answered once every earlier message, the control
    /// requests made before it, and the meta they change are on disk.
    #[cfg(any(test, feature = "testing"))]
    Flush(tokio::sync::oneshot::Sender<()>),
}

/// What the store holds and how it served reads since it opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Filled bytes stored.
    pub bytes: u64,
    /// Files with an entry.
    pub files: u64,
    /// Entries holding their whole head and tail for the current settings.
    pub full_files: u64,
    /// Entries download ahead made that no stream opened yet.
    pub ahead_files: u64,
    /// Bytes read from the store.
    pub hit_bytes: u64,
    /// Bytes the engine read while the store was on.
    pub miss_bytes: u64,
    /// Bytes not stored because the writer queue was full.
    pub skipped_bytes: u64,
}

/// What download ahead still needs of a file ([`Store::wanted`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    /// Fast start is off.
    Off,
    /// A read zero-filled one of its articles: never stored.
    Poisoned,
    /// Every byte in scope is stored.
    Full,
    /// The budget has no room for the missing bytes.
    NoRoom,
    /// The missing ranges in scope: the tail's, then the head's, each in
    /// file order.
    Ranges(Vec<(u64, u64)>),
}

/// The fast start store of one engine.
pub struct Store {
    shared: Arc<Shared>,
    tx: SyncSender<Msg>,
}

impl Store {
    /// Opens the store in `dir` (made when missing), rebuilds its index
    /// from the meta files, and starts its writer thread. Blocks on disk.
    pub fn open(dir: PathBuf, settings: Settings) -> io::Result<Arc<Store>> {
        let (store, writer) = Store::build(dir, settings)?;
        std::thread::Builder::new()
            .name("fast-start".into())
            .spawn(move || writer.run())?;
        Ok(store)
    }

    /// The store and its writer, not started (tests step it).
    pub(super) fn build(dir: PathBuf, settings: Settings) -> io::Result<(Arc<Store>, Writer)> {
        std::fs::create_dir_all(&dir)?;
        let index = load(&dir)?;
        let (tx, rx) = std::sync::mpsc::sync_channel(QUEUE);
        let shared = Arc::new(Shared {
            dir,
            index: Mutex::new(Index {
                rescope: true,
                ..index
            }),
            settings: Mutex::new(settings),
            gen: AtomicU64::new(1),
            hit_bytes: AtomicU64::new(0),
            miss_bytes: AtomicU64::new(0),
            skipped_bytes: AtomicU64::new(0),
            removal: Mutex::new(None),
            removed: AtomicBool::new(false),
        });
        let writer = Writer {
            shared: Arc::clone(&shared),
            rx,
            last_flush: Instant::now(),
            last_sweep: None,
        };
        Ok((Arc::new(Store { shared, tx }), writer))
    }

    /// The settings in use.
    pub fn settings(&self) -> Settings {
        self.shared.settings()
    }

    /// Whether reads and writes use the store.
    pub fn enabled(&self) -> bool {
        self.settings().fast_start
    }

    /// Switches to `settings`. A smaller head, tail, budget or max age
    /// trims the store in the background.
    pub fn set_settings(&self, settings: Settings) {
        let old = {
            let mut s = self
                .shared
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *s, settings)
        };
        if old != settings {
            self.shared.index().rescope = true;
            self.wake();
        }
    }

    fn wake(&self) {
        // A full queue means the writer is busy and checks the flags anyway.
        let _ = self.tx.try_send(Msg::Wake);
    }

    /// Notes that a stream of file `key` opened (the budget drops the least
    /// recently used entries first).
    pub fn touch(&self, key: &str) {
        let mut index = self.shared.index();
        if let Some(entry) = index.entries.get_mut(key) {
            entry.last_used = now_secs();
            entry.dirty = true;
            index.dirty = true;
        }
    }

    /// The end of the filled range of file `key` that holds `pos`.
    pub fn filled_run(&self, key: &str, pos: u64) -> Option<u64> {
        self.shared.index().entries.get(key)?.ranges.run_end(pos)
    }

    /// The start of the first filled range of file `key` after `pos`.
    pub fn next_filled(&self, key: &str, pos: u64) -> Option<u64> {
        self.shared.index().entries.get(key)?.ranges.next_start(pos)
    }

    /// Up to `len` stored bytes of file `key` at `pos`. `None` when `pos`
    /// is not filled, or the entry went away during the read. Blocks on
    /// disk.
    pub fn read_at(&self, key: &str, pos: u64, len: usize) -> io::Result<Option<Vec<u8>>> {
        let (gen, size, n) = {
            let index = self.shared.index();
            let Some(entry) = index.entries.get(key) else {
                return Ok(None);
            };
            let Some(end) = entry.ranges.run_end(pos) else {
                return Ok(None);
            };
            let n = (end - pos).min(len.min(CHUNK) as u64);
            (entry.gen, entry.size, n)
        };
        let mut out = vec![0u8; n as usize];
        for (part, offset, a, b) in split(size, pos, pos + n) {
            let file = File::open(self.shared.path(key, part.ext()))?;
            file.read_exact_at(&mut out[(a - pos) as usize..(b - pos) as usize], offset)?;
        }
        let still = self
            .shared
            .index()
            .entries
            .get(key)
            .is_some_and(|e| e.gen == gen && e.ranges.covers(pos, pos + n));
        Ok(still.then_some(out))
    }

    /// Queues the bytes `data` read at `at` of file `key` (`size` bytes)
    /// that the store keeps and does not have yet. Never waits.
    pub fn tee(&self, key: &str, size: u64, at: u64, data: &[u8]) {
        self.send(key, size, at, data, false);
    }

    /// [`Self::tee`] for download ahead: waits for queue space, so no byte is
    /// skipped. A new entry counts as never played, and the bytes are stored
    /// only while the budget has room for them. Blocks the thread.
    pub fn put(&self, key: &str, size: u64, at: u64, data: &[u8]) {
        self.send(key, size, at, data, true);
    }

    fn send(&self, key: &str, size: u64, at: u64, data: &[u8], ahead: bool) {
        let settings = self.settings();
        if !settings.fast_start || data.is_empty() || self.shared.removed.load(Ordering::Relaxed) {
            return;
        }
        let end = at + data.len() as u64;
        let pieces: Vec<(u64, u64)> = {
            let index = self.shared.index();
            if index.poisoned.contains(key) {
                return;
            }
            let filled = index.entries.get(key).map(|e| &e.ranges);
            scope(
                size,
                settings.fast_start_head_bytes,
                settings.fast_start_tail_bytes,
            )
            .into_iter()
            .filter_map(|(a, b)| {
                let (a, b) = (a.max(at), b.min(end));
                (a < b).then_some((a, b))
            })
            .flat_map(|(a, b)| match filled {
                Some(r) => r.missing(a, b),
                None => vec![(a, b)],
            })
            .collect()
        };
        for (a, b) in pieces {
            let mut x = a;
            while x < b {
                let y = b.min(x + CHUNK as u64);
                let chunk = data[(x - at) as usize..(y - at) as usize].to_vec();
                let msg = Msg::Chunk {
                    key: key.to_string(),
                    size,
                    at: x,
                    data: chunk,
                    ahead,
                };
                let sent = if ahead {
                    self.tx.send(msg).is_ok()
                } else {
                    self.tx.try_send(msg).is_ok()
                };
                if !sent {
                    self.shared
                        .skipped_bytes
                        .fetch_add(y - x, Ordering::Relaxed);
                }
                x = y;
            }
        }
    }

    /// What download ahead still needs of file `key` (`size` bytes).
    pub fn wanted(&self, key: &str, size: u64) -> Wanted {
        let settings = self.settings();
        if !settings.fast_start {
            return Wanted::Off;
        }
        let index = self.shared.index();
        if index.poisoned.contains(key) {
            return Wanted::Poisoned;
        }
        let entry = index.entries.get(key);
        if entry.is_some_and(|e| e.size != size) {
            return Wanted::Full;
        }
        let missing: Vec<(u64, u64)> = scope(
            size,
            settings.fast_start_head_bytes,
            settings.fast_start_tail_bytes,
        )
        .into_iter()
        // Tail first: a player reads it right after the header.
        .rev()
        .flat_map(|(a, b)| entry.map_or_else(|| vec![(a, b)], |e| e.ranges.missing(a, b)))
        .collect();
        let need: u64 = missing.iter().map(|(a, b)| b - a).sum();
        if need == 0 {
            Wanted::Full
        } else if index.bytes.saturating_add(need) > settings.fast_start_bytes {
            Wanted::NoRoom
        } else {
            Wanted::Ranges(missing)
        }
    }

    /// Drops every entry whose key is not in `keys` (files no longer in the
    /// catalog). An empty set drops everything, so callers must pass the
    /// complete set of live keys.
    pub fn retain(&self, keys: &HashSet<String>) {
        let mut index = self.shared.index();
        let gone: Vec<String> = index
            .entries
            .keys()
            .filter(|k| !keys.contains(*k))
            .cloned()
            .collect();
        if gone.is_empty() {
            return;
        }
        for key in &gone {
            index.take(key);
        }
        index.remove.extend(gone);
        index.poisoned.retain(|k| keys.contains(k));
        drop(index);
        self.wake();
    }

    /// The layout keys of the stored files.
    pub fn keys(&self) -> Vec<String> {
        self.shared.index().entries.keys().cloned().collect()
    }

    /// When file `key` was last played (0: never) and when its entry was
    /// made.
    pub fn times(&self, key: &str) -> Option<(i64, i64)> {
        let index = self.shared.index();
        let entry = index.entries.get(key)?;
        Some((entry.last_used, entry.created_at))
    }

    /// Counts bytes a stream served from the store.
    pub fn count_hit(&self, n: u64) {
        self.shared.hit_bytes.fetch_add(n, Ordering::Relaxed);
    }

    /// Counts bytes the engine read for a stream on the store.
    pub fn count_miss(&self, n: u64) {
        self.shared.miss_bytes.fetch_add(n, Ordering::Relaxed);
    }

    /// Drops file `key` and stores nothing more of it while the store
    /// runs: a read zero-filled one of its articles.
    pub fn poison(&self, key: &str) {
        let mut index = self.shared.index();
        if index.poisoned.insert(key.to_string()) {
            index.take(key);
            index.remove.push(key.to_string());
            drop(index);
            self.wake();
        }
    }

    /// Drops file `key` (its files could not be read); later reads fill it
    /// again.
    pub fn discard(&self, key: &str) {
        let mut index = self.shared.index();
        index.take(key);
        index.remove.push(key.to_string());
        drop(index);
        self.wake();
    }

    /// Drops every entry.
    pub fn clear(&self) {
        let mut index = self.shared.index();
        index.entries.clear();
        index.bytes = 0;
        index.clear = true;
        drop(index);
        self.wake();
    }

    /// Drops every entry and deletes the store folder; the store stores
    /// nothing more. The receiver gets a value once the folder is gone
    /// (the writer deletes it, so no write of its own races the delete).
    pub fn remove(&self) -> tokio::sync::oneshot::Receiver<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        *self
            .shared
            .removal
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(tx);
        self.clear();
        rx
    }

    /// What the store holds and served.
    pub fn stats(&self) -> Stats {
        let counts = self.shared.index().counts(&self.settings());
        Stats {
            hit_bytes: self.shared.hit_bytes.load(Ordering::Relaxed),
            miss_bytes: self.shared.miss_bytes.load(Ordering::Relaxed),
            skipped_bytes: self.shared.skipped_bytes.load(Ordering::Relaxed),
            ..counts
        }
    }

    /// The store folder.
    pub fn dir(&self) -> &Path {
        &self.shared.dir
    }

    /// Returns once the writer has applied everything handed to it before
    /// the call: the queued chunks (their bytes on disk, the index and
    /// [`Stats`] updated), the clear, remove, poison and discard requests,
    /// and the meta of every changed entry. Also returns when the writer
    /// stopped or the folder was removed: nothing more is written then.
    /// The request goes through the writer's queue, so it waits for queue
    /// space off the runtime, as download ahead does.
    #[cfg(any(test, feature = "testing"))]
    pub async fn flushed(&self) {
        let tx = self.tx.clone();
        let answer = tokio::task::spawn_blocking(move || flush_request(&tx))
            .await
            .expect("the flush request is sent");
        // An error: the writer dropped the request (stopped or removed).
        let _ = answer.await;
    }

    /// Queues a flush request; the receiver gets a value once the writer
    /// handled it. Blocks the thread while the queue is full.
    #[cfg(test)]
    pub(super) fn flush_request(&self) -> tokio::sync::oneshot::Receiver<()> {
        flush_request(&self.tx)
    }
}

#[cfg(any(test, feature = "testing"))]
fn flush_request(tx: &SyncSender<Msg>) -> tokio::sync::oneshot::Receiver<()> {
    let (done, answer) = tokio::sync::oneshot::channel();
    // A send error drops `done`: the writer ended, and `answer` says so.
    let _ = tx.send(Msg::Flush(done));
    answer
}

/// The bytes the files in `dir` take on disk (0 when it cannot be read).
pub(super) fn disk_bytes(dir: &Path) -> u64 {
    let Ok(read) = std::fs::read_dir(dir) else {
        return 0;
    };
    read.flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.blocks() * 512)
        .sum()
}

/// What the store in `dir` holds, from its meta files, without opening it
/// (nothing is changed on disk): zeros when the folder is missing. Read
/// counters are 0. Blocks on disk.
pub fn disk_stats(dir: &Path, settings: &Settings) -> Stats {
    read_index(dir).map_or_else(|_| Stats::default(), |(index, _)| index.counts(settings))
}

/// Deletes the files of the store in `dir`, which must not be open.
pub fn clear_dir(dir: &Path) -> io::Result<()> {
    match std::fs::read_dir(dir) {
        Ok(read) => {
            for entry in read {
                std::fs::remove_file(entry?.path())?;
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The index of the store in `dir` from its meta files, and the names of
/// the files in the folder.
fn read_index(dir: &Path) -> io::Result<(Index, Vec<String>)> {
    let mut index = Index::default();
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    for name in &names {
        let Some(key) = name.strip_suffix(".meta") else {
            continue;
        };
        if let Some(entry) = read_meta(dir, key) {
            index.bytes += entry.ranges.total();
            index.entries.insert(key.to_string(), entry);
        }
    }
    Ok((index, names))
}

/// The index of the store in `dir`, from its meta files. Files of entries
/// with missing or bad meta are deleted.
fn load(dir: &Path) -> io::Result<Index> {
    let (index, names) = read_index(dir)?;
    for name in &names {
        let key = name.split('.').next().unwrap_or_default();
        let known = index.entries.contains_key(key)
            && [".head", ".tail", ".meta"]
                .iter()
                .any(|ext| name == &format!("{key}{ext}"));
        if !known {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
    Ok(index)
}

fn read_meta(dir: &Path, key: &str) -> Option<Entry> {
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let text = std::fs::read(dir.join(format!("{key}.meta"))).ok()?;
    let meta: Meta = serde_json::from_slice(&text).ok()?;
    let base = tail_base(meta.file_size);
    if meta.tail_base != base {
        return None;
    }
    let in_bounds = |ranges: &[(u64, u64)], lo: u64, hi: u64| {
        ranges.iter().all(|&(a, b)| lo <= a && a < b && b <= hi)
    };
    if !in_bounds(&meta.head_ranges, 0, base) || !in_bounds(&meta.tail_ranges, base, meta.file_size)
    {
        return None;
    }
    // A data file must hold its last filled byte.
    let long_enough = |ext: &str, need: u64| {
        need == 0
            || std::fs::metadata(dir.join(format!("{key}.{ext}"))).is_ok_and(|m| m.len() >= need)
    };
    let head_need = meta.head_ranges.iter().map(|r| r.1).max().unwrap_or(0);
    let tail_need = meta
        .tail_ranges
        .iter()
        .map(|r| r.1 - base)
        .max()
        .unwrap_or(0);
    if !long_enough("head", head_need) || !long_enough("tail", tail_need) {
        return None;
    }
    let mut all = meta.head_ranges;
    all.extend(meta.tail_ranges);
    Some(Entry {
        size: meta.file_size,
        head_len: meta.head_len,
        tail_len: meta.tail_len,
        ranges: Ranges::from_vec(all),
        last_used: meta.last_used,
        created_at: meta.created_at,
        gen: 0,
        dirty: false,
    })
}

/// What one write puts on disk, for the entry generation `gen`.
pub(super) struct Plan {
    gen: u64,
    pub(super) pieces: Vec<(u64, u64)>,
    head_len: u64,
    tail_len: u64,
}

/// The store's writer: every change to the store folder.
pub(super) struct Writer {
    shared: Arc<Shared>,
    rx: Receiver<Msg>,
    last_flush: Instant,
    last_sweep: Option<Instant>,
}

impl Writer {
    fn run(mut self) {
        loop {
            let wait = if self.shared.index().dirty {
                FLUSH_EVERY
            } else {
                self.last_sweep.map_or(Duration::ZERO, |at| {
                    SWEEP_EVERY.saturating_sub(at.elapsed())
                })
            };
            match self.rx.recv_timeout(wait) {
                Ok(msg) => {
                    if self.controls() {
                        self.handle(msg);
                        self.maintain(false);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.controls() {
                        self.maintain(false);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.controls();
                    if !self.shared.removed.load(Ordering::Relaxed) {
                        self.flush();
                    }
                    return;
                }
            }
        }
    }

    /// Handles every queued message, then sweeps and writes the meta.
    #[cfg(test)]
    pub(super) fn drain(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            if self.controls() {
                self.handle(msg);
            }
        }
        if self.controls() {
            self.maintain(true);
            self.flush();
        }
    }

    /// Runs the max age sweep as if an hour had passed.
    #[cfg(test)]
    pub(super) fn sweep_now(&mut self) {
        self.last_sweep = None;
        self.drain();
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Chunk {
                key,
                size,
                at,
                data,
                ahead,
            } => self.write(&key, size, at, &data, ahead),
            Msg::Wake => {}
            #[cfg(any(test, feature = "testing"))]
            Msg::Flush(done) => {
                self.maintain(true);
                let _ = done.send(());
            }
        }
    }

    fn write(&mut self, key: &str, size: u64, at: u64, data: &[u8], ahead: bool) {
        let Some(plan) = self.plan(key, size, at, data.len() as u64, ahead) else {
            return;
        };
        for &(a, b) in &plan.pieces {
            let bytes = &data[(a - at) as usize..(b - at) as usize];
            if let Err(e) = self.pwrite(key, size, a, bytes) {
                tracing::warn!(error = %e, "fast start: a write failed; the entry is dropped");
                self.drop_entry(key);
                return;
            }
        }
        self.commit(key, &plan);
    }

    /// The parts of `at..at + len` of file `key` to write; creates the
    /// entry when needed. For download ahead (`ahead`), a new entry counts as
    /// never played, and nothing is planned past the budget.
    pub(super) fn plan(
        &mut self,
        key: &str,
        size: u64,
        at: u64,
        len: u64,
        ahead: bool,
    ) -> Option<Plan> {
        let settings = self.shared.settings();
        if !settings.fast_start {
            return None;
        }
        let end = at + len;
        let scope = scope(
            size,
            settings.fast_start_head_bytes,
            settings.fast_start_tail_bytes,
        );
        let mut index = self.shared.index();
        if index.poisoned.contains(key) {
            return None;
        }
        let wanted = |filled: Option<&Ranges>| -> Vec<(u64, u64)> {
            scope
                .iter()
                .filter_map(|&(a, b)| {
                    let (a, b) = (a.max(at), b.min(end));
                    (a < b).then_some((a, b))
                })
                .flat_map(|(a, b)| filled.map_or_else(|| vec![(a, b)], |r| r.missing(a, b)))
                .collect()
        };
        let room = settings.fast_start_bytes.saturating_sub(index.bytes);
        let fits = |pieces: &[(u64, u64)]| {
            !ahead || pieces.iter().map(|(a, b)| b - a).sum::<u64>() <= room
        };
        let (gen, pieces) = match index.entries.get(key) {
            // A layout key names one file, so one size.
            Some(e) if e.size != size => return None,
            Some(e) => (e.gen, wanted(Some(&e.ranges))),
            None => {
                let pieces = wanted(None);
                if pieces.is_empty() || !fits(&pieces) {
                    return None;
                }
                let now = now_secs();
                let gen = self.shared.next_gen();
                index.entries.insert(
                    key.to_string(),
                    Entry {
                        size,
                        head_len: settings.fast_start_head_bytes,
                        tail_len: settings.fast_start_tail_bytes,
                        ranges: Ranges::default(),
                        last_used: if ahead { 0 } else { now },
                        created_at: now,
                        gen,
                        dirty: true,
                    },
                );
                index.dirty = true;
                (gen, pieces)
            }
        };
        (!pieces.is_empty() && fits(&pieces)).then_some(Plan {
            gen,
            pieces,
            head_len: settings.fast_start_head_bytes,
            tail_len: settings.fast_start_tail_bytes,
        })
    }

    /// Marks the planned pieces of file `key` filled once they are on
    /// disk, unless the entry was dropped or replaced since [`Self::plan`]
    /// (its generation differs): then the bytes go with the entry's files.
    pub(super) fn commit(&mut self, key: &str, plan: &Plan) {
        let mut index = self.shared.index();
        let mut added = 0;
        if let Some(entry) = index.entries.get_mut(key).filter(|e| e.gen == plan.gen) {
            for &(a, b) in &plan.pieces {
                added += entry.ranges.insert(a, b);
            }
            entry.head_len = plan.head_len;
            entry.tail_len = plan.tail_len;
            entry.dirty = true;
        }
        index.bytes += added;
        index.dirty |= added > 0;
    }

    pub(super) fn pwrite(&self, key: &str, size: u64, at: u64, data: &[u8]) -> io::Result<()> {
        let end = at + data.len() as u64;
        for (part, offset, a, b) in split(size, at, end) {
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(self.shared.path(key, part.ext()))?;
            file.write_all_at(&data[(a - at) as usize..(b - at) as usize], offset)?;
        }
        Ok(())
    }

    fn delete_files(&self, key: &str) {
        for ext in ["head", "tail", "meta", "meta.tmp", "head.tmp", "tail.tmp"] {
            let _ = std::fs::remove_file(self.shared.path(key, ext));
        }
    }

    fn drop_entry(&self, key: &str) {
        self.shared.index().take(key);
        self.delete_files(key);
    }

    /// Applies remove, clear, poison and discard requests. False once the
    /// folder is removed: the writer then leaves the disk alone.
    fn controls(&mut self) -> bool {
        if self.shared.removed.load(Ordering::Relaxed) {
            return false;
        }
        let removal = self
            .shared
            .removal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(done) = removal {
            self.shared.removed.store(true, Ordering::Relaxed);
            {
                let mut index = self.shared.index();
                index.entries.clear();
                index.bytes = 0;
            }
            if let Err(e) = std::fs::remove_dir_all(&self.shared.dir) {
                if e.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(error = %e, "fast start: the store folder could not be deleted");
                }
            }
            let _ = done.send(());
            return false;
        }
        let (clear, remove) = {
            let mut index = self.shared.index();
            let clear = std::mem::take(&mut index.clear);
            let remove = std::mem::take(&mut index.remove);
            if clear {
                index.entries.clear();
                index.bytes = 0;
            }
            for key in &remove {
                index.take(key);
            }
            (clear, remove)
        };
        if clear {
            if let Ok(read) = std::fs::read_dir(&self.shared.dir) {
                for entry in read.flatten() {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        for key in remove {
            self.delete_files(&key);
        }
        true
    }

    /// Trims after a settings change, runs the max age sweep when due,
    /// keeps the budget, and writes changed meta when due (`force`: now).
    fn maintain(&mut self, force: bool) {
        let settings = self.shared.settings();
        let rescope = std::mem::take(&mut self.shared.index().rescope);
        if rescope {
            self.trim(&settings);
        }
        if rescope || self.last_sweep.is_none_or(|at| at.elapsed() >= SWEEP_EVERY) {
            self.sweep_age(&settings);
            self.last_sweep = Some(Instant::now());
        }
        self.evict(settings.fast_start_bytes);
        if force || self.last_flush.elapsed() >= FLUSH_EVERY {
            self.flush();
        }
    }

    /// Drops the stored bytes outside the current head and tail.
    fn trim(&mut self, settings: &Settings) {
        let jobs: Vec<(String, u64, Ranges)> = {
            let mut index = self.shared.index();
            let mut removed = 0;
            let mut jobs = Vec::new();
            for (key, entry) in index.entries.iter_mut() {
                let keep = entry.ranges.intersect(&scope(
                    entry.size,
                    settings.fast_start_head_bytes,
                    settings.fast_start_tail_bytes,
                ));
                if keep != entry.ranges {
                    removed += entry.ranges.total() - keep.total();
                    entry.ranges = keep.clone();
                    entry.head_len = settings.fast_start_head_bytes;
                    entry.tail_len = settings.fast_start_tail_bytes;
                    entry.dirty = true;
                    jobs.push((key.clone(), entry.size, keep));
                }
            }
            index.bytes -= removed;
            index.dirty |= !jobs.is_empty();
            jobs
        };
        for (key, size, keep) in jobs {
            if let Err(e) = self.rewrite(&key, size, &keep) {
                tracing::warn!(error = %e, "fast start: a trim failed; the entry is dropped");
                self.drop_entry(&key);
            }
        }
    }

    /// Writes new data files of entry `key` that hold only `keep`. The
    /// bytes keep their offsets, so a reader of the old file reads the
    /// same bytes.
    fn rewrite(&self, key: &str, size: u64, keep: &Ranges) -> io::Result<()> {
        let base = tail_base(size);
        for (part, lo, hi) in [(Part::Head, 0, base), (Part::Tail, base, size)] {
            let path = self.shared.path(key, part.ext());
            let ranges = keep.intersect(&[(lo, hi)]);
            if ranges.total() == 0 {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            let old = File::open(&path)?;
            let tmp_path = self.shared.path(key, &format!("{}.tmp", part.ext()));
            let tmp = File::create(&tmp_path)?;
            let mut buf = vec![0u8; CHUNK];
            for &(a, b) in ranges.as_slice() {
                let mut x = a;
                while x < b {
                    let n = (b - x).min(CHUNK as u64) as usize;
                    old.read_exact_at(&mut buf[..n], x - lo)?;
                    tmp.write_all_at(&buf[..n], x - lo)?;
                    x += n as u64;
                }
            }
            std::fs::rename(&tmp_path, &path)?;
        }
        Ok(())
    }

    fn sweep_age(&mut self, settings: &Settings) {
        if settings.fast_start_max_age_days == 0 {
            return;
        }
        let oldest = now_secs() - i64::from(settings.fast_start_max_age_days) * DAY_SECS;
        let old: Vec<String> = {
            let mut index = self.shared.index();
            let keys: Vec<String> = index
                .entries
                .iter()
                // An entry never played ages from when it was made.
                .filter(|(_, e)| {
                    let used = if e.last_used == 0 {
                        e.created_at
                    } else {
                        e.last_used
                    };
                    used < oldest
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in &keys {
                index.take(key);
            }
            keys
        };
        for key in old {
            self.delete_files(&key);
        }
    }

    /// Drops whole entries, least recently used first, until the store
    /// fits `budget`.
    fn evict(&mut self, budget: u64) {
        loop {
            let victim = {
                let mut index = self.shared.index();
                if index.bytes <= budget {
                    return;
                }
                let Some(key) = index
                    .entries
                    .iter()
                    .min_by_key(|(_, e)| (e.last_used, e.created_at, e.gen))
                    .map(|(k, _)| k.clone())
                else {
                    return;
                };
                index.take(&key);
                key
            };
            self.delete_files(&victim);
        }
    }

    /// Writes the meta of every changed entry (temp file, then rename).
    fn flush(&mut self) {
        self.last_flush = Instant::now();
        let metas: Vec<(String, Meta)> = {
            let mut index = self.shared.index();
            if !index.dirty {
                return;
            }
            index.dirty = false;
            index
                .entries
                .iter_mut()
                .filter(|(_, e)| e.dirty)
                .map(|(k, e)| {
                    e.dirty = false;
                    (k.clone(), e.meta())
                })
                .collect()
        };
        for (key, meta) in metas {
            if let Err(e) = self.write_meta(&key, &meta) {
                tracing::warn!(error = %e, "fast start: meta could not be written");
            }
        }
    }

    fn write_meta(&self, key: &str, meta: &Meta) -> io::Result<()> {
        let tmp = self.shared.path(key, "meta.tmp");
        std::fs::write(&tmp, serde_json::to_vec(meta).map_err(io::Error::other)?)?;
        std::fs::rename(&tmp, self.shared.path(key, "meta"))
    }
}
