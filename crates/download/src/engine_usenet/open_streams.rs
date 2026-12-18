//! The files streamed from one downloader, for its page: which file, since
//! when, how much its readers have read, and how many readers it has open.
//!
//! A file being played has up to `POOL_STREAMS` readers (vod's pool, see
//! `moss_vodengine::storage::stream`); the page shows the file once. The pool
//! closes a reader [`IDLE_CLOSE`](moss_vodengine::storage::stream::IDLE_CLOSE)
//! after its last read, so a file nobody reads leaves the list, though vod
//! may keep the file open.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use moss_vodengine::storage::stream::Stream;

use super::observe::Seconds;

/// Seconds of reads a file's rate keeps: twice the window it is averaged over.
const RATE_SECONDS: usize = 10;

/// One file streamed from the downloader, as its page shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamSnapshot {
    /// The library file it plays.
    pub file_id: String,
    /// The file's name in its release.
    pub name: String,
    /// When its first reader opened (of those since it last had none).
    pub opened_at: SystemTime,
    /// Bytes its readers have read since then.
    pub bytes_read: u64,
    /// Bytes its readers read per second over the last 5 whole seconds.
    pub rate_bytes_per_second: u64,
    /// Its readers open now.
    pub readers: usize,
}

/// A file with at least one open reader.
struct File {
    /// Orders the list: files are listed in the order they were opened.
    seq: u64,
    name: String,
    opened_at: SystemTime,
    readers: usize,
    counts: Arc<Counts>,
}

/// What a file's readers have read, shared by them.
struct Counts {
    bytes_read: AtomicU64,
    rate: Seconds,
}

/// The files streamed from one downloader.
#[derive(Default)]
pub(super) struct OpenStreams {
    next: AtomicU64,
    files: Mutex<HashMap<String, File>>,
}

impl OpenStreams {
    /// Counts `inner`, a reader of file `file_id` (named `name`), in the file's
    /// entry while it is open.
    pub(super) fn track(
        self: &Arc<Self>,
        file_id: &str,
        name: &str,
        inner: Pin<Box<dyn Stream>>,
    ) -> Pin<Box<dyn Stream>> {
        let counts = {
            let mut files = self.files.lock().expect("open streams");
            let file = files.entry(file_id.to_string()).or_insert_with(|| File {
                seq: self.next.fetch_add(1, Ordering::Relaxed),
                name: name.to_string(),
                opened_at: SystemTime::now(),
                readers: 0,
                counts: Arc::new(Counts {
                    bytes_read: AtomicU64::new(0),
                    rate: Seconds::new(Instant::now(), RATE_SECONDS),
                }),
            });
            file.readers += 1;
            Arc::clone(&file.counts)
        };
        Box::pin(Tracked {
            inner,
            counts,
            file_id: file_id.to_string(),
            streams: Arc::clone(self),
        })
    }

    /// The files with an open reader, in the order they were opened.
    pub(super) fn snapshot(&self) -> Vec<StreamSnapshot> {
        let now = Instant::now();
        let files = self.files.lock().expect("open streams");
        let mut listed: Vec<(u64, StreamSnapshot)> = files
            .iter()
            .map(|(file_id, f)| {
                (
                    f.seq,
                    StreamSnapshot {
                        file_id: file_id.clone(),
                        name: f.name.clone(),
                        opened_at: f.opened_at,
                        bytes_read: f.counts.bytes_read.load(Ordering::Relaxed),
                        rate_bytes_per_second: f.counts.rate.rate(now),
                        readers: f.readers,
                    },
                )
            })
            .collect();
        listed.sort_by_key(|(seq, _)| *seq);
        listed.into_iter().map(|(_, s)| s).collect()
    }
}

/// A playback reader counted in its file's entry until it is dropped.
struct Tracked {
    inner: Pin<Box<dyn Stream>>,
    counts: Arc<Counts>,
    file_id: String,
    streams: Arc<OpenStreams>,
}

impl Drop for Tracked {
    fn drop(&mut self) {
        let mut files = self.streams.files.lock().expect("open streams");
        if let Some(file) = files.get_mut(&self.file_id) {
            file.readers -= 1;
            if file.readers == 0 {
                files.remove(&self.file_id);
            }
        }
    }
}

impl tokio::io::AsyncRead for Tracked {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let polled = self.inner.as_mut().poll_read(cx, buf);
        let read = (buf.filled().len() - before) as u64;
        if read > 0 {
            self.counts.bytes_read.fetch_add(read, Ordering::Relaxed);
            self.counts.rate.add(Instant::now(), read);
        }
        polled
    }
}

impl tokio::io::AsyncSeek for Tracked {
    fn start_seek(mut self: Pin<&mut Self>, position: std::io::SeekFrom) -> std::io::Result<()> {
        self.inner.as_mut().start_seek(position)
    }

    fn poll_complete(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<u64>> {
        self.inner.as_mut().poll_complete(cx)
    }
}

impl Stream for Tracked {
    fn set_end(mut self: Pin<&mut Self>, end: u64) {
        self.inner.as_mut().set_end(end);
    }

    fn stop_ahead(mut self: Pin<&mut Self>) {
        self.inner.as_mut().stop_ahead();
    }
}
