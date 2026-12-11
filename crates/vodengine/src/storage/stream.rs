//! On-demand files: a small marker file in the library stands for a file
//! whose bytes come from a download engine as they are read.
//!
//! The importer writes `<name>.kownip-stream` where the video would go. The
//! scan treats it as a video file; when vod opens it, [`super::local`]
//! reads the marker and asks this module for a reader. vod picks the
//! container from the bytes, so the extension does not matter to it.
//!
//! vod reads synchronously on a blocking thread; the engines are async. Each
//! read is sent to the engine's runtime and waited for with a timeout, so a
//! stalled download fails one segment instead of hanging the request.

use std::io::SeekFrom;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};

/// The extension of a marker file, with its dot.
pub const MARKER_EXTENSION: &str = ".kownip-stream";

/// How long one read may wait for the engine.
pub const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// What a marker says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "engine", rename_all = "snake_case", deny_unknown_fields)]
pub enum Marker {
    /// A file of a torrent in the built-in torrent engine.
    Torrent {
        /// The info hash.
        hash: String,
        /// The file's index in the torrent.
        file: usize,
        /// The file's size in bytes.
        size: u64,
        /// The file's path in the torrent.
        name: String,
    },
    /// A file of a post, read through the built-in Usenet engine.
    Usenet {
        /// The file's layout (serialized Usenet source JSON).
        layout: String,
        /// The file's size in bytes.
        size: u64,
        /// The file's path in the post.
        name: String,
        /// The engine job (download id) the file came from. The PAR2 set
        /// and posted date are stored under it (`usenet_downloads`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<String>,
    },
}

impl Marker {
    /// The file's size.
    pub fn size(&self) -> u64 {
        match self {
            Marker::Torrent { size, .. } | Marker::Usenet { size, .. } => *size,
        }
    }

    /// The file's path in its release (torrent or post).
    pub fn name(&self) -> &str {
        match self {
            Marker::Torrent { name, .. } | Marker::Usenet { name, .. } => name,
        }
    }

    /// A stable id of the bytes (vod keys its metadata cache by it).
    pub fn version(&self) -> String {
        match self {
            Marker::Torrent {
                hash, file, size, ..
            } => format!("torrent-{hash}-{file}-{size}"),
            Marker::Usenet { layout, size, .. } => {
                format!("usenet-{}-{size}", layout_key(layout))
            }
        }
    }
}

/// A short hash of a Usenet marker's layout (12 bytes of SHA-256, hex). The
/// health check names a file by it when a read meets a missing article.
pub fn layout_key(layout: &str) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(layout.as_bytes());
    hex::encode(&digest[..12])
}

/// Whether `rel_path` names a marker.
pub fn is_marker(rel_path: &str) -> bool {
    rel_path.to_ascii_lowercase().ends_with(MARKER_EXTENSION)
}

/// The size the catalog records for the file at `path` with metadata `meta`:
/// a marker's stream size, else the size on disk. A marker that cannot be
/// read falls back to its size on disk.
///
/// The scan's change detection does not use this: it compares the on-disk
/// `version` (which holds the on-disk size), so a marker whose recorded size
/// is the stream size is not seen as changed.
pub fn recorded_size(path: &std::path::Path, meta: &std::fs::Metadata) -> u64 {
    if !is_marker(&path.to_string_lossy()) {
        return meta.len();
    }
    read_marker(path).map_or(meta.len(), |marker| marker.size())
}

/// Parses a marker JSON document, rejecting unknown fields.
pub fn parse_marker(text: &str) -> Result<Marker, serde_json::Error> {
    serde_json::from_str(text)
}

/// The marker at `path`, or `None` when it cannot be read or parsed.
/// Reads only the small marker file, never the stream.
pub fn read_marker(path: &std::path::Path) -> Option<Marker> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_marker(&text).ok()
}

/// A seekable byte source an engine hands out (always used pinned).
pub trait Stream: AsyncRead + AsyncSeek + Send {
    /// The caller reads no further than `end` until the next call, so a
    /// stream that reads ahead fetches nothing past it. The default ignores
    /// it (the stream has no read-ahead to bound).
    fn set_end(self: Pin<&mut Self>, end: u64) {
        let _ = end;
    }
}

/// An in-memory stream.
impl<T: AsRef<[u8]> + Unpin + Send> Stream for std::io::Cursor<T> {}

/// A stream whose read-ahead cannot be bounded: `set_end` is ignored.
pub struct Unbounded<T>(pub T);

impl<T: AsyncRead + Unpin> AsyncRead for Unbounded<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl<T: AsyncSeek + Unpin> AsyncSeek for Unbounded<T> {
    fn start_seek(mut self: Pin<&mut Self>, position: SeekFrom) -> std::io::Result<()> {
        Pin::new(&mut self.0).start_seek(position)
    }

    fn poll_complete(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<u64>> {
        Pin::new(&mut self.0).poll_complete(cx)
    }
}

impl<T: AsyncRead + AsyncSeek + Unpin + Send> Stream for Unbounded<T> {}

/// Why an on-demand file cannot be read now. The reason is about the
/// file's source (the download engine or provider), not the file: the same
/// file plays again once the source is back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unavailable {
    /// No download engine is running in this process (no opener installed).
    EngineStopped,
    /// The Usenet provider the marker names is no longer set up.
    ProviderRemoved,
    /// The built-in torrent client is gone, or its engine no longer has the
    /// torrent.
    TorrentRemoved,
    /// Opening failed for a reason that may pass: a connection, a login or a
    /// time-out.
    ProviderUnreachable,
}

impl Unavailable {
    /// The stable key clients steer on (`details.reason` of the API error).
    pub fn reason(self) -> &'static str {
        match self {
            Unavailable::EngineStopped => "engine_stopped",
            Unavailable::ProviderRemoved => "provider_removed",
            Unavailable::TorrentRemoved => "torrent_removed",
            Unavailable::ProviderUnreachable => "provider_unreachable",
        }
    }

    /// A plain sentence for a person. It names no host or secret.
    pub fn message(self) -> &'static str {
        match self {
            Unavailable::EngineStopped => "The download engine that streams this file is not running.",
            Unavailable::ProviderRemoved => {
                "The Usenet provider this file streams from is no longer set up. Add it again to play the file."
            }
            Unavailable::TorrentRemoved => {
                "The torrent this file streams from is no longer in the built-in torrent client."
            }
            Unavailable::ProviderUnreachable => {
                "The source of this file cannot be reached right now. Try again later."
            }
        }
    }
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for Unavailable {}

/// Why a marker's source or format cannot play now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckError {
    /// The file's download source is not available (see [`Unavailable`]).
    Unavailable(Unavailable),
    /// The marker file or its stream layout cannot be read by this build.
    InvalidMarker(String),
}

impl std::fmt::Display for CheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CheckError::Unavailable(u) => write!(f, "{}", u.message()),
            CheckError::InvalidMarker(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for CheckError {}

impl From<Unavailable> for CheckError {
    fn from(u: Unavailable) -> CheckError {
        CheckError::Unavailable(u)
    }
}

/// Why [`Opener::open`] gave no reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The file's source is not available (see [`Unavailable`]).
    Unavailable(Unavailable),
    /// Anything else (a bad layout, an engine error). The text names no
    /// secret.
    Failed(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Unavailable(u) => write!(f, "{}", u.message()),
            OpenError::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for OpenError {}

impl From<Unavailable> for OpenError {
    fn from(u: Unavailable) -> OpenError {
        OpenError::Unavailable(u)
    }
}

/// Opens readers for markers. The app installs one at start.
#[async_trait::async_trait]
pub trait Opener: Send + Sync {
    /// Whether the marker's source is set up and its layout can be read,
    /// without network: a provider that is gone or an invalid marker answers
    /// at once instead of after a failed open.
    async fn check(&self, marker: &Marker) -> Result<(), CheckError>;

    /// A reader over the marker's bytes, and the runtime to drive it on.
    /// It blocks the thread: never call it from an async task.
    fn open(
        &self,
        marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError>;
}

/// [`Opener::check`] on `opener`; no opener is [`Unavailable::EngineStopped`].
pub async fn check(marker: &Marker, opener: Option<&Arc<dyn Opener>>) -> Result<(), CheckError> {
    match opener {
        Some(opener) => opener.check(marker).await,
        None => Err(Unavailable::EngineStopped.into()),
    }
}

thread_local! {
    /// The cancellation of the engine call running on this thread, if any.
    static READ_CANCEL: std::cell::RefCell<Option<tokio_util::sync::CancellationToken>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `f` (a blocking read path) with `cancel` as the cancellation of
/// every on-demand read it makes on this thread, so a reader whose client
/// went away stops a download mid-read. Reads made for vod take vod's read
/// context instead (see `StreamedFile`), which knows when a load several
/// requests share may stop.
pub fn with_read_cancel<R>(
    cancel: tokio_util::sync::CancellationToken,
    f: impl FnOnce() -> R,
) -> R {
    struct Restore(Option<tokio_util::sync::CancellationToken>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            READ_CANCEL.with(|slot| *slot.borrow_mut() = previous);
        }
    }
    let previous = READ_CANCEL.with(|slot| slot.borrow_mut().replace(cancel));
    let _restore = Restore(previous);
    f()
}

/// The cancellation [`with_read_cancel`] set for this thread.
pub fn read_cancel() -> Option<tokio_util::sync::CancellationToken> {
    READ_CANCEL.with(|slot| slot.borrow().clone())
}

/// Opens another stream over the same bytes, for [`BlockingReader`]'s pool.
pub type Reopen = Arc<dyn Fn() -> Result<Pin<Box<dyn Stream>>, String> + Send + Sync>;

/// The most streams one on-demand file keeps open.
///
/// vod shares one open file per asset, so every request for the asset reads
/// through the same [`BlockingReader`]. A stream keeps one read-ahead window
/// (`SegmentReader` cancels its fetches on a far seek), so two
/// segment builds at different places would reset each other's window on
/// every read. With a pool each build keeps its own stream. The engines share
/// one download budget, so more streams do not mean more memory in flight.
pub const POOL_STREAMS: usize = 4;

/// A read this far past a stream's last read still goes to that stream (its
/// read-ahead covers it, or reaches it soon).
pub const NEAR_AHEAD: u64 = 64 << 20;

/// A read this far before a stream's last read still goes to that stream (a
/// small step back is served from what it already holds).
pub const NEAR_BEHIND: u64 = 1 << 20;

/// An extra stream unused this long is closed, so it stops reading ahead.
pub const IDLE_CLOSE: Duration = Duration::from_secs(30);

/// A stream of the pool, locked by the read using it.
type SharedStream = Arc<tokio::sync::Mutex<Pin<Box<dyn Stream>>>>;

/// One stream of the pool.
struct Slot {
    id: u64,
    stream: SharedStream,
    /// Where the last read given to it ends.
    end: u64,
    /// Reads given to it that have not finished.
    busy: usize,
    /// When it was last given a read (for least recently used).
    used: u64,
    /// When its last read finished.
    idle_since: std::time::Instant,
}

#[derive(Default)]
struct Pool {
    slots: Vec<Slot>,
    /// The stream for small reads ([`BlockingReader::read_small`]), apart
    /// from the read-ahead streams so it never resets their windows.
    point: Option<Slot>,
    /// Streams being opened (they count against the limit).
    opening: usize,
    tick: u64,
    next_id: u64,
    closed: bool,
}

impl Pool {
    fn push(&mut self, stream: Pin<Box<dyn Stream>>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.slots.push(Slot {
            id,
            stream: Arc::new(tokio::sync::Mutex::new(stream)),
            end: 0,
            busy: 0,
            used: 0,
            idle_since: std::time::Instant::now(),
        });
        id
    }

    /// Gives slot `id` the read `offset..end`.
    fn take(&mut self, id: u64, end: u64) -> SharedStream {
        self.tick += 1;
        let tick = self.tick;
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.id == id)
            .expect("the slot is in the pool");
        slot.busy += 1;
        slot.used = tick;
        slot.end = end;
        Arc::clone(&slot.stream)
    }

    /// The idle slot whose last read ends nearest `offset`, within reach.
    fn nearest_idle(&self, offset: u64) -> Option<u64> {
        self.slots
            .iter()
            .filter(|s| s.busy == 0)
            .filter_map(|s| {
                let distance = if offset >= s.end {
                    (offset - s.end <= NEAR_AHEAD).then_some(offset - s.end)
                } else {
                    (s.end - offset <= NEAR_BEHIND).then_some(s.end - offset)
                };
                distance.map(|d| (d, s.id))
            })
            .min()
            .map(|(_, id)| id)
    }

    /// The least recently used slot, idle ones first.
    fn least_recent(&self) -> Option<u64> {
        self.slots
            .iter()
            .min_by_key(|s| (s.busy > 0, s.used))
            .map(|s| s.id)
    }

    /// Takes out extra slots idle for [`IDLE_CLOSE`]; one slot always stays.
    /// The point stream goes too when idle that long.
    fn take_stale(&mut self, now: std::time::Instant) -> Vec<Slot> {
        let mut stale = Vec::new();
        if self.point.as_ref().is_some_and(|p| {
            p.busy == 0 && now.saturating_duration_since(p.idle_since) >= IDLE_CLOSE
        }) {
            stale.extend(self.point.take());
        }
        let mut i = 0;
        while i < self.slots.len() {
            let s = &self.slots[i];
            if self.slots.len() > 1
                && s.busy == 0
                && now.saturating_duration_since(s.idle_since) >= IDLE_CLOSE
            {
                stale.push(self.slots.remove(i));
            } else {
                i += 1;
            }
        }
        stale
    }
}

/// Marks a slot's read as finished when dropped (also when the read task is
/// cancelled or panics).
struct Busy {
    pool: Arc<std::sync::Mutex<Pool>>,
    id: u64,
}

impl Drop for Busy {
    fn drop(&mut self) {
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        let Pool { slots, point, .. } = &mut *pool;
        if let Some(slot) = slots
            .iter_mut()
            .chain(point.as_mut())
            .find(|s| s.id == self.id)
        {
            slot.busy = slot.busy.saturating_sub(1);
            slot.idle_since = std::time::Instant::now();
        }
    }
}

/// A blocking reader over async streams, for vod's `read_at`.
///
/// It holds a small pool of streams over the same bytes (see
/// [`POOL_STREAMS`]): each read goes to the idle stream whose last read ends
/// nearest the offset; failing that a new stream is opened (up to the limit);
/// failing that the least recently used idle stream; and when all are busy,
/// the read waits for the least recently used one.
///
/// A read stops when the [`read_cancel`] of the calling thread fires. The
/// token is read at every call, not kept from the open: vod shares one open
/// file across requests, so a token kept from the request that opened it
/// would end the reads of every later request.
pub struct BlockingReader {
    pool: Arc<std::sync::Mutex<Pool>>,
    reopen: Option<Reopen>,
    max_streams: usize,
    runtime: tokio::runtime::Handle,
    size: u64,
    timeout: Duration,
}

impl BlockingReader {
    /// A reader over `stream` of `size` bytes, driven on `runtime`.
    pub fn new(
        stream: Pin<Box<dyn Stream>>,
        runtime: tokio::runtime::Handle,
        size: u64,
    ) -> BlockingReader {
        let mut pool = Pool::default();
        pool.push(stream);
        BlockingReader {
            pool: Arc::new(std::sync::Mutex::new(pool)),
            reopen: None,
            max_streams: 1,
            runtime,
            size,
            timeout: READ_TIMEOUT,
        }
    }

    /// Opens up to `max_streams` streams in all with `reopen`, as reads at
    /// different places need them.
    pub fn with_pool(mut self, reopen: Reopen, max_streams: usize) -> BlockingReader {
        self.reopen = Some(reopen);
        self.max_streams = max_streams.max(1);
        self
    }

    /// Sets the read timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> BlockingReader {
        self.timeout = timeout;
        self
    }

    /// The size in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The number of open streams.
    pub fn streams(&self) -> usize {
        self.lock().slots.len()
    }

    /// Closes every stream; later reads fail.
    pub fn close(&self) {
        let slots = {
            let mut pool = self.lock();
            pool.closed = true;
            let mut slots = std::mem::take(&mut pool.slots);
            slots.extend(pool.point.take());
            slots
        };
        self.drop_on_runtime(slots);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Pool> {
        self.pool.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drops streams on the engine's runtime (an engine's reader may expect
    /// to be dropped there).
    fn drop_on_runtime(&self, slots: Vec<Slot>) {
        if !slots.is_empty() {
            self.runtime.spawn(async move { drop(slots) });
        }
    }

    /// Picks the stream for the read `offset..offset + len` and marks it busy.
    fn pick(&self, offset: u64, len: u64) -> std::io::Result<(u64, SharedStream)> {
        let end = offset + len;
        let mut may_open = self.reopen.is_some();
        loop {
            let mut pool = self.lock();
            if pool.closed {
                return Err(std::io::Error::other("the file is closed"));
            }
            let stale = pool.take_stale(std::time::Instant::now());
            if let Some(id) = pool.nearest_idle(offset) {
                let stream = pool.take(id, end);
                drop(pool);
                self.drop_on_runtime(stale);
                return Ok((id, stream));
            }
            if may_open && pool.slots.len() + pool.opening < self.max_streams {
                pool.opening += 1;
                drop(pool);
                self.drop_on_runtime(stale);
                let reopen = self.reopen.as_ref().expect("may_open needs reopen");
                let opened = reopen();
                let mut pool = self.lock();
                pool.opening -= 1;
                match opened {
                    Ok(stream) if !pool.closed => {
                        let id = pool.push(stream);
                        return Ok((id, pool.take(id, end)));
                    }
                    Ok(_) => continue,
                    Err(error) => {
                        tracing::warn!(%error, "stream: could not open another reader");
                        may_open = false;
                        continue;
                    }
                }
            }
            if let Some(id) = pool.least_recent() {
                let stream = pool.take(id, end);
                drop(pool);
                self.drop_on_runtime(stale);
                return Ok((id, stream));
            }
            // Every slot was stale and the pool is empty: only possible with
            // a reopen, which the next round uses.
            drop(pool);
            self.drop_on_runtime(stale);
            if !may_open {
                return Err(std::io::Error::other("no stream is open"));
            }
        }
    }

    /// The point stream, marked busy; opened on first use. `None` when no
    /// stream can be opened for it (no reopen, or the engine refused).
    fn pick_point(&self) -> std::io::Result<Option<(u64, SharedStream)>> {
        let Some(reopen) = self.reopen.as_ref() else {
            return Ok(None);
        };
        let take = |pool: &mut Pool| {
            pool.tick += 1;
            let tick = pool.tick;
            pool.point.as_mut().map(|p| {
                p.busy += 1;
                p.used = tick;
                (p.id, Arc::clone(&p.stream))
            })
        };
        let mut pool = self.lock();
        if pool.closed {
            return Err(std::io::Error::other("the file is closed"));
        }
        let stale = pool.take_stale(std::time::Instant::now());
        let found = take(&mut pool);
        drop(pool);
        self.drop_on_runtime(stale);
        if found.is_some() {
            return Ok(found);
        }
        let opened = match reopen() {
            Ok(stream) => stream,
            Err(error) => {
                tracing::warn!(%error, "stream: could not open a reader for small reads");
                return Ok(None);
            }
        };
        let mut pool = self.lock();
        if pool.closed {
            return Err(std::io::Error::other("the file is closed"));
        }
        if pool.point.is_none() {
            let id = pool.next_id;
            pool.next_id += 1;
            pool.point = Some(Slot {
                id,
                stream: Arc::new(tokio::sync::Mutex::new(opened)),
                end: 0,
                busy: 0,
                used: 0,
                idle_since: std::time::Instant::now(),
            });
            Ok(take(&mut pool))
        } else {
            // Another small read opened it meanwhile.
            let found = take(&mut pool);
            drop(pool);
            self.runtime.spawn(async move { drop(opened) });
            Ok(found)
        }
    }

    /// Reads `buf.len()` bytes at `offset`, or fewer at the end of the file.
    /// Never call it from an async task: it blocks the thread.
    pub fn read_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
        if offset >= self.size {
            return Ok(0);
        }
        let cancel = read_cancel().unwrap_or_default();
        if cancel.is_cancelled() {
            return Err(read_cancelled());
        }
        let want = buf.len().min((self.size - offset) as usize);
        let (id, stream) = self.pick(offset, want as u64)?;
        self.read_on(stream, id, buf, offset, want, false, cancel)
    }

    /// [`read_at`](Self::read_at) for a small read on its own (a subtitle
    /// block, a cluster head): it goes to the point stream, bounded to these
    /// bytes, so the download fetches only the segments they are in and no
    /// read-ahead stream moves. Without a reopen it is a plain `read_at`.
    pub fn read_small(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
        if offset >= self.size {
            return Ok(0);
        }
        let cancel = read_cancel().unwrap_or_default();
        if cancel.is_cancelled() {
            return Err(read_cancelled());
        }
        let want = buf.len().min((self.size - offset) as usize);
        match self.pick_point()? {
            Some((id, stream)) => self.read_on(stream, id, buf, offset, want, true, cancel),
            None => self.read_at(buf, offset),
        }
    }

    /// Reads `want` bytes at `offset` from `stream` (slot `id`, marked busy),
    /// bounded to them when `bounded`.
    #[allow(clippy::too_many_arguments)]
    fn read_on(
        &self,
        stream: SharedStream,
        id: u64,
        buf: &mut [u8],
        offset: u64,
        want: usize,
        bounded: bool,
        cancel: tokio_util::sync::CancellationToken,
    ) -> std::io::Result<usize> {
        let busy = Busy {
            pool: Arc::clone(&self.pool),
            id,
        };
        let timeout = self.timeout;
        let (tx, rx) = std::sync::mpsc::channel();
        self.runtime.spawn(async move {
            let read = tokio::time::timeout(timeout, async move {
                let mut s = stream.lock().await;
                if bounded {
                    s.as_mut().set_end(offset + want as u64);
                }
                s.seek(SeekFrom::Start(offset)).await?;
                let mut out = vec![0u8; want];
                s.read_exact(&mut out).await?;
                Ok::<Vec<u8>, std::io::Error>(out)
            });
            let result = tokio::select! {
                read = read => read.unwrap_or_else(|_| {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "the download did not deliver the bytes in time",
                    ))
                }),
                _ = cancel.cancelled() => Err(read_cancelled()),
            };
            // Free the slot before the caller sees the bytes, so its next
            // (sequential) read finds this stream idle.
            drop(busy);
            let _ = tx.send(result);
        });
        let bytes = rx
            .recv_timeout(timeout + Duration::from_secs(5))
            .map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::TimedOut, "the read was lost")
            })??;
        buf[..bytes.len()].copy_from_slice(&bytes);
        Ok(bytes.len())
    }
}

fn read_cancelled() -> std::io::Error {
    std::io::Error::other("the read was cancelled")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A generated file of `size` bytes that counts how often a read had to
    /// jump (seek away from where the previous read on it ended).
    struct Counted {
        pos: u64,
        last_end: Option<u64>,
        jumps: Arc<std::sync::atomic::AtomicUsize>,
        bytes: Arc<std::sync::atomic::AtomicUsize>,
        size: u64,
    }

    impl AsyncRead for Counted {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            let n = (buf.remaining() as u64).min(self.size - self.pos) as usize;
            let pos = self.pos;
            let bytes: Vec<u8> = (0..n as u64).map(|i| ((pos + i) % 251) as u8).collect();
            buf.put_slice(&bytes);
            self.pos += n as u64;
            self.last_end = Some(self.pos);
            self.bytes.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
            std::task::Poll::Ready(Ok(()))
        }
    }

    impl AsyncSeek for Counted {
        fn start_seek(mut self: Pin<&mut Self>, to: SeekFrom) -> std::io::Result<()> {
            let SeekFrom::Start(at) = to else {
                unreachable!("only absolute seeks")
            };
            if self.last_end.is_some_and(|end| end != at) {
                self.jumps.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            self.pos = at;
            Ok(())
        }
        fn poll_complete(
            self: Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<u64>> {
            std::task::Poll::Ready(Ok(self.pos))
        }
    }

    impl Stream for Counted {}

    struct Counters {
        opened: Arc<std::sync::atomic::AtomicUsize>,
        jumps: Arc<std::sync::atomic::AtomicUsize>,
        bytes: Arc<std::sync::atomic::AtomicUsize>,
    }

    /// A pooled reader over a [`Counted`] file of `size` bytes.
    fn counted_reader(rt: &tokio::runtime::Runtime, size: u64) -> (BlockingReader, Counters) {
        let counters = Counters {
            opened: Arc::default(),
            jumps: Arc::default(),
            bytes: Arc::default(),
        };
        let (opened, jumps, bytes) = (
            Arc::clone(&counters.opened),
            Arc::clone(&counters.jumps),
            Arc::clone(&counters.bytes),
        );
        let open = move || -> Pin<Box<dyn Stream>> {
            opened.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(Counted {
                pos: 0,
                last_end: None,
                jumps: Arc::clone(&jumps),
                bytes: Arc::clone(&bytes),
                size,
            })
        };
        let first = open();
        let reader = BlockingReader::new(first, rt.handle().clone(), size)
            .with_pool(Arc::new(move || Ok(open())), POOL_STREAMS);
        (reader, counters)
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    /// Two segment builds far apart in one file, reading in turn: each keeps
    /// its own stream, so neither read ever makes a stream jump (which is what
    /// resets an engine's read-ahead window).
    #[test]
    fn interleaved_far_reads_keep_their_own_stream() {
        use std::sync::atomic::Ordering::SeqCst;
        let rt = runtime();
        let size = 1u64 << 30;
        let (reader, counters) = counted_reader(&rt, size);
        let chunk = 1usize << 20;
        let mut buf = vec![0u8; chunk];
        let (mut a, mut b) = (0u64, 600u64 << 20);
        for _ in 0..20 {
            for at in [&mut a, &mut b] {
                assert_eq!(reader.read_at(&mut buf, *at).unwrap(), chunk);
                assert_eq!(buf[0], (*at % 251) as u8);
                *at += chunk as u64;
            }
        }
        assert_eq!(counters.opened.load(SeqCst), 2, "one stream per build");
        assert_eq!(reader.streams(), 2);
        assert_eq!(counters.jumps.load(SeqCst), 0, "no stream had to jump");

        // A third and fourth place get their own streams; a fifth reuses
        // the least recently used one (the pool never passes its limit).
        for at in [200u64 << 20, 400 << 20, 800 << 20] {
            reader.read_at(&mut buf, at).unwrap();
        }
        assert_eq!(counters.opened.load(SeqCst), POOL_STREAMS);
        assert_eq!(reader.streams(), POOL_STREAMS);
        assert_eq!(
            counters.jumps.load(SeqCst),
            1,
            "only the fifth place jumped"
        );

        // A small step back stays on the same stream.
        let back = (800u64 << 20) + chunk as u64 - 4096;
        reader.read_at(&mut buf, back).unwrap();
        assert_eq!(counters.jumps.load(SeqCst), 2, "a step back is one jump");
        assert_eq!(
            counters.opened.load(SeqCst),
            POOL_STREAMS,
            "and no new stream"
        );

        reader.close();
        assert_eq!(reader.streams(), 0);
        assert!(
            reader.read_at(&mut buf, 0).is_err(),
            "a closed reader fails"
        );
    }

    /// A fired read cancellation stops the reads of the calling thread at
    /// once, and only of that thread.
    #[test]
    fn a_fired_read_cancel_stops_reading() {
        use std::sync::atomic::Ordering::SeqCst;
        let rt = runtime();
        let (reader, counters) = counted_reader(&rt, 1 << 20);
        let mut buf = vec![0u8; 1024];
        let token = tokio_util::sync::CancellationToken::new();
        let read = with_read_cancel(token.clone(), || reader.read_at(&mut buf, 0));
        assert_eq!(read.unwrap(), 1024, "reads go on until the token fires");
        token.cancel();
        let before = counters.bytes.load(SeqCst);
        let err = with_read_cancel(token.clone(), || reader.read_at(&mut buf, 1024)).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Other);
        assert_eq!(err.to_string(), "the read was cancelled");
        assert_eq!(counters.bytes.load(SeqCst), before, "nothing was read");
        // Another request (no token here) still reads the shared file.
        assert_eq!(reader.read_at(&mut buf, 1024).unwrap(), 1024);
    }

    /// A read under way ends when the token fires, before its timeout.
    #[test]
    fn a_read_under_way_stops_when_cancelled() {
        struct Stalled;
        impl AsyncRead for Stalled {
            fn poll_read(
                self: Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
                _: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Pending
            }
        }
        impl Stream for Stalled {}
        impl AsyncSeek for Stalled {
            fn start_seek(self: Pin<&mut Self>, _: SeekFrom) -> std::io::Result<()> {
                Ok(())
            }
            fn poll_complete(
                self: Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
            ) -> std::task::Poll<std::io::Result<u64>> {
                std::task::Poll::Ready(Ok(0))
            }
        }
        let rt = runtime();
        let reader = BlockingReader::new(Box::pin(Stalled), rt.handle().clone(), 100);
        let token = tokio_util::sync::CancellationToken::new();
        let firing = token.clone();
        rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            firing.cancel();
        });
        let started = std::time::Instant::now();
        let mut buf = vec![0u8; 10];
        let err = with_read_cancel(token, || reader.read_at(&mut buf, 0)).unwrap_err();
        assert_eq!(err.to_string(), "the read was cancelled");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(reader.streams(), 1, "the pool keeps its stream");
    }
}
