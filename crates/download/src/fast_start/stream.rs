//! [`FastStart`]: an engine stream that reads what the store holds from disk
//! and copies what the engine returns in scope into the store.

use std::future::Future as _;
use std::io::{self, SeekFrom};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncSeek, ReadBuf};
use tokio::task::JoinHandle;

use super::store::CHUNK;
use super::Store;
use moss_vodengine::storage::stream::Stream;

/// Starts what counts the stream as engine activity; the value lives as
/// long as the stream.
pub type StartActivity = Box<dyn FnOnce() -> Box<dyn Send> + Send>;

enum State {
    Idle,
    /// A disk read of the store at the position.
    Disk(JoinHandle<io::Result<Option<Vec<u8>>>>),
    /// Bytes read from disk, not yet given out.
    Ready {
        data: Vec<u8>,
        off: usize,
    },
    /// An engine seek in flight.
    Seek,
}

/// An engine stream of one file behind the fast start store.
///
/// Reads at filled positions come from disk and never touch the engine.
/// Other reads go to the engine, which is seeked only when its position
/// differs and is told to read no further than the next filled range. The
/// engine activity starts at the first engine read.
pub struct FastStart {
    store: Arc<Store>,
    key: String,
    size: u64,
    engine: Pin<Box<dyn Stream>>,
    /// Where the engine reads next.
    engine_pos: u64,
    /// The end last given to the engine.
    engine_end: Option<u64>,
    pos: u64,
    /// The end the caller set.
    end: Option<u64>,
    state: State,
    start_activity: Option<StartActivity>,
    /// Held, not read: it counts the stream while it lives.
    _activity: Option<Box<dyn Send>>,
    /// A disk read failed at this position: the engine serves it.
    fallback_at: Option<u64>,
}

impl FastStart {
    /// Wraps `engine`, a stream at offset 0 of the file with layout key
    /// `key` and `size` bytes, and marks the entry used.
    pub fn new(
        store: Arc<Store>,
        key: String,
        size: u64,
        engine: Pin<Box<dyn Stream>>,
        start_activity: StartActivity,
    ) -> FastStart {
        store.touch(&key);
        FastStart {
            store,
            key,
            size,
            engine,
            engine_pos: 0,
            engine_end: None,
            pos: 0,
            end: None,
            state: State::Idle,
            start_activity: Some(start_activity),
            _activity: None,
            fallback_at: None,
        }
    }

    /// Whether the store serves `pos`.
    fn stored(&self) -> bool {
        self.fallback_at != Some(self.pos)
            && self.store.enabled()
            && self.store.filled_run(&self.key, self.pos).is_some()
    }

    fn read_engine(&mut self, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if let Some(start) = self.start_activity.take() {
            self._activity = Some(start());
        }
        let on = self.store.enabled();
        let next = if on {
            self.store.next_filled(&self.key, self.pos)
        } else {
            None
        };
        let asked = self.end.filter(|e| *e > self.pos).unwrap_or(self.size);
        let end = next.map_or(asked, |n| n.min(asked)).min(self.size);
        if self.engine_end != Some(end) {
            self.engine.as_mut().set_end(end);
            self.engine_end = Some(end);
        }
        let limit = next.unwrap_or(u64::MAX) - self.pos;
        let want = usize::try_from(limit).map_or(buf.remaining(), |l| l.min(buf.remaining()));
        let dst = buf.initialize_unfilled_to(want);
        let mut sub = ReadBuf::new(dst);
        match self.engine.as_mut().poll_read(cx, &mut sub) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
            Poll::Ready(Ok(())) => {}
        }
        let n = sub.filled().len();
        if n > 0 && on {
            self.store.tee(&self.key, self.size, self.pos, sub.filled());
            self.store.count_miss(n as u64);
        }
        buf.advance(n);
        self.pos += n as u64;
        self.engine_pos += n as u64;
        Poll::Ready(Ok(()))
    }
}

impl AsyncRead for FastStart {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            match &mut this.state {
                State::Ready { data, off } => {
                    let n = (data.len() - *off).min(buf.remaining());
                    buf.put_slice(&data[*off..*off + n]);
                    *off += n;
                    if *off == data.len() {
                        this.state = State::Idle;
                    }
                    this.pos += n as u64;
                    this.store.count_hit(n as u64);
                    return Poll::Ready(Ok(()));
                }
                State::Disk(handle) => {
                    let got = match Pin::new(handle).poll(cx) {
                        Poll::Pending => return Poll::Pending,
                        Poll::Ready(got) => got,
                    };
                    this.state = match got {
                        Ok(Ok(Some(data))) if !data.is_empty() => State::Ready { data, off: 0 },
                        Ok(Ok(_)) => {
                            this.fallback_at = Some(this.pos);
                            State::Idle
                        }
                        Ok(Err(e)) => {
                            tracing::warn!(error = %e, "fast start: a stored read failed; the engine reads it");
                            this.store.discard(&this.key);
                            this.fallback_at = Some(this.pos);
                            State::Idle
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "fast start: a stored read did not finish");
                            this.fallback_at = Some(this.pos);
                            State::Idle
                        }
                    };
                }
                State::Seek => match this.engine.as_mut().poll_complete(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(e)) => {
                        this.state = State::Idle;
                        return Poll::Ready(Err(e));
                    }
                    Poll::Ready(Ok(at)) => {
                        this.engine_pos = at;
                        this.state = State::Idle;
                    }
                },
                State::Idle => {
                    if buf.remaining() == 0 || this.pos >= this.size {
                        return Poll::Ready(Ok(()));
                    }
                    if this.stored() {
                        let store = Arc::clone(&this.store);
                        let key = this.key.clone();
                        let (pos, len) = (this.pos, buf.remaining().min(CHUNK));
                        this.state = State::Disk(tokio::task::spawn_blocking(move || {
                            store.read_at(&key, pos, len)
                        }));
                        continue;
                    }
                    if this.engine_pos != this.pos {
                        this.engine.as_mut().start_seek(SeekFrom::Start(this.pos))?;
                        this.state = State::Seek;
                        continue;
                    }
                    return this.read_engine(cx, buf);
                }
            }
        }
    }
}

impl AsyncSeek for FastStart {
    /// Only records the position: the next read decides between the store
    /// and the engine.
    fn start_seek(self: Pin<&mut Self>, position: SeekFrom) -> io::Result<()> {
        let this = self.get_mut();
        let to = match position {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(d) => this.pos.checked_add_signed(d),
            SeekFrom::End(d) => this.size.checked_add_signed(d),
        };
        let Some(to) = to else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the file",
            ));
        };
        this.pos = to;
        // An engine seek in flight finishes first; a disk read or unread
        // disk bytes are for the old position.
        if !matches!(this.state, State::Seek) {
            this.state = State::Idle;
        }
        Ok(())
    }

    fn poll_complete(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<u64>> {
        Poll::Ready(Ok(self.pos))
    }
}

impl Stream for FastStart {
    fn set_end(self: Pin<&mut Self>, end: u64) {
        self.get_mut().end = Some(end);
    }
}
