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
use std::sync::{Arc, OnceLock};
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
        /// The provider's key (host, port, user name; no password).
        server: String,
        /// The file's layout (InfiniDysk's metadata blob, base64).
        layout: String,
        /// The file's size in bytes.
        size: u64,
        /// The file's path in the post.
        name: String,
    },
}

impl Marker {
    /// The file's size.
    pub fn size(&self) -> u64 {
        match self {
            Marker::Torrent { size, .. } | Marker::Usenet { size, .. } => *size,
        }
    }

    /// A stable id of the bytes (vod keys its metadata cache by it).
    pub fn version(&self) -> String {
        match self {
            Marker::Torrent {
                hash, file, size, ..
            } => format!("torrent-{hash}-{file}-{size}"),
            Marker::Usenet { layout, size, .. } => {
                use sha2::Digest as _;
                let digest = sha2::Sha256::digest(layout.as_bytes());
                format!("usenet-{}-{size}", hex::encode(&digest[..12]))
            }
        }
    }
}

/// Whether `rel_path` names a marker.
pub fn is_marker(rel_path: &str) -> bool {
    rel_path.to_ascii_lowercase().ends_with(MARKER_EXTENSION)
}

/// A seekable byte source an engine hands out (always used pinned).
pub trait Stream: AsyncRead + AsyncSeek + Send {}
impl<T: AsyncRead + AsyncSeek + Send> Stream for T {}

/// Opens readers for markers. The app installs one at start.
pub trait Opener: Send + Sync {
    /// A reader over the marker's bytes, and the runtime to drive it on.
    fn open(
        &self,
        marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), String>;
}

static OPENER: OnceLock<Arc<dyn Opener>> = OnceLock::new();

/// Installs the process's opener (the first call wins).
pub fn install(opener: Arc<dyn Opener>) {
    let _ = OPENER.set(opener);
}

/// The process's opener, if installed.
pub fn opener() -> Option<Arc<dyn Opener>> {
    OPENER.get().cloned()
}

thread_local! {
    /// The cancellation of the engine call running on this thread, if any.
    static READ_CANCEL: std::cell::RefCell<Option<tokio_util::sync::CancellationToken>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `f` (a blocking engine call) with `cancel` as the cancellation of
/// every on-demand file it opens on this thread. vod opens its source on the
/// calling thread, and its own context does not reach the source (vod opens
/// detached), so this is how a cancelled probe stops a download mid-read.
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

/// A blocking reader over an async stream, for vod's `read_at`.
pub struct BlockingReader {
    stream: Arc<tokio::sync::Mutex<Pin<Box<dyn Stream>>>>,
    runtime: tokio::runtime::Handle,
    size: u64,
    timeout: Duration,
    /// Once cancelled, a running read stops and later reads fail at once.
    cancel: Option<tokio_util::sync::CancellationToken>,
}

impl BlockingReader {
    /// A reader over `stream` of `size` bytes, driven on `runtime`.
    pub fn new(
        stream: Pin<Box<dyn Stream>>,
        runtime: tokio::runtime::Handle,
        size: u64,
    ) -> BlockingReader {
        BlockingReader {
            stream: Arc::new(tokio::sync::Mutex::new(stream)),
            runtime,
            size,
            timeout: READ_TIMEOUT,
            cancel: None,
        }
    }

    /// Stops reading when `cancel` fires.
    pub fn with_cancel(
        mut self,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> BlockingReader {
        self.cancel = cancel;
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

    /// Reads `buf.len()` bytes at `offset`, or fewer at the end of the file.
    /// Never call it from an async task: it blocks the thread.
    pub fn read_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
        if offset >= self.size {
            return Ok(0);
        }
        let cancel = self.cancel.clone().unwrap_or_default();
        if cancel.is_cancelled() {
            return Err(read_cancelled());
        }
        let want = buf.len().min((self.size - offset) as usize);
        let stream = Arc::clone(&self.stream);
        let timeout = self.timeout;
        let (tx, rx) = std::sync::mpsc::channel();
        self.runtime.spawn(async move {
            let read = tokio::time::timeout(timeout, async move {
                let mut s = stream.lock().await;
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

    #[test]
    fn markers_round_trip() {
        let m = Marker::Torrent {
            hash: "abc".into(),
            file: 2,
            size: 10,
            name: "a/b.mkv".into(),
        };
        let text = serde_json::to_string(&m).unwrap();
        assert!(text.contains("\"engine\":\"torrent\""), "{text}");
        assert_eq!(serde_json::from_str::<Marker>(&text).unwrap(), m);
        assert_eq!(m.size(), 10);
        assert!(is_marker("Film (2021)/Film (2021).KOWNIP-STREAM"));
        assert!(!is_marker("Film.mkv"));
    }

    #[test]
    fn a_blocking_reader_reads_ranges_and_times_out() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let data: Vec<u8> = (0..=255u8).cycle().take(10_000).collect();
        let reader = BlockingReader::new(
            Box::pin(std::io::Cursor::new(data.clone())),
            rt.handle().clone(),
            data.len() as u64,
        );
        let mut buf = vec![0u8; 100];
        assert_eq!(reader.read_at(&mut buf, 5_000).unwrap(), 100);
        assert_eq!(buf, data[5_000..5_100]);
        assert_eq!(
            reader.read_at(&mut buf, 9_950).unwrap(),
            50,
            "short at the end"
        );
        assert_eq!(&buf[..50], &data[9_950..]);
        assert_eq!(reader.read_at(&mut buf, 10_000).unwrap(), 0);

        // A stream that never answers times out.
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
        let stalled = BlockingReader::new(Box::pin(Stalled), rt.handle().clone(), 100)
            .with_timeout(Duration::from_millis(100));
        let err = stalled.read_at(&mut buf, 0).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
    }
}
