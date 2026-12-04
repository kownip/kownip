//! Positioned reads from a plain thread, for callers that cannot await (vod).

use std::io::{self, SeekFrom};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

/// Drives an async reader ([`SegmentReader`](super::SegmentReader),
/// [`MemberReader`](crate::usenet::archive::MemberReader)) on a runtime from a thread
/// outside it. The reader's read-ahead runs on the runtime between calls.
pub struct BlockingReader<R> {
    inner: R,
    runtime: Handle,
}

impl<R: AsyncRead + AsyncSeek + Unpin> BlockingReader<R> {
    #[must_use]
    pub const fn new(inner: R, runtime: Handle) -> Self {
        Self { inner, runtime }
    }

    /// Reads `buf.len()` bytes at `offset`, or fewer at the end of the file. Fails with
    /// [`io::ErrorKind::Interrupted`] as soon as `cancel` fires; the next call seeks
    /// afresh, so a cancelled read leaves the reader usable.
    ///
    /// # Panics
    /// When called from inside an async task: it blocks the thread.
    pub fn read_at(
        &mut self,
        offset: u64,
        buf: &mut [u8],
        cancel: &CancellationToken,
    ) -> io::Result<usize> {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let inner = &mut self.inner;
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(cancelled()),
                read = read_full(inner, offset, buf) => read,
            }
        })
    }

    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    pub fn into_inner(self) -> R {
        self.inner
    }
}

async fn read_full<R: AsyncRead + AsyncSeek + Unpin>(
    inner: &mut R,
    offset: u64,
    buf: &mut [u8],
) -> io::Result<usize> {
    inner.seek(SeekFrom::Start(offset)).await?;
    let mut filled = 0;
    while filled < buf.len() {
        match inner.read(&mut buf[filled..]).await? {
            0 => break,
            n => filled += n,
        }
    }
    Ok(filled)
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "read cancelled")
}
