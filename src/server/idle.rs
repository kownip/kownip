//! The time limits of an HTTP/1.1 connection, which hyper cannot hold on its
//! own. Its one `header_read_timeout` runs from the moment it waits for a
//! request head, so it cannot be short for a slow head and long for an idle
//! kept-alive connection at once (measured: an idle connection closed at
//! 10.001 s). The limits here follow what a connection is doing:
//!
//! - a request head must be complete [`HEAD`] after its first byte arrived
//!   (a client that trickles bytes is cut then, whatever it sends);
//! - a connection with no request in flight and no traffic for [`IDLE`] is
//!   closed;
//! - while a request is in flight (its response, body included, is not
//!   finished) or after the connection became a WebSocket, neither applies.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::Notify;
use tokio::time::Instant;

/// The longest between the first byte of a request head and its end.
pub(super) const HEAD: Duration = Duration::from_secs(10);
/// The longest an HTTP/1.1 connection may sit without a request and without
/// traffic. A client that reuses a connection (a player between two range
/// requests) is quiet for longer than [`HEAD`], so this is a minute, as long as
/// the HTTP/2 ping.
pub(super) const IDLE: Duration = Duration::from_secs(60);

/// What the connection did last, shared by its socket, its requests and its
/// watcher.
pub(super) struct Activity {
    state: Mutex<State>,
    /// Woken when a deadline may have moved earlier.
    changed: Notify,
}

struct State {
    in_flight: usize,
    last: Instant,
    head_since: Option<Instant>,
    upgraded: bool,
}

/// What to do with a connection whose deadline passed.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Cut {
    /// A slow head: close at once.
    Head,
    /// Idle: finish and close.
    Idle,
}

impl Activity {
    pub(super) fn new() -> Arc<Activity> {
        Arc::new(Activity {
            state: Mutex::new(State {
                in_flight: 0,
                last: Instant::now(),
                head_since: None,
                upgraded: false,
            }),
            changed: Notify::new(),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self) {
        let mut s = self.state();
        s.last = Instant::now();
        if s.in_flight == 0 && s.head_since.is_none() && !s.upgraded {
            s.head_since = Some(s.last);
            drop(s);
            self.changed.notify_one();
        }
    }

    fn wrote(&self) {
        self.state().last = Instant::now();
    }

    /// A request head is complete and its handler starts. The guard ends it
    /// when the response, body included, is dropped.
    pub(super) fn begin(self: &Arc<Self>) -> Flight {
        let mut s = self.state();
        s.in_flight += 1;
        s.head_since = None;
        drop(s);
        self.changed.notify_one();
        Flight(Arc::clone(self))
    }

    /// The connection is handed over (a WebSocket): no limit of this module
    /// applies any more.
    pub(super) fn upgraded(&self) {
        self.state().upgraded = true;
        self.changed.notify_one();
    }

    /// The next time to look at the connection, and what then.
    pub(super) fn deadline(&self) -> Option<(Instant, Cut)> {
        let s = self.state();
        if s.upgraded || s.in_flight > 0 {
            return None;
        }
        Some(match s.head_since {
            Some(since) => (since + HEAD, Cut::Head),
            None => (s.last + IDLE, Cut::Idle),
        })
    }

    /// Resolves when a deadline may have moved earlier.
    pub(super) async fn changed(&self) {
        self.changed.notified().await;
    }
}

/// A request that is being answered.
pub(super) struct Flight(Arc<Activity>);

impl Drop for Flight {
    fn drop(&mut self) {
        let mut s = self.0.state();
        s.in_flight = s.in_flight.saturating_sub(1);
        s.last = Instant::now();
        drop(s);
        self.0.changed.notify_one();
    }
}

/// A connection's socket that reports its traffic to an [`Activity`].
pub(super) struct Tracked<I> {
    inner: I,
    activity: Arc<Activity>,
}

impl<I> Tracked<I> {
    pub(super) fn new(inner: I, activity: Arc<Activity>) -> Self {
        Tracked { inner, activity }
    }
}

impl<I: AsyncRead + Unpin> AsyncRead for Tracked<I> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(polled, Poll::Ready(Ok(()))) && buf.filled().len() > before {
            self.activity.read();
        }
        polled
    }
}

impl<I: AsyncWrite + Unpin> AsyncWrite for Tracked<I> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let polled = Pin::new(&mut self.inner).poll_write(cx, data);
        if matches!(polled, Poll::Ready(Ok(n)) if n > 0) {
            self.activity.wrote();
        }
        polled
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let polled = Pin::new(&mut self.inner).poll_write_vectored(cx, bufs);
        if matches!(polled, Poll::Ready(Ok(n)) if n > 0) {
            self.activity.wrote();
        }
        polled
    }
}
