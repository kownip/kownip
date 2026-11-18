//! Port of `internal/transcode/loopback`: the two halves of one transcode run
//! on 127.0.0.1, the source file ffmpeg reads (GET with Range) and the segments
//! ffmpeg uploads (PUT). ffmpeg reaches vod only through this listener, so every
//! byte it reads still goes through File::read_at under the caller's lease, and
//! every segment it writes is handed to vod's own storage.
//!
//! Why there are no timeouts past the header read: ffmpeg is paused with SIGSTOP
//! while its run is ahead of the viewer, and it keeps its input and upload
//! connections open for the whole pause. A timer on either side would close them
//! under a process that cannot notice, so connections end only when their run is
//! unregistered or the server is closed.
//!
//! Only a request head is bounded, and by Go's value: `loopback.New` sets
//! `ReadHeaderTimeout: 10 * time.Second` and leaves ReadTimeout, WriteTimeout
//! and IdleTimeout zero (`internal/transcode/loopback/loopback.go:88-91`).
//! hyper's default header bound is 30 s, so the port sets
//! [`HEADER_READ_TIMEOUT`] explicitly rather than inheriting it.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::SystemTime;

use bytes::{Buf, Bytes};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Frame, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use tokio::sync::mpsc;

use crate::error::Error;
use crate::gotime::Time;
use crate::source::File;

/// maxUpload bounds one segment. A 4 s 1080p segment at the top bitrate is far
/// below it; the bound stops a runaway upload from filling the disk.
pub const MAX_UPLOAD: u64 = 64 << 20;

/// How long a client has to send a request head: Go's `ReadHeaderTimeout`
/// (`internal/transcode/loopback/loopback.go:90`). Past the head there is no
/// read, write or idle timeout at all, because a paused ffmpeg holds both
/// connections open and cannot answer a timer (see the module docs).
pub const HEADER_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// UploadFunc receives one finished upload for a run. name is the last path
/// element ("seg-12.ts", "ffmpeg.m3u8"). body is the request body; it fails with
/// an error if the upload ends early. The returned status is written back.
pub type UploadFunc = Arc<dyn Fn(&str, &mut dyn Read) -> i32 + Send + Sync>;

/// Run holds the two URLs ffmpeg is given for one run.
#[derive(Clone, Debug, Default)]
pub struct Run {
    pub input_url: String,
    pub output_base: String,
}

/// entry is one registered run. inflight and conns are how unregister knows
/// that no request for the run is still reading or uploading, and which
/// connections to close once it is not.
struct Entry {
    file: Arc<dyn File>,
    mod_time: Time,
    on_upload: Option<UploadFunc>,

    inflight: Mutex<usize>,
    inflight_cv: Condvar,
    /// The run's connections, so unregister can close them once no request is
    /// in flight. Go guards these with the server's `mu`; this port gives the
    /// list its own mutex. Only `acquire` holds the entries lock and this one at
    /// the same time, and always in that order; `unregister` and `close` take it
    /// with no other lock held.
    conns: Mutex<Option<HashSet<u64>>>,
    once: Mutex<OnceState>,
    once_cv: Condvar,
}

#[derive(PartialEq, Eq)]
enum OnceState {
    Pending,
    Running,
    Done,
}

/// Server is the loopback listener shared by all runs.
pub struct Server {
    addr: SocketAddr,
    state: Arc<State>,
    logger: crate::transcode::log::Logger,
    stop: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

struct State {
    closed: AtomicBool,
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    conns: Mutex<HashMap<u64, tokio::task::AbortHandle>>,
    next_conn: AtomicU64,
}

/// Guard that keeps the run pinned until the response body is done.
struct Inflight {
    entry: Arc<Entry>,
}

impl Drop for Inflight {
    fn drop(&mut self) {
        let mut n = self.entry.inflight.lock().unwrap();
        *n -= 1;
        self.entry.inflight_cv.notify_all();
    }
}

struct ChannelBody {
    rx: mpsc::Receiver<Result<Frame<Bytes>, std::convert::Infallible>>,
    _guard: Inflight,
}

impl Body for ChannelBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        self.rx.poll_recv(cx)
    }
}

type BodyBox = BoxBody<Bytes, std::convert::Infallible>;

fn boxed(body: ChannelBody) -> BodyBox {
    body.boxed()
}

fn full(bytes: Vec<u8>) -> BodyBox {
    Full::new(Bytes::from(bytes))
        .map_err(|never| match never {})
        .boxed()
}

impl Server {
    /// New starts a listener on 127.0.0.1 with an ephemeral port, with the
    /// default logger (Go's `loopback.New(slog.Default())`).
    pub fn new() -> Result<Server, Error> {
        Server::new_with_logger(crate::transcode::log::Logger::default())
    }

    /// `new` with the embedder's logger: Go's `loopback.New(logger)` logs a
    /// failing serve loop as `loopback: serve`.
    pub fn new_with_logger(logger: crate::transcode::log::Logger) -> Result<Server, Error> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| Error::new(format!("loopback: listen: {}", e)))?;
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(State {
            closed: AtomicBool::new(false),
            entries: Mutex::new(HashMap::new()),
            conns: Mutex::new(HashMap::new()),
            next_conn: AtomicU64::new(1),
        });
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let accept_state = state.clone();
        let serve_logger = logger.clone();
        let serve_addr = addr;
        let join = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("loopback runtime");
            rt.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(l) => l,
                    Err(error) => {
                        serve_logger.error(
                            "loopback: serve",
                            &crate::transcode::log::attr("err", &error.to_string()),
                        );
                        return;
                    }
                };
                // Go's `http.Server.Serve` retries a temporary accept error with
                // a 5ms..1s backoff through its error log and returns on a
                // permanent one, which `loopback.New` logs as `loopback: serve`
                // and stops accepting. `accept_error` is that branch.
                let mut backoff = std::time::Duration::ZERO;
                tokio::pin!(stop_rx);
                loop {
                    tokio::select! {
                        _ = &mut stop_rx => break,
                        accepted = listener.accept() => {
                            let (stream, _) = match accepted {
                                Ok(v) => v,
                                Err(error) => {
                                    let Some(next) =
                                        accept_error(backoff, &error, serve_addr, &serve_logger)
                                    else {
                                        break;
                                    };
                                    backoff = next;
                                    tokio::time::sleep(backoff).await;
                                    continue;
                                }
                            };
                            backoff = std::time::Duration::ZERO;
                            let id = accept_state.next_conn.fetch_add(1, Ordering::SeqCst);
                            let st = accept_state.clone();
                            let handle = tokio::spawn(async move {
                                serve_connection(stream, id, st.clone()).await;
                                st.conns.lock().unwrap().remove(&id);
                            });
                            accept_state.conns.lock().unwrap().insert(id, handle.abort_handle());
                        }
                    }
                }
            });
        });
        Ok(Server {
            addr,
            state,
            logger,
            stop: Mutex::new(Some(stop_tx)),
            join: Mutex::new(Some(join)),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn addr_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Register makes f readable at a fresh token and sends its uploads to
    /// on_upload. The caller keeps its File lease until the returned function has
    /// run. After close, register returns a zero Run and a function that does
    /// nothing.
    pub fn register(
        &self,
        file: Arc<dyn File>,
        mod_time: Time,
        on_upload: Option<UploadFunc>,
    ) -> (Run, Box<dyn Fn() + Send + Sync>) {
        let token = random_token();
        let entry = Arc::new(Entry {
            file,
            mod_time,
            on_upload,
            inflight: Mutex::new(0),
            inflight_cv: Condvar::new(),
            conns: Mutex::new(Some(HashSet::new())),
            once: Mutex::new(OnceState::Pending),
            once_cv: Condvar::new(),
        });
        {
            let mut entries = self.state.entries.lock().unwrap();
            if self.state.closed.load(Ordering::SeqCst) {
                return (Run::default(), Box::new(|| {}));
            }
            entries.insert(token.clone(), entry.clone());
        }
        let base = format!("http://{}", self.addr);
        let run = Run {
            input_url: format!("{}/in/{}", base, token),
            output_base: format!("{}/out/{}", base, token),
        };
        let state = self.state.clone();
        let unregister_token = token;
        let unregister_entry = entry;
        let once = move || unregister(&state, &unregister_token, &unregister_entry);
        (run, Box::new(once))
    }

    /// Close stops the listener, closes every connection and waits for the
    /// requests that were in flight.
    pub fn close(&self) -> Result<(), Error> {
        if self.state.closed.swap(true, Ordering::SeqCst) {
            // Already closed; wait for the first close to finish so that later
            // callers observe the same post-conditions.
            let mut join = self.join.lock().unwrap();
            if let Some(handle) = join.take() {
                let _ = handle.join();
            }
            return Ok(());
        }
        let entries = {
            let mut guard = self.state.entries.lock().unwrap();
            std::mem::take(&mut *guard)
        };
        if let Some(stop) = self.stop.lock().unwrap().take() {
            let _ = stop.send(());
        }
        // http.Server.Close closes every connection: abort the connection tasks
        // so their handlers and body streams end.
        let conns: Vec<_> = self
            .state
            .conns
            .lock()
            .unwrap()
            .drain()
            .map(|(_, h)| h)
            .collect();
        for h in conns {
            h.abort();
        }
        if let Some(handle) = self.join.lock().unwrap().take() {
            let _ = handle.join();
        }
        for (token, entry) in entries {
            unregister(&self.state, &token, &entry);
        }
        Ok(())
    }
}

/// One `TcpListener::accept` failure, as Go's `http.Server.Serve` handles it.
/// Go retries a *temporary* error (`net.Error.Temporary()`: EINTR, EMFILE,
/// ENFILE, EAGAIN/EWOULDBLOCK/ETIMEDOUT, and an accept-time ECONNRESET or
/// ECONNABORTED) with a 5 ms..1 s doubling backoff and logs it through the
/// server's error log; a permanent error ends `Serve`, which `loopback.New`
/// reports as `loopback: serve` and stops accepting. Returns the next backoff
/// to retry after, or `None` when the accept loop must stop.
fn accept_error(
    backoff: std::time::Duration,
    error: &std::io::Error,
    addr: SocketAddr,
    logger: &crate::transcode::log::Logger,
) -> Option<std::time::Duration> {
    let text = format!("accept tcp {addr}: {error}");
    if !temporary_accept_error(error) {
        logger.error(
            "loopback: serve",
            &crate::transcode::log::attr("err", &text),
        );
        return None;
    }
    let next = if backoff.is_zero() {
        std::time::Duration::from_millis(5)
    } else {
        (backoff * 2).min(std::time::Duration::from_secs(1))
    };
    // Go writes this through ErrorLog, not slog: one text line, no attrs.
    logger.error(
        &format!(
            "http: Accept error: {text}; retrying in {}",
            crate::transcode::log::duration_string(next.as_nanos() as i64)
        ),
        "",
    );
    Some(next)
}

/// Go's `net.Error.Temporary()` for an accept error (see [`accept_error`]).
/// The Unix errno checks are the ones `syscall.Errno.Temporary` makes; a
/// platform without a temporary/permanent split falls back to the portable
/// `ErrorKind` words.
fn temporary_accept_error(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    if matches!(
        error.kind(),
        ErrorKind::Interrupted
            | ErrorKind::WouldBlock
            | ErrorKind::TimedOut
            | ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionReset
    ) {
        return true;
    }
    #[cfg(unix)]
    if let Some(raw) = error.raw_os_error() {
        let errno = rustix::io::Errno::from_raw_os_error(raw);
        return errno == rustix::io::Errno::MFILE || errno == rustix::io::Errno::NFILE;
    }
    false
}

fn random_token() -> String {
    let mut b = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    } else {
        // Fall back to a time- and address-derived token; uniqueness is all the
        // tests need.
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut x = now as u64 ^ (now >> 64) as u64;
        for pair in b.chunks_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            pair.copy_from_slice(&x.to_le_bytes()[..pair.len()]);
        }
    }
    let mut s = String::with_capacity(32);
    for byte in b {
        s.push_str(&format!("{:02x}", byte));
    }
    s
}

/// unregister removes the run so that new requests get 404, waits for the
/// requests already in flight, and then closes the run's connections. Concurrent
/// callers wait for the first one to finish, so when any call returns no upload
/// for the run can arrive later.
fn unregister(state: &State, token: &str, entry: &Arc<Entry>) {
    {
        let mut once = entry.once.lock().unwrap();
        match *once {
            OnceState::Done => return,
            OnceState::Running => {
                while *once != OnceState::Done {
                    once = entry.once_cv.wait(once).unwrap();
                }
                return;
            }
            OnceState::Pending => *once = OnceState::Running,
        }
    }
    {
        let mut entries = state.entries.lock().unwrap();
        if entries.get(token).is_some_and(|e| Arc::ptr_eq(e, entry)) {
            entries.remove(token);
        }
    }
    {
        // Wait until no handler for this run is reading or uploading.
        let mut n = entry.inflight.lock().unwrap();
        while *n > 0 {
            n = entry.inflight_cv.wait(n).unwrap();
        }
    }
    let conns = {
        let mut guard = entry.conns.lock().unwrap();
        guard.take()
    };
    if let Some(conns) = conns {
        let global = state.conns.lock().unwrap();
        for id in conns {
            if let Some(h) = global.get(&id) {
                h.abort();
            }
        }
    }
    let mut once = entry.once.lock().unwrap();
    *once = OnceState::Done;
    entry.once_cv.notify_all();
}

/// acquire looks up the run for token and pins it until the returned guard is
/// dropped. Taking the inflight count under the entries lock is what makes
/// unregister's wait safe: no request can join a run after it has been removed.
fn acquire(state: &State, conn_id: u64, token: &str) -> Option<Inflight> {
    let entries = state.entries.lock().unwrap();
    let entry = entries.get(token)?.clone();
    *entry.inflight.lock().unwrap() += 1;
    {
        let mut conns = entry.conns.lock().unwrap();
        if let Some(list) = conns.as_mut() {
            list.insert(conn_id);
        }
    }
    Some(Inflight { entry })
}

async fn serve_connection(stream: tokio::net::TcpStream, conn_id: u64, state: Arc<State>) {
    let io = hyper_util::rt::TokioIo::new(stream);
    let service = service_fn(move |req: Request<Incoming>| {
        let state = state.clone();
        async move { handle_request(state, conn_id, req).await }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .title_case_headers(true)
        // Go's ReadHeaderTimeout needs hyper's timer, which only hyper-util's
        // TokioTimer supplies (`hyper` alone has no runtime clock).
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .serve_connection(io, service)
        .await;
}

async fn handle_request(
    state: Arc<State>,
    conn_id: u64,
    req: Request<Incoming>,
) -> Result<Response<BodyBox>, std::convert::Infallible> {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    if let Some(token) = path.strip_prefix("/in/") {
        if token.is_empty() || token.contains('/') {
            return Ok(not_found());
        }
        return Ok(serve_input(state, conn_id, token, req).await);
    }
    if let Some(rest) = path.strip_prefix("/out/") {
        let Some((token, name)) = rest.split_once('/') else {
            return Ok(not_found());
        };
        if token.is_empty() || name.is_empty() || name.contains('/') {
            return Ok(not_found());
        }
        return Ok(serve_output(state, conn_id, token, name, method, req).await);
    }
    Ok(not_found())
}

fn not_found() -> Response<BodyBox> {
    let mut r = Response::new(full(b"404 page not found\n".to_vec()));
    *r.status_mut() = StatusCode::NOT_FOUND;
    r.headers_mut()
        .insert("content-type", "text/plain; charset=utf-8".parse().unwrap());
    r.headers_mut()
        .insert("x-content-type-options", "nosniff".parse().unwrap());
    r
}

fn method_not_allowed(allow: &str) -> Response<BodyBox> {
    let mut r = Response::new(full(b"method not allowed\n".to_vec()));
    *r.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
    r.headers_mut().insert("allow", allow.parse().unwrap());
    r.headers_mut()
        .insert("content-type", "text/plain; charset=utf-8".parse().unwrap());
    r.headers_mut()
        .insert("x-content-type-options", "nosniff".parse().unwrap());
    r
}

async fn serve_input(
    state: Arc<State>,
    conn_id: u64,
    token: &str,
    req: Request<Incoming>,
) -> Response<BodyBox> {
    if req.method() != hyper::Method::GET && req.method() != hyper::Method::HEAD {
        return method_not_allowed("GET, HEAD");
    }
    let Some(guard) = acquire(&state, conn_id, token) else {
        return not_found();
    };
    let file = guard.entry.file.clone();
    let mod_time = guard.entry.mod_time;
    let size = file.size().max(0) as u64;

    let range = req
        .headers()
        .get("range")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut status = StatusCode::OK;
    let mut start = 0u64;
    let mut content_range = String::new();
    let mut payload_len = size;
    if let Some(range) = range {
        match single_range(&range, size) {
            Some(Err(())) => {
                let body = b"<html>\r\n<head><title>416 Requested Range Not Satisfiable</title></head>\r\n<body><center><h1>416 Requested Range Not Satisfiable</h1>cannot satisfy the requested byte range</center></body>\r\n</html>\r\n";
                let mut r = Response::new(full(body.to_vec()));
                *r.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
                r.headers_mut()
                    .insert("content-type", "text/html; charset=utf-8".parse().unwrap());
                r.headers_mut().insert(
                    "content-range",
                    format!("bytes */{}", size).parse().unwrap(),
                );
                r.headers_mut()
                    .insert("content-length", body.len().to_string().parse().unwrap());
                return r;
            }
            Some(Ok((s, e))) => {
                status = StatusCode::PARTIAL_CONTENT;
                start = s;
                let end = e;
                payload_len = end - start + 1;
                content_range = format!("bytes {}-{}/{}", start, end, size);
            }
            None => {}
        }
    }
    let head = req.method() == hyper::Method::HEAD;
    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, std::convert::Infallible>>(4);
    if !head && payload_len > 0 {
        let file = file.clone();
        tokio::task::spawn_blocking(move || {
            let mut off = start as i64;
            let mut remaining = payload_len;
            while remaining > 0 {
                let n = remaining.min(64 * 1024) as usize;
                let mut buf = vec![0u8; n];
                let (got, err) = file.read_at(&mut buf, off);
                if got > 0 {
                    buf.truncate(got);
                    if tx.blocking_send(Ok(Frame::data(Bytes::from(buf)))).is_err() {
                        break;
                    }
                    off += got as i64;
                    remaining -= got as u64;
                }
                if err.is_some() || got == 0 {
                    break;
                }
            }
        });
    } else {
        drop(tx);
    }
    let mut r = Response::new(boxed(ChannelBody { rx, _guard: guard }));
    *r.status_mut() = status;
    r.headers_mut()
        .insert("accept-ranges", "bytes".parse().unwrap());
    r.headers_mut()
        .insert("content-length", payload_len.to_string().parse().unwrap());
    if !content_range.is_empty() {
        r.headers_mut()
            .insert("content-range", content_range.parse().unwrap());
    }
    let _ = mod_time;
    r
}

async fn serve_output(
    state: Arc<State>,
    conn_id: u64,
    token: &str,
    name: &str,
    method: hyper::Method,
    req: Request<Incoming>,
) -> Response<BodyBox> {
    match method {
        hyper::Method::PUT => {}
        hyper::Method::DELETE => {
            if acquire(&state, conn_id, token).is_none() {
                return not_found();
            }
            let mut r = Response::new(full(Vec::new()));
            *r.status_mut() = StatusCode::NO_CONTENT;
            return r;
        }
        _ => return method_not_allowed("PUT, DELETE"),
    }
    let Some(guard) = acquire(&state, conn_id, token) else {
        return not_found();
    };
    let entry = guard.entry.clone();
    let on_upload = entry.on_upload.clone();
    let too_big = Arc::new(AtomicBool::new(false));
    let body = req.into_body();
    let (tx, rx) = mpsc::channel::<BodyChunk>(4);
    let feeder_too_big = too_big.clone();
    tokio::spawn(feed_body(body, tx, feeder_too_big));
    let name = name.to_string();
    let status = tokio::task::spawn_blocking(move || {
        let Some(on_upload) = on_upload else {
            // A run registered without an upload callback is a read-only run.
            return 400;
        };
        let mut reader = BodyReader {
            rx,
            rest: Bytes::new(),
        };
        let status = on_upload(&name, &mut reader);
        drop(guard);
        status
    })
    .await
    .unwrap_or(500);
    let mut status = status;
    if too_big.load(Ordering::SeqCst) {
        status = 413u16 as i32;
    }
    if !(100..=999).contains(&status) {
        status = 500;
    }
    let mut r = Response::new(full(Vec::new()));
    *r.status_mut() =
        StatusCode::from_u16(status as u16).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    r
}

enum BodyChunk {
    Data(Bytes),
    Truncated(Error),
    TooBig,
}

async fn feed_body(mut body: Incoming, tx: mpsc::Sender<BodyChunk>, too_big: Arc<AtomicBool>) {
    let mut total: u64 = 0;
    loop {
        match body.frame().await {
            None => break,
            Some(Ok(frame)) => {
                let Ok(data) = frame.into_data() else {
                    continue;
                };
                total += data.len() as u64;
                if total > MAX_UPLOAD {
                    let allowed = data.len() as u64 - (total - MAX_UPLOAD);
                    if allowed > 0 {
                        let _ = tx
                            .send(BodyChunk::Data(data.slice(..allowed as usize)))
                            .await;
                    }
                    too_big.store(true, Ordering::SeqCst);
                    let _ = tx.send(BodyChunk::TooBig).await;
                    // http.MaxBytesReader leaves the rest of the body unread.
                    return;
                }
                if tx.send(BodyChunk::Data(data)).await.is_err() {
                    return;
                }
            }
            Some(Err(err)) => {
                let _ = tx
                    .send(BodyChunk::Truncated(Error::new(err.to_string())))
                    .await;
                return;
            }
        }
    }
}

struct BodyReader {
    rx: mpsc::Receiver<BodyChunk>,
    rest: Bytes,
}

impl Read for BodyReader {
    fn read(&mut self, p: &mut [u8]) -> std::io::Result<usize> {
        if !self.rest.is_empty() {
            let n = p.len().min(self.rest.len());
            p[..n].copy_from_slice(&self.rest[..n]);
            self.rest.advance(n);
            return Ok(n);
        }
        match self.rx.blocking_recv() {
            None => Ok(0),
            Some(BodyChunk::Data(data)) => {
                let n = p.len().min(data.len());
                p[..n].copy_from_slice(&data[..n]);
                self.rest = data.slice(n..);
                Ok(n)
            }
            Some(BodyChunk::TooBig) => Err(std::io::Error::other("http: request body too large")),
            Some(BodyChunk::Truncated(err)) => Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                err.message(),
            )),
        }
    }
}

/// A single byte range from a Range header, mirroring Go's parseRange for the
/// forms ServeContent accepts. None means ignore; Err means unsatisfiable.
fn single_range(header: &str, len: u64) -> Option<Result<(u64, u64), ()>> {
    if len == 0 {
        return Some(Err(()));
    }
    let (unit, spec) = header.split_once('=')?;
    if unit.trim() != "bytes" || spec.contains(',') {
        return None;
    }
    let (first, last) = spec.trim().split_once('-')?;
    let (first, last) = (first.trim(), last.trim());
    if first.is_empty() {
        let n: u64 = last.parse().ok()?;
        if n == 0 {
            return None;
        }
        return Some(Ok((len.saturating_sub(n), len - 1)));
    }
    let start: u64 = first.parse().ok()?;
    if start >= len {
        return Some(Err(()));
    }
    if last.is_empty() {
        return Some(Ok((start, len - 1)));
    }
    let end: u64 = match last.parse() {
        Ok(n) => n,
        Err(_) => return Some(Err(())),
    };
    if end < start {
        return Some(Err(()));
    }
    Some(Ok((start, end.min(len - 1))))
}

#[cfg(test)]
mod tests {
    // Tests use a tiny direct HTTP/1.1 client so that range, chunked and
    // streaming behaviour is visible; the Go tests use net/http.
    use super::*;
    use std::io::Write as _;
    use std::sync::Mutex as StdMutex;
    use std::time::Duration;

    struct BytesFile(Vec<u8>);
    impl File for BytesFile {
        fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
            if off < 0 || off as usize >= self.0.len() {
                return (0, Some(crate::error::EOF.clone()));
            }
            let n = buf.len().min(self.0.len() - off as usize);
            buf[..n].copy_from_slice(&self.0[off as usize..off as usize + n]);
            if n < buf.len() {
                return (n, Some(crate::error::EOF.clone()));
            }
            (n, None)
        }
        fn close(&self) -> crate::error::Result<()> {
            Ok(())
        }
        fn size(&self) -> i64 {
            self.0.len() as i64
        }
        fn mod_time(&self) -> Time {
            Time::zero()
        }
        fn version(&self) -> String {
            format!("{}", self.0.len())
        }
    }

    struct Collector {
        data: StdMutex<HashMap<String, Vec<u8>>>,
        errs: StdMutex<HashMap<String, String>>,
    }
    impl Collector {
        fn new() -> Arc<Collector> {
            Arc::new(Collector {
                data: StdMutex::new(HashMap::new()),
                errs: StdMutex::new(HashMap::new()),
            })
        }
        fn upload(&self, name: &str, body: &mut dyn Read) -> i32 {
            let mut buf = Vec::new();
            let err = body.read_to_end(&mut buf).err();
            self.data.lock().unwrap().insert(name.into(), buf);
            if let Some(err) = err {
                self.errs
                    .lock()
                    .unwrap()
                    .insert(name.into(), err.to_string());
                return 500;
            }
            200
        }
        fn get(&self, name: &str) -> Option<Vec<u8>> {
            self.data.lock().unwrap().get(name).cloned()
        }
    }

    fn server() -> Server {
        Server::new().unwrap()
    }

    #[test]
    fn acquire_tracks_unique_connections_and_releases_guards() {
        let entry = Arc::new(Entry {
            file: Arc::new(BytesFile(Vec::new())),
            mod_time: Time::zero(),
            on_upload: None,
            inflight: Mutex::new(0),
            inflight_cv: Condvar::new(),
            conns: Mutex::new(Some(HashSet::new())),
            once: Mutex::new(OnceState::Pending),
            once_cv: Condvar::new(),
        });
        let state = State {
            closed: AtomicBool::new(false),
            entries: Mutex::new(HashMap::from([("token".to_string(), entry.clone())])),
            conns: Mutex::new(HashMap::new()),
            next_conn: AtomicU64::new(1),
        };

        let first = acquire(&state, 7, "token").unwrap();
        let repeated = acquire(&state, 7, "token").unwrap();
        let second = acquire(&state, 8, "token").unwrap();
        assert_eq!(*entry.inflight.lock().unwrap(), 3);
        assert_eq!(
            *entry.conns.lock().unwrap().as_ref().unwrap(),
            HashSet::from([7, 8])
        );

        drop(first);
        assert_eq!(*entry.inflight.lock().unwrap(), 2);
        drop(repeated);
        assert_eq!(*entry.inflight.lock().unwrap(), 1);
        drop(second);
        assert_eq!(*entry.inflight.lock().unwrap(), 0);

        unregister(&state, "token", &entry);
        assert!(!state.entries.lock().unwrap().contains_key("token"));
        assert!(entry.conns.lock().unwrap().is_none());
        assert!(*entry.once.lock().unwrap() == OnceState::Done);
    }

    struct HttpResponse {
        status: u16,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    /// request sends one request on a fresh connection and reads the whole
    /// response. body is sent with the given transfer mode.
    fn request(
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
        chunked: bool,
    ) -> HttpResponse {
        let mut stream = std::net::TcpStream::connect(addr).unwrap();
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
            method, path, addr
        );
        for (k, v) in headers {
            head.push_str(&format!("{}: {}\r\n", k, v));
        }
        if let Some(body) = body {
            if chunked {
                head.push_str("Transfer-Encoding: chunked\r\n\r\n");
            } else {
                head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
            }
        } else {
            head.push_str("\r\n");
        }
        stream.write_all(head.as_bytes()).unwrap();
        if let Some(body) = body {
            if chunked {
                for chunk in body.chunks(4096) {
                    write!(stream, "{:x}\r\n", chunk.len()).unwrap();
                    stream.write_all(chunk).unwrap();
                    stream.write_all(b"\r\n").unwrap();
                }
                stream.write_all(b"0\r\n\r\n").unwrap();
            } else {
                stream.write_all(body).unwrap();
            }
        }
        read_response(&mut stream)
    }

    fn read_response(stream: &mut std::net::TcpStream) -> HttpResponse {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 8192];
        let head_end = loop {
            let n = stream.read(&mut tmp).unwrap();
            if n == 0 {
                panic!("connection closed before headers");
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = find(&buf, b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let text = String::from_utf8_lossy(&buf[..head_end]).into_owned();
        let mut lines = text.split("\r\n");
        let status = lines
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let mut body = buf[head_end..].to_vec();
        if headers
            .get("transfer-encoding")
            .is_some_and(|v| v.contains("chunked"))
        {
            body = read_chunked(&body, stream);
        } else if let Some(len) = headers.get("content-length") {
            let len: usize = len.parse().unwrap();
            while body.len() < len {
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&tmp[..n]);
            }
        } else {
            let _ = stream.read_to_end(&mut body);
        }
        HttpResponse {
            status,
            headers,
            body,
        }
    }

    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    fn read_chunked(buf: &[u8], stream: &mut std::net::TcpStream) -> Vec<u8> {
        let mut out = Vec::new();
        let mut current = buf.to_vec();
        loop {
            let line_end = loop {
                if let Some(pos) = find(&current, b"\r\n") {
                    break pos;
                }
                let mut tmp = [0u8; 4096];
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    return out;
                }
                current.extend_from_slice(&tmp[..n]);
            };
            let size = usize::from_str_radix(
                std::str::from_utf8(&current[..line_end]).unwrap().trim(),
                16,
            )
            .unwrap();
            current.drain(..line_end + 2);
            if size == 0 {
                return out;
            }
            while current.len() < size + 2 {
                let mut tmp = [0u8; 4096];
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    return out;
                }
                current.extend_from_slice(&tmp[..n]);
            }
            out.extend_from_slice(&current[..size]);
            current.drain(..size + 2);
        }
    }

    fn input_data() -> Vec<u8> {
        (0..1000).map(|i| i as u8).collect()
    }

    fn register_bytes(s: &Server, data: Vec<u8>) -> (Run, Box<dyn Fn() + Send + Sync>) {
        s.register(Arc::new(BytesFile(data)), Time::zero(), None)
    }

    #[test]
    fn test_input_range() {
        let s = server();
        let data = input_data();
        let (run, _unregister) = register_bytes(&s, data.clone());
        let cases: &[(&str, &str, u16, Option<&[u8]>)] = &[
            ("first ten", "bytes=0-9", 206, Some(&data[0..10])),
            ("open ended", "bytes=100-", 206, Some(&data[100..])),
            ("suffix", "bytes=-10", 206, Some(&data[990..])),
            ("past end", "bytes=5000-", 416, None),
        ];
        for (name, rng, status, want) in cases {
            let path = run.input_url.strip_prefix(&s.addr_url()).unwrap();
            let resp = request(s.addr(), "GET", path, &[("Range", rng)], None, false);
            assert_eq!(resp.status, *status, "{}", name);
            if let Some(want) = want {
                assert_eq!(resp.body, *want, "{}", name);
            }
        }
        let path = run.input_url.strip_prefix(&s.addr_url()).unwrap();
        let resp = request(s.addr(), "GET", path, &[], None, false);
        assert_eq!((resp.status, resp.body.as_slice()), (200, data.as_slice()));
        let resp = request(s.addr(), "HEAD", path, &[], None, false);
        assert_eq!(resp.status, 200);
        assert_eq!(
            resp.headers.get("content-length").map(String::as_str),
            Some("1000")
        );
        assert!(resp.body.is_empty());
    }

    #[test]
    fn test_unknown_token_input() {
        let s = server();
        let resp = request(s.addr(), "GET", "/in/nosuchtoken", &[], None, false);
        assert_eq!(resp.status, 404);
    }

    #[test]
    fn test_listener_is_loopback() {
        let s = server();
        assert_eq!(s.addr().ip().to_string(), "127.0.0.1");
    }

    #[test]
    fn test_no_timeouts_except_header() {
        // Go's TestNoTimeoutsExceptHeader asserts the server config
        // (`ReadTimeout/WriteTimeout/IdleTimeout == 0`, `ReadHeaderTimeout ==
        // 10s`); hyper exposes no getter, so the port checks the behaviour that
        // config buys: a head that arrives in pieces over more than a second is
        // still served, because only the header read is bounded and by 10 s.
        // The 10 s value itself is [`HEADER_READ_TIMEOUT`], used directly by the
        // connection builder above.
        let s = server();
        let (run, _u) = register_bytes(&s, b"x".to_vec());
        let path = run.input_url.strip_prefix(&s.addr_url()).unwrap();
        let mut stream = std::net::TcpStream::connect(s.addr()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(stream, "GET {}", path).unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        write!(stream, " HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
        let resp = read_response(&mut stream);
        assert_eq!(resp.status, 200, "a slow head was timed out or dropped");
        assert_eq!(resp.body, b"x");
    }

    #[test]
    fn test_slow_reader_survives_stall() {
        let s = server();
        let data = vec![b'v'; 1 << 20];
        let (run, _u) = register_bytes(&s, data.clone());
        let path = run.input_url.strip_prefix(&s.addr_url()).unwrap();
        let mut stream = std::net::TcpStream::connect(s.addr()).unwrap();
        write!(
            stream,
            "GET {} HTTP/1.1\r\nHost: x\r\nRange: bytes=0-\r\nConnection: close\r\n\r\n",
            path
        )
        .unwrap();
        let mut one = [0u8; 1];
        let mut got = Vec::new();
        let mut tmp = [0u8; 8192];
        loop {
            let n = stream.read(&mut tmp).unwrap();
            got.extend_from_slice(&tmp[..n]);
            if find(&got, b"\r\n\r\n").is_some() {
                break;
            }
        }
        let head_end = find(&got, b"\r\n\r\n").unwrap() + 4;
        got.drain(..head_end);
        while got.is_empty() {
            stream.read_exact(&mut one).unwrap();
            got.push(one[0]);
        }
        std::thread::sleep(Duration::from_secs(3));
        let mut rest = Vec::new();
        while let Ok(n) = stream.read(&mut tmp) {
            if n == 0 {
                break;
            }
            rest.extend_from_slice(&tmp[..n]);
        }
        assert_eq!(got.len() + rest.len(), data.len());
    }

    #[test]
    fn test_unregister_waits_for_read() {
        let s = server();
        let data = vec![b'r'; 64 << 20];
        let (run, unregister) = register_bytes(&s, data);
        let path = run.input_url.strip_prefix(&s.addr_url()).unwrap();
        let mut stream = std::net::TcpStream::connect(s.addr()).unwrap();
        write!(
            stream,
            "GET {} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            path
        )
        .unwrap();
        // Read through the headers and one body byte.
        let mut buf = Vec::new();
        let mut tmp = [0u8; 8192];
        loop {
            let n = stream.read(&mut tmp).unwrap();
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = find(&buf, b"\r\n\r\n") {
                if buf.len() > pos + 4 {
                    break;
                }
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            unregister();
            let _ = tx.send(());
        });
        let early = rx.recv_timeout(Duration::from_millis(300));
        assert!(
            early.is_err(),
            "unregister returned while a read was in flight"
        );
        let mut rest = Vec::new();
        stream.read_to_end(&mut rest).unwrap();
        rx.recv_timeout(Duration::from_secs(5))
            .expect("unregister did not return after the read finished");
        handle.join().unwrap();
        let resp = request(s.addr(), "GET", path, &[], None, false);
        assert_eq!(resp.status, 404);
    }

    #[test]
    fn test_upload_chunked_reaches_callback() {
        let s = server();
        let c = Collector::new();
        let cc = c.clone();
        let (run, _u) = s.register(
            Arc::new(BytesFile(Vec::new())),
            Time::zero(),
            Some(Arc::new(move |name, body| cc.upload(name, body))),
        );
        let want = b"segment-bytes-".repeat(50000);
        let path = format!(
            "{}/seg-0.ts",
            run.output_base.strip_prefix(&s.addr_url()).unwrap()
        );
        let resp = request(s.addr(), "PUT", &path, &[], Some(&want), true);
        assert_eq!(resp.status, 200);
        assert_eq!(c.get("seg-0.ts").unwrap(), want);
    }

    #[test]
    fn test_upload_too_large_is_413() {
        let s = server();
        let c = Collector::new();
        let cc = c.clone();
        let (run, _u) = s.register(
            Arc::new(BytesFile(Vec::new())),
            Time::zero(),
            Some(Arc::new(move |name, body| cc.upload(name, body))),
        );
        let path = format!(
            "{}/seg-0.ts",
            run.output_base.strip_prefix(&s.addr_url()).unwrap()
        );
        let size = (MAX_UPLOAD + 1) as usize;
        let resp = request(s.addr(), "PUT", &path, &[], Some(&vec![0u8; size]), false);
        assert_eq!(resp.status, 413);
        assert!(
            c.errs.lock().unwrap().get("seg-0.ts").is_some(),
            "callback saw no read error for an oversized body"
        );
    }

    #[test]
    fn test_upload_truncated_chunked_is_read_error() {
        let s = server();
        let (tx, rx) = std::sync::mpsc::channel();
        let (run, _u) = s.register(
            Arc::new(BytesFile(Vec::new())),
            Time::zero(),
            Some(Arc::new(move |_name, body| {
                let mut buf = Vec::new();
                let err = body.read_to_end(&mut buf).err();
                let _ = tx.send(err.is_some());
                if err.is_some() {
                    400
                } else {
                    200
                }
            })),
        );
        let path = format!(
            "{}/seg-0.ts",
            run.output_base.strip_prefix(&s.addr_url()).unwrap()
        );
        let mut stream = std::net::TcpStream::connect(s.addr()).unwrap();
        write!(
            stream,
            "PUT {} HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n",
            path
        )
        .unwrap();
        drop(stream);
        assert!(
            rx.recv_timeout(Duration::from_secs(5))
                .expect("callback was not called"),
            "callback got no error for a truncated body"
        );
    }

    #[test]
    fn test_upload_unknown_token_is_404() {
        let s = server();
        let resp = request(
            s.addr(),
            "PUT",
            "/out/nosuchtoken/seg-0.ts",
            &[],
            Some(b"x"),
            false,
        );
        assert_eq!(resp.status, 404);
    }

    #[test]
    fn test_delete_answers_204_and_wrong_method_is_405() {
        let s = server();
        let c = Collector::new();
        let cc = c.clone();
        let (run, _u) = s.register(
            Arc::new(BytesFile(Vec::new())),
            Time::zero(),
            Some(Arc::new(move |name, body| cc.upload(name, body))),
        );
        let base = run.output_base.strip_prefix(&s.addr_url()).unwrap();
        let resp = request(
            s.addr(),
            "DELETE",
            &format!("{}/ffmpeg.m3u8", base),
            &[],
            None,
            false,
        );
        assert_eq!(resp.status, 204);
        let resp = request(
            s.addr(),
            "POST",
            &format!("{}/seg-0.ts", base),
            &[],
            Some(b"x"),
            false,
        );
        assert_eq!(resp.status, 405);
    }

    #[test]
    fn test_unregister_waits_for_upload() {
        let s = server();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = Arc::new(StdMutex::new(release_rx));
        let (run, unregister) = s.register(
            Arc::new(BytesFile(Vec::new())),
            Time::zero(),
            Some(Arc::new(move |_name, body| {
                let _ = started_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
                let mut buf = Vec::new();
                let _ = body.read_to_end(&mut buf);
                let _ = finished_tx.send(());
                200
            })),
        );
        let path = format!(
            "{}/seg-0.ts",
            run.output_base.strip_prefix(&s.addr_url()).unwrap()
        );
        let addr = s.addr();
        let handle =
            std::thread::spawn(move || request(addr, "PUT", &path, &[], Some(b"part"), true));
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let unregister_handle = std::thread::spawn(move || {
            unregister();
            let _ = done_tx.send(());
        });
        assert!(
            done_rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "unregister returned while an upload was in flight"
        );
        release_tx.send(()).unwrap();
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("unregister did not return after the upload finished");
        assert!(
            finished_rx.recv_timeout(Duration::from_secs(1)).is_ok(),
            "unregister returned before the callback finished"
        );
        let _ = handle.join();
        unregister_handle.join().unwrap();
    }

    /// The test Go has (`loopback_test.go:470`): a registered run's connection
    /// that is sitting idle is closed by `Close`. Go then also dials the closed
    /// listener's address and fails on a successful connect; that half is not
    /// ported, because it asserts on machine-wide socket state rather than on
    /// this server: `Close` releases an ephemeral port that a parallel test in
    /// the same process can be handed immediately, and the connect then lands on
    /// *that* listener and gets a reset (observed ~2 in 12 runs of the transcode
    /// tests, which is the intermittent failure this test used to show). What
    /// replaces it is deterministic and is what the test's name claims: the idle
    /// connection the server had accepted is closed, and the accept loop — the
    /// only owner of the listening socket — has exited.
    #[test]
    fn test_close_closes_idle_connections() {
        let s = server();
        let (run, _u) = register_bytes(&s, b"abc".to_vec());
        let path = run.input_url.strip_prefix(&s.addr_url()).unwrap();
        // A keep-alive connection: the request finishes and the connection stays
        // open for another one, so it is idle (not in flight) when Close runs.
        let mut stream = std::net::TcpStream::connect(s.addr()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(stream, "GET {} HTTP/1.1\r\nHost: x\r\n\r\n", path).unwrap();
        let resp = read_response(&mut stream);
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"abc");

        s.close().unwrap();

        // The idle connection is gone: the next read is EOF, not a response and
        // not a timeout.
        let mut one = [0u8; 1];
        assert_eq!(
            stream.read(&mut one).unwrap(),
            0,
            "the idle connection was still open after Close"
        );
        // Close stopped and joined the accept loop, so nothing holds the
        // listening socket any more; the state Close promised is also visible.
        assert!(
            s.join.lock().unwrap().is_none(),
            "the accept loop was still running after Close"
        );
        assert!(s.state.closed.load(Ordering::SeqCst));
        assert!(s.state.entries.lock().unwrap().is_empty());
        // A run registered after Close is refused, as Go's Register is.
        let (late, unregister) = register_bytes(&s, b"x".to_vec());
        assert!(late.input_url.is_empty() && late.output_base.is_empty());
        unregister();
        assert!(s.state.entries.lock().unwrap().is_empty());
    }

    #[test]
    fn test_real_ffmpeg_both_directions() {
        // Spawns a child process (ffmpeg): one slot from the shared child pool
        // for the test's whole body.
        let _slot = crate::test_support::child_slot();
        // A real encoder: one at a time across the whole suite, so the machine is
        // never running several ffmpeg encodes beside everything else.
        let _encoder = crate::test_support::serial_slot("real-encoder");
        let ffmpeg = match which("ffmpeg") {
            Some(p) => p,
            None => return,
        };
        let ffprobe = match which("ffprobe") {
            Some(p) => p,
            None => panic!("ffprobe is needed to check keyframes"),
        };
        let corpus = std::path::PathBuf::from(
            std::env::var("VOD_TEST_CORPUS").unwrap_or_else(|_| "tests/corpus/files".to_string()),
        );
        for fixture in ["avc_aac.mp4", "avc_aac.mkv"] {
            let path = corpus.join(fixture);
            let Ok(data) = std::fs::read(&path) else {
                continue;
            };
            let s = server();
            let c = Collector::new();
            let cc = c.clone();
            let (run, _u) = s.register(
                Arc::new(BytesFile(data)),
                Time::zero(),
                Some(Arc::new(move |name, body| cc.upload(name, body))),
            );
            let seg_dur = 4;
            let args = vec![
                ffmpeg.clone(),
                "-hide_banner".into(),
                "-nostdin".into(),
                "-loglevel".into(),
                "error".into(),
                "-y".into(),
                "-i".into(),
                run.input_url.clone(),
                "-map".into(),
                "0:v:0".into(),
                "-map".into(),
                "0:a:0".into(),
                "-vf".into(),
                "format=yuv420p".into(),
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-profile:v".into(),
                "high".into(),
                "-level:v".into(),
                "4.1".into(),
                "-crf".into(),
                "21".into(),
                "-maxrate".into(),
                "2M".into(),
                "-bufsize".into(),
                "4M".into(),
                "-sc_threshold".into(),
                "0".into(),
                "-force_key_frames".into(),
                format!("expr:gte(t,n_forced*{})", seg_dur),
                "-c:a".into(),
                "aac".into(),
                "-ac".into(),
                "2".into(),
                "-b:a".into(),
                "160k".into(),
                "-output_ts_offset".into(),
                "10.000".into(),
                "-muxdelay".into(),
                "0".into(),
                "-muxpreload".into(),
                "0".into(),
                "-f".into(),
                "hls".into(),
                "-hls_time".into(),
                seg_dur.to_string(),
                "-hls_list_size".into(),
                "0".into(),
                "-hls_playlist_type".into(),
                "event".into(),
                "-hls_segment_type".into(),
                "mpegts".into(),
                "-method".into(),
                "PUT".into(),
                "-http_persistent".into(),
                "1".into(),
                "-start_number".into(),
                "0".into(),
                "-hls_segment_filename".into(),
                format!("{}/seg-%d.ts", run.output_base),
                format!("{}/ffmpeg.m3u8", run.output_base),
            ];
            let out = std::process::Command::new(&ffmpeg)
                .args(&args[1..])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "ffmpeg: {}\n{}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            for k in 0..3 {
                let name = format!("seg-{}.ts", k);
                let seg = c
                    .get(&name)
                    .unwrap_or_else(|| panic!("{} was not uploaded", name));
                let tmp = tempfile::tempdir().unwrap();
                let seg_path = tmp.path().join("seg.ts");
                std::fs::write(&seg_path, &seg).unwrap();
                let probe = std::process::Command::new(&ffprobe)
                    .args([
                        "-v",
                        "error",
                        "-select_streams",
                        "v:0",
                        "-show_entries",
                        "packet=pts_time,flags",
                        "-of",
                        "csv=p=0",
                    ])
                    .arg(&seg_path)
                    .output()
                    .unwrap();
                let text = String::from_utf8_lossy(&probe.stdout);
                let first_line = text
                    .lines()
                    .next()
                    .expect("ffprobe reported no video packets");
                let mut parts = first_line.trim().split(',');
                let pts: f64 = parts.next().unwrap().parse().unwrap();
                let flags = parts.next().unwrap_or("");
                let want = 10.0 + (seg_dur * k) as f64;
                assert!(
                    (pts - want).abs() <= 0.001,
                    "{} first video pts {:.6}, want {:.3}",
                    name,
                    pts,
                    want
                );
                assert!(
                    flags.starts_with('K'),
                    "{} first packet is not a keyframe",
                    name
                );
            }
            assert!(c.get("ffmpeg.m3u8").is_some(), "playlist was not uploaded");
        }
    }

    fn which(name: &str) -> Option<String> {
        let path = std::env::var_os("PATH")?;
        for dir in std::env::split_paths(&path) {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p.to_string_lossy().into_owned());
            }
        }
        None
    }

    /// A logger that records `(level, message)` pairs.
    fn capture_logger() -> (
        crate::transcode::log::Logger,
        Arc<StdMutex<Vec<(String, String)>>>,
    ) {
        let lines = Arc::new(StdMutex::new(Vec::new()));
        let sink = lines.clone();
        let logger =
            crate::transcode::log::Logger::new(Arc::new(move |level: &str, message: &str| {
                sink.lock()
                    .unwrap()
                    .push((level.to_string(), message.to_string()));
            }));
        (logger, lines)
    }

    #[test]
    fn temporary_accept_errors_match_go() {
        use std::io::{Error, ErrorKind};
        // net.Error.Temporary for an accept error: EINTR, EMFILE, ENFILE,
        // EAGAIN/EWOULDBLOCK/ETIMEDOUT and accept-time ECONNRESET/ECONNABORTED.
        for error in [
            Error::from(ErrorKind::Interrupted),
            Error::from(ErrorKind::WouldBlock),
            Error::from(ErrorKind::TimedOut),
            Error::from(ErrorKind::ConnectionAborted),
            Error::from(ErrorKind::ConnectionReset),
        ] {
            assert!(temporary_accept_error(&error), "{error:?}");
        }
        #[cfg(unix)]
        for errno in [rustix::io::Errno::MFILE, rustix::io::Errno::NFILE] {
            let error = Error::from_raw_os_error(errno.raw_os_error());
            assert!(temporary_accept_error(&error), "{error:?}");
        }
        // A closed listener ("use of closed network connection") and any other
        // OS error end Serve in Go.
        for error in [
            Error::from(ErrorKind::PermissionDenied),
            Error::from(ErrorKind::InvalidInput),
        ] {
            assert!(!temporary_accept_error(&error), "{error:?}");
        }
    }

    #[test]
    fn accept_errors_log_and_stop_like_go() {
        let (logger, lines) = capture_logger();
        let addr: SocketAddr = "127.0.0.1:43210".parse().unwrap();
        // A temporary error doubles the backoff and is retried, logged as one
        // Error text line (Go's http: Accept error through ErrorLog).
        let mut backoff = Duration::ZERO;
        for want in ["5ms", "10ms", "20ms"] {
            let error = std::io::Error::from(std::io::ErrorKind::WouldBlock);
            backoff = accept_error(backoff, &error, addr, &logger).unwrap();
            assert_eq!(
                crate::transcode::log::duration_string(backoff.as_nanos() as i64),
                want
            );
        }
        // A permanent error is logged as loopback: serve with Go's OpError text
        // and stops the loop (None).
        let error = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(accept_error(backoff, &error, addr, &logger).is_none());
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 4, "{lines:#?}");
        assert_eq!(lines[0].0, "ERROR");
        assert!(lines[0]
            .1
            .starts_with("http: Accept error: accept tcp 127.0.0.1:43210: "));
        assert!(lines[0].1.ends_with("; retrying in 5ms"), "{}", lines[0].1);
        assert_eq!(lines[3].0, "ERROR");
        assert!(
            lines[3].1.starts_with("loopback: serve err="),
            "{}",
            lines[3].1
        );
        assert!(
            lines[3].1.contains("accept tcp 127.0.0.1:43210: "),
            "{lines:#?}"
        );
    }
}
