//! The playback streams open on one downloader, for its page: which file each
//! reads, since when, and how much it has read.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use moss_vodengine::storage::stream::Stream;

use super::observe::Seconds;

/// Seconds of reads a stream's rate keeps: twice the window it is averaged over.
const RATE_SECONDS: usize = 10;

/// One open playback stream as the downloader's page shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamSnapshot {
    /// The library file it plays.
    pub file_id: String,
    /// The file's name in its release.
    pub name: String,
    /// When it was opened.
    pub opened_at: SystemTime,
    /// Bytes the player has read from it.
    pub bytes_read: u64,
    /// Bytes read per second over the last 5 whole seconds.
    pub rate_bytes_per_second: u64,
}

struct Entry {
    file_id: String,
    name: String,
    opened_at: SystemTime,
    bytes_read: AtomicU64,
    rate: Seconds,
}

/// The open playback streams of one downloader.
#[derive(Default)]
pub(super) struct OpenStreams {
    next: AtomicU64,
    open: Mutex<HashMap<u64, Arc<Entry>>>,
}

impl OpenStreams {
    /// Lists `inner` (file `file_id`, named `name`) while it is open.
    pub(super) fn track(
        self: &Arc<Self>,
        file_id: &str,
        name: &str,
        inner: Pin<Box<dyn Stream>>,
    ) -> Pin<Box<dyn Stream>> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let entry = Arc::new(Entry {
            file_id: file_id.to_string(),
            name: name.to_string(),
            opened_at: SystemTime::now(),
            bytes_read: AtomicU64::new(0),
            rate: Seconds::new(Instant::now(), RATE_SECONDS),
        });
        self.open
            .lock()
            .expect("open streams")
            .insert(id, Arc::clone(&entry));
        Box::pin(Tracked {
            inner,
            entry,
            id,
            streams: Arc::clone(self),
        })
    }

    /// The open streams, the oldest first.
    pub(super) fn snapshot(&self) -> Vec<StreamSnapshot> {
        let now = Instant::now();
        let mut open: Vec<(u64, StreamSnapshot)> = self
            .open
            .lock()
            .expect("open streams")
            .iter()
            .map(|(id, e)| {
                (
                    *id,
                    StreamSnapshot {
                        file_id: e.file_id.clone(),
                        name: e.name.clone(),
                        opened_at: e.opened_at,
                        bytes_read: e.bytes_read.load(Ordering::Relaxed),
                        rate_bytes_per_second: e.rate.rate(now),
                    },
                )
            })
            .collect();
        open.sort_by_key(|(id, _)| *id);
        open.into_iter().map(|(_, s)| s).collect()
    }
}

/// A playback stream listed in [`OpenStreams`] until it is dropped.
struct Tracked {
    inner: Pin<Box<dyn Stream>>,
    entry: Arc<Entry>,
    id: u64,
    streams: Arc<OpenStreams>,
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.streams
            .open
            .lock()
            .expect("open streams")
            .remove(&self.id);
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
            self.entry.bytes_read.fetch_add(read, Ordering::Relaxed);
            self.entry.rate.add(Instant::now(), read);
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
}
