// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/testkit/src/server.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, sleep_until, Instant};

use super::Article;

/// Simulated provider latency and per-connection bandwidth.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Impairment {
    /// Delay before the greeting and before each AUTHINFO reply.
    pub(crate) handshake_delay: Duration,
    /// Delay before each BODY response.
    pub(crate) response_delay: Duration,
    /// Article body bytes per second per connection; `None` is unlimited.
    pub(crate) bandwidth: Option<u64>,
}

const BODY_CHUNK: usize = 64 * 1024;

#[derive(Clone, Copy)]
struct Behavior {
    close_after: Option<usize>,
    max_connections: usize,
    impairment: Impairment,
    /// Zero-based BODY command (counted across connections) delayed by the duration;
    /// with `true`, after half its body is sent.
    stall: Option<(usize, Duration, bool)>,
    /// Connections beyond `max_connections` get no greeting instead of a 502.
    hang: bool,
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            close_after: None,
            max_connections: usize::MAX,
            impairment: Impairment::default(),
            stall: None,
            hang: false,
        }
    }
}

/// NNTP server on `127.0.0.1` serving a set of articles over plain TCP.
///
/// Accepts any AUTHINFO, answers BODY with 222 or 430, STAT with 223 or 430, DATE with
/// 111, QUIT with 205 and anything else with 500. Pipelined commands are answered in
/// request order. Stops accepting when dropped.
pub(crate) struct LoopbackServer {
    addr: SocketAddr,
    accept: Mutex<Option<JoinHandle<()>>>,
    acceptor: Acceptor,
    open: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    bodies: Arc<AtomicUsize>,
    stats: Arc<AtomicUsize>,
    peak_serving: Arc<AtomicUsize>,
}

/// Per message-id: BODY replies still to stall, for how long, and how many were.
type Stalls = Arc<Mutex<HashMap<String, (usize, Duration, usize)>>>;

struct HeldBody {
    arrived: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

type Holds = Arc<Mutex<HashMap<String, HeldBody>>>;

#[derive(Clone)]
struct Acceptor {
    articles: Articles,
    behavior: Behavior,
    open: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    bodies: Arc<AtomicUsize>,
    stats: Arc<AtomicUsize>,
    serving: Arc<AtomicUsize>,
    peak_serving: Arc<AtomicUsize>,
    stalls: Stalls,
    holds: Holds,
}

type Articles = Arc<Mutex<HashMap<String, Vec<u8>>>>;

impl Acceptor {
    fn spawn(self, listener: TcpListener) -> JoinHandle<()> {
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let articles = Arc::clone(&self.articles);
                let now = self.open.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(now, Ordering::SeqCst);
                let open_count = Arc::clone(&self.open);
                let limit = Limit {
                    behavior: self.behavior,
                    rejected: now > self.behavior.max_connections,
                    bodies: Arc::clone(&self.bodies),
                    stats: Arc::clone(&self.stats),
                    serving: Arc::clone(&self.serving),
                    peak_serving: Arc::clone(&self.peak_serving),
                    stalls: Arc::clone(&self.stalls),
                    holds: Arc::clone(&self.holds),
                };
                // A failed connection only affects the test that owns it.
                tokio::spawn(async move {
                    let result = async {
                        stream.set_nodelay(true)?;
                        serve(stream, articles, limit).await
                    }
                    .await;
                    open_count.fetch_sub(1, Ordering::SeqCst);
                    result
                });
            }
        })
    }
}

impl LoopbackServer {
    pub(crate) async fn start(articles: impl IntoIterator<Item = Article>) -> io::Result<Self> {
        Self::start_with(articles, Behavior::default()).await
    }

    /// Delays handshakes and responses and throttles bodies like a remote provider.
    pub(crate) async fn start_impaired(
        articles: impl IntoIterator<Item = Article>,
        impairment: Impairment,
    ) -> io::Result<Self> {
        let behavior = Behavior {
            impairment,
            ..Behavior::default()
        };
        Self::start_with(articles, behavior).await
    }

    /// Greets connections beyond `max_connections` open at once with
    /// `502 too many connections` and closes them.
    pub(crate) async fn start_limited(
        articles: impl IntoIterator<Item = Article>,
        max_connections: usize,
    ) -> io::Result<Self> {
        let behavior = Behavior {
            max_connections,
            ..Behavior::default()
        };
        Self::start_with(articles, behavior).await
    }

    /// Every connection is closed abruptly after answering `bodies` BODY commands,
    /// discarding any further pipelined requests.
    pub(crate) async fn start_dropping(
        articles: impl IntoIterator<Item = Article>,
        bodies: usize,
    ) -> io::Result<Self> {
        let behavior = Behavior {
            close_after: Some(bodies),
            ..Behavior::default()
        };
        Self::start_with(articles, behavior).await
    }

    /// Holds the reply to the `nth` (zero-based) BODY command received for `delay`,
    /// stalling that connection like a provider stuck on one article.
    pub(crate) async fn start_stalling(
        articles: impl IntoIterator<Item = Article>,
        nth: usize,
        delay: Duration,
    ) -> io::Result<Self> {
        let behavior = Behavior {
            stall: Some((nth, delay, false)),
            ..Behavior::default()
        };
        Self::start_with(articles, behavior).await
    }

    /// Like [`start_stalling`](Self::start_stalling), but sends half the body first.
    pub(crate) async fn start_stalling_midway(
        articles: impl IntoIterator<Item = Article>,
        nth: usize,
        delay: Duration,
    ) -> io::Result<Self> {
        let behavior = Behavior {
            stall: Some((nth, delay, true)),
            ..Behavior::default()
        };
        Self::start_with(articles, behavior).await
    }

    /// Like [`start_stalling`](Self::start_stalling), but connections beyond
    /// `max_connections` open at once are accepted and never greeted.
    pub(crate) async fn start_hanging(
        articles: impl IntoIterator<Item = Article>,
        max_connections: usize,
        nth: usize,
        delay: Duration,
    ) -> io::Result<Self> {
        let behavior = Behavior {
            max_connections,
            stall: Some((nth, delay, false)),
            hang: true,
            ..Behavior::default()
        };
        Self::start_with(articles, behavior).await
    }

    async fn start_with(
        articles: impl IntoIterator<Item = Article>,
        behavior: Behavior,
    ) -> io::Result<Self> {
        let articles: Articles = Arc::new(Mutex::new(
            articles
                .into_iter()
                .map(|a| (a.message_id, a.wire))
                .collect(),
        ));
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let acceptor = Acceptor {
            articles,
            behavior,
            open: Arc::default(),
            peak: Arc::default(),
            bodies: Arc::default(),
            stats: Arc::default(),
            serving: Arc::default(),
            peak_serving: Arc::default(),
            stalls: Arc::default(),
            holds: Arc::default(),
        };
        Ok(Self {
            addr,
            accept: Mutex::new(Some(acceptor.clone().spawn(listener))),
            open: Arc::clone(&acceptor.open),
            peak: Arc::clone(&acceptor.peak),
            bodies: Arc::clone(&acceptor.bodies),
            stats: Arc::clone(&acceptor.stats),
            peak_serving: Arc::clone(&acceptor.peak_serving),
            acceptor,
        })
    }

    /// Most BODY replies that were being served at the same time, across connections.
    pub(crate) fn peak_bodies_in_flight(&self) -> usize {
        self.peak_serving.load(Ordering::SeqCst)
    }

    /// Stops listening, so new connects are refused; open connections keep serving.
    pub(crate) async fn refuse(&self) {
        let accept = self
            .accept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(accept) = accept {
            accept.abort();
            let _ = accept.await;
        }
    }

    /// Listens again on the same port after [`refuse`](Self::refuse).
    pub(crate) async fn resume(&self) -> io::Result<()> {
        let listener = TcpListener::bind(self.addr).await?;
        let accept = self.acceptor.clone().spawn(listener);
        if let Some(old) = self
            .accept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(accept)
        {
            old.abort();
        }
        Ok(())
    }

    /// BODY commands received across all connections.
    #[must_use]
    pub(crate) fn body_commands(&self) -> usize {
        self.bodies.load(Ordering::SeqCst)
    }

    pub(crate) fn stat_commands(&self) -> usize {
        self.stats.load(Ordering::SeqCst)
    }

    /// Holds the next BODY reply until released; returns its arrival and release signals.
    pub(crate) fn hold_article(
        &self,
        message_id: &str,
    ) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived, arrival) = oneshot::channel();
        let (release, released) = oneshot::channel();
        self.acceptor
            .holds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                message_id.to_owned(),
                HeldBody {
                    arrived,
                    release: released,
                },
            );
        (arrival, release)
    }

    /// Holds the next `times` BODY replies for `message_id` for `delay` each.
    pub(crate) fn stall_article(&self, message_id: &str, times: usize, delay: Duration) {
        self.acceptor
            .stalls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(message_id.to_owned(), (times, delay, 0));
    }

    /// BODY replies for `message_id` stalled so far by [`stall_article`](Self::stall_article).
    #[must_use]
    pub(crate) fn stalled(&self, message_id: &str) -> usize {
        self.acceptor
            .stalls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(message_id)
            .map_or(0, |&(_, _, stalled)| stalled)
    }

    #[must_use]
    pub(crate) const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Connections open right now.
    #[must_use]
    pub(crate) fn open_connections(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }

    /// Most connections that were ever open at the same time.
    #[must_use]
    pub(crate) fn peak_connections(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        if let Some(accept) = self
            .accept
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            accept.abort();
        }
    }
}

struct Limit {
    behavior: Behavior,
    rejected: bool,
    bodies: Arc<AtomicUsize>,
    stats: Arc<AtomicUsize>,
    serving: Arc<AtomicUsize>,
    peak_serving: Arc<AtomicUsize>,
    stalls: Stalls,
    holds: Holds,
}

async fn delay(duration: Duration) {
    if !duration.is_zero() {
        sleep(duration).await;
    }
}

async fn serve<S: AsyncRead + AsyncWrite>(
    stream: S,
    articles: Articles,
    limit: Limit,
) -> io::Result<()> {
    let (mut read, mut write) = tokio::io::split(stream);
    if limit.rejected && limit.behavior.hang {
        tokio::io::copy(&mut read, &mut tokio::io::sink()).await?;
        return Ok(());
    }
    if limit.rejected {
        write.write_all(b"502 too many connections\r\n").await?;
        return write.flush().await;
    }
    let impairment = limit.behavior.impairment;
    let mut lines = BufReader::new(read).lines();
    let mut remaining = limit.behavior.close_after.unwrap_or(usize::MAX);
    delay(impairment.handshake_delay).await;
    write.write_all(b"200 loopback ready\r\n").await?;

    while let Some(line) = lines.next_line().await? {
        let (command, arg) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        match command.to_ascii_uppercase().as_str() {
            "AUTHINFO" => {
                delay(impairment.handshake_delay).await;
                write.write_all(b"281 authentication accepted\r\n").await?;
            }
            "BODY" if remaining == 0 => return write.flush().await,
            "BODY" => {
                remaining -= 1;
                let nth = limit.bodies.fetch_add(1, Ordering::SeqCst);
                let now = limit.serving.fetch_add(1, Ordering::SeqCst) + 1;
                limit.peak_serving.fetch_max(now, Ordering::SeqCst);
                let _serving = Serving(&limit.serving);
                let stall = limit
                    .behavior
                    .stall
                    .filter(|&(stalled, _, _)| stalled == nth);
                if let Some((_, duration, false)) = stall {
                    delay(duration).await;
                }
                delay(impairment.response_delay).await;
                let id = arg.trim().trim_start_matches('<').trim_end_matches('>');
                let hold = limit
                    .holds
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(id);
                if let Some(hold) = hold {
                    let _ = hold.arrived.send(());
                    let _ = hold.release.await;
                }
                let held = limit
                    .stalls
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_mut(id)
                    .filter(|(left, _, _)| *left > 0)
                    .map(|(left, duration, stalled)| {
                        *left -= 1;
                        *stalled += 1;
                        *duration
                    });
                if let Some(duration) = held {
                    delay(duration).await;
                }
                let wire = articles
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(id)
                    .cloned();
                if let Some(wire) = wire {
                    write
                        .write_all(format!("222 0 <{id}> body follows\r\n").as_bytes())
                        .await?;
                    let mut wire = wire.as_slice();
                    if let Some((_, duration, true)) = stall {
                        let (head, tail) = wire.split_at(wire.len() / 2);
                        write.write_all(head).await?;
                        write.flush().await?;
                        delay(duration).await;
                        wire = tail;
                    }
                    match impairment.bandwidth {
                        None => write.write_all(wire).await?,
                        Some(rate) => {
                            // Pace against a deadline so timer rounding does not accumulate.
                            let start = Instant::now();
                            let mut sent = 0u128;
                            for chunk in wire.chunks(BODY_CHUNK) {
                                write.write_all(chunk).await?;
                                sent += chunk.len() as u128;
                                let nanos = sent * 1_000_000_000 / u128::from(rate.max(1));
                                let nanos = u64::try_from(nanos).unwrap_or(u64::MAX);
                                sleep_until(start + Duration::from_nanos(nanos)).await;
                            }
                        }
                    }
                } else {
                    write.write_all(b"430 no such article\r\n").await?;
                }
            }
            "STAT" => {
                limit.stats.fetch_add(1, Ordering::SeqCst);
                delay(impairment.response_delay).await;
                let id = arg.trim().trim_start_matches('<').trim_end_matches('>');
                let found = articles
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains_key(id);
                let reply = if found {
                    format!("223 0 <{id}>\r\n")
                } else {
                    "430 no such article\r\n".to_owned()
                };
                write.write_all(reply.as_bytes()).await?;
            }
            "DATE" => write.write_all(b"111 20261013000000\r\n").await?,
            "QUIT" => {
                write.write_all(b"205 closing connection\r\n").await?;
                break;
            }
            _ => write.write_all(b"500 unsupported command\r\n").await?,
        }
        write.flush().await?;
    }
    write.flush().await
}

/// Counts a BODY reply being served until dropped.
struct Serving<'a>(&'a AtomicUsize);

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
