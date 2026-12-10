//! Openers that serve a stream marker from memory, for the tests of this crate
//! and of the crates above it (feature `testing`).
use std::pin::Pin;
use std::sync::Arc;

use crate::storage::stream::{Marker, OpenError, Opener, Stream, Unavailable};

/// Serves a marker for file 3 of a torrent from `data` in memory.
pub struct CursorOpener {
    pub data: Vec<u8>,
    pub runtime: tokio::runtime::Handle,
}

#[async_trait::async_trait]
impl Opener for CursorOpener {
    async fn check(&self, _marker: &Marker) -> Result<(), Unavailable> {
        Ok(())
    }

    fn open(
        &self,
        marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        assert!(matches!(marker, Marker::Torrent { file: 3, .. }));
        Ok((
            Box::pin(std::io::Cursor::new(self.data.clone())),
            self.runtime.clone(),
        ))
    }
}

/// A download that delivers 1 KiB every 5 ms and counts what it delivered.
struct SlowStream {
    pos: u64,
    read: Arc<std::sync::atomic::AtomicUsize>,
    sleep: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl tokio::io::AsyncRead for SlowStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = &mut *self;
        let sleep = this.sleep.get_or_insert_with(|| {
            Box::pin(tokio::time::sleep(std::time::Duration::from_millis(5)))
        });
        std::task::ready!(std::future::Future::poll(sleep.as_mut(), cx));
        this.sleep = None;
        let n = buf.remaining().min(1024);
        buf.put_slice(&vec![0u8; n]);
        this.pos += n as u64;
        this.read.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
        std::task::Poll::Ready(Ok(()))
    }
}

impl tokio::io::AsyncSeek for SlowStream {
    fn start_seek(mut self: Pin<&mut Self>, to: std::io::SeekFrom) -> std::io::Result<()> {
        if let std::io::SeekFrom::Start(at) = to {
            self.pos = at;
        }
        Ok(())
    }
    fn poll_complete(
        self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<u64>> {
        std::task::Poll::Ready(Ok(self.pos))
    }
}

impl Stream for SlowStream {}

/// Opens a [`SlowStream`] for any marker; `read` counts the bytes delivered.
pub struct SlowOpener {
    pub read: Arc<std::sync::atomic::AtomicUsize>,
    pub runtime: tokio::runtime::Handle,
}

#[async_trait::async_trait]
impl Opener for SlowOpener {
    async fn check(&self, _marker: &Marker) -> Result<(), Unavailable> {
        Ok(())
    }

    fn open(
        &self,
        _marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        Ok((
            Box::pin(SlowStream {
                pos: 0,
                read: Arc::clone(&self.read),
                sleep: None,
            }),
            self.runtime.clone(),
        ))
    }
}
