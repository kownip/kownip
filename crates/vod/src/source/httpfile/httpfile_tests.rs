use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::error::{CONTEXT_CANCELED, EOF, ERR_CLOSED, ERR_UNEXPECTED_EOF};
use crate::source::sourcetest::CountingSource;
use crate::source::Source;

use super::raw::{Dialer, TestDialer};

// ---- a small HTTP/1.1 server (Go's httptest.Server) ----

struct Req {
    path: String,
    headers: Vec<(String, String)>,
    stream: TcpStream,
    /// Whether the connection came from a socket of this test process, which is
    /// this test's own client. The listener is a loopback port any local process
    /// can reach (a tool probing newly opened ports sends `GET /`), so a request
    /// from anywhere else is never counted as the client's.
    own: bool,
}

impl Req {
    fn header(&self, name: &str) -> String {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    /// `r.Context().Done()`: the client closed the connection.
    fn closed(&self) -> bool {
        self.stream.set_nonblocking(true).unwrap();
        let r = self.stream.peek(&mut [0u8; 1]);
        self.stream.set_nonblocking(false).unwrap();
        match r {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
        }
    }
}

#[derive(Default)]
struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// Content-Length to announce; defaults to the body length.
    declared_len: Option<usize>,
    /// Write the body in flushed chunks of this size.
    chunk: Option<usize>,
    /// Credited with the bytes written (the fake's `written` counter).
    written_to: Option<Arc<Fake>>,
}

impl Resp {
    fn status(code: u16) -> Resp {
        Resp {
            status: code,
            ..Default::default()
        }
    }

    fn header(&mut self, k: &str, v: &str) {
        self.headers.retain(|(hk, _)| !hk.eq_ignore_ascii_case(k));
        self.headers.push((k.to_string(), v.to_string()));
    }
}

type Handler = Arc<dyn Fn(&Req) -> Option<Resp> + Send + Sync>;

struct TestServer {
    url: String,
    stop: Arc<AtomicBool>,
    addr: std::net::SocketAddr,
}

impl TestServer {
    fn start(handler: Handler) -> TestServer {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = ln.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if st.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let h = handler.clone();
                std::thread::spawn(move || serve_conn(conn, h));
            }
        });
        TestServer {
            url: format!("http://{addr}"),
            stop,
            addr,
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
    }
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        206 => "Partial Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        412 => "Precondition Failed",
        416 => "Requested Range Not Satisfiable",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

fn serve_conn(conn: TcpStream, handler: Handler) {
    let _ = conn.set_nodelay(true);
    let own = conn
        .peer_addr()
        .map(|peer| crate::test_support::peer_is_own(&peer))
        .unwrap_or(false);
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let mut w = conn.try_clone().unwrap();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let mut headers = Vec::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 {
                return;
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.push((k.to_string(), v.trim().to_string()));
            }
        }
        let req = Req {
            path,
            headers,
            stream: conn.try_clone().unwrap(),
            own,
        };
        let Some(resp) = handler(&req) else {
            return;
        };
        let declared = resp.declared_len.unwrap_or(resp.body.len());
        let mut head = format!("HTTP/1.1 {} {}\r\n", resp.status, status_text(resp.status));
        for (k, v) in &resp.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str(&format!("Content-Length: {declared}\r\n\r\n"));
        if w.write_all(head.as_bytes()).is_err() {
            return;
        }
        let chunk = resp.chunk.unwrap_or(resp.body.len().max(1));
        let mut written = 0usize;
        let mut ok = true;
        for part in resp.body.chunks(chunk) {
            if w.write_all(part).is_err() {
                ok = false;
                break;
            }
            written += part.len();
        }
        if let Some(f) = &resp.written_to {
            if own {
                f.add_written(written as i64);
            }
        }
        // A handler that writes less than it announced makes the server drop
        // the connection (Go does the same).
        if !ok || written != declared {
            let _ = w.shutdown(std::net::Shutdown::Both);
            return;
        }
    }
}

// ---- the configurable fake (Go's `fake`) ----

#[derive(Default)]
struct FakeState {
    data: Vec<u8>,
    ignore_range: bool,
    status: u16,
    etag: String,
    last_modified: String,
    truncate: usize,
    bad_start: bool,
    short_range: bool,
    shift_back: bool,
    short_body: usize,
    change_total: i64,
    delay: Duration,
    block: bool,

    started: Option<SyncSender<()>>,
    done: Option<SyncSender<()>>,

    requests: usize,
    ranges: Vec<String>,
    if_matches: Vec<String>,
    written: i64,
}

/// fake is a configurable HTTP server: it can honour or ignore Range, set or
/// omit ETag/Last-Modified, truncate or corrupt Content-Range, change the
/// reported total, delay, and block until the client cancels. It records what
/// the client asked for.
struct Fake {
    st: Mutex<FakeState>,
}

struct DoneGuard(Option<SyncSender<()>>);

impl Drop for DoneGuard {
    fn drop(&mut self) {
        if let Some(d) = &self.0 {
            let _ = d.try_send(());
        }
    }
}

/// `fakeServer`: the server plus its fake.
struct FakeServer {
    srv: TestServer,
    fake: Arc<Fake>,
}

impl std::ops::Deref for FakeServer {
    type Target = Fake;
    fn deref(&self) -> &Fake {
        &self.fake
    }
}

impl FakeServer {
    fn url(&self) -> &str {
        &self.srv.url
    }
}

impl Fake {
    fn new(f: impl FnOnce(&mut FakeState)) -> Arc<Fake> {
        let mut st = FakeState::default();
        f(&mut st);
        Arc::new(Fake { st: Mutex::new(st) })
    }

    fn server(self: &Arc<Fake>) -> FakeServer {
        let me = self.clone();
        let srv = TestServer::start(Arc::new(move |r: &Req| me.serve(r)));
        FakeServer {
            srv,
            fake: self.clone(),
        }
    }

    fn serve(self: &Arc<Fake>, r: &Req) -> Option<Resp> {
        let (
            data,
            ignore_range,
            status,
            etag,
            last_modified,
            truncate,
            bad_start,
            short_range,
            shift_back,
            short_body,
            change_total,
            delay,
            block,
            started,
            done,
        );
        {
            let mut s = self.st.lock().unwrap();
            // Only this test's client is counted; a foreign probe's `GET /`
            // is not part of what the test asked for.
            if r.own {
                s.requests += 1;
                s.ranges.push(r.header("Range"));
                s.if_matches.push(r.header("If-Match"));
            }
            data = s.data.clone();
            ignore_range = s.ignore_range;
            status = s.status;
            etag = s.etag.clone();
            last_modified = s.last_modified.clone();
            truncate = s.truncate;
            bad_start = s.bad_start;
            short_range = s.short_range;
            shift_back = s.shift_back;
            short_body = s.short_body;
            change_total = s.change_total;
            delay = s.delay;
            block = s.block;
            started = s.started.clone();
            done = s.done.clone();
        }
        if let Some(st) = &started {
            let _ = st.try_send(());
        }
        let _done = DoneGuard(done);
        if block {
            while !r.closed() {
                std::thread::sleep(Duration::from_millis(5));
            }
            return None;
        }
        if !delay.is_zero() {
            let t0 = Instant::now();
            while t0.elapsed() < delay {
                if r.closed() {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        if status != 0 {
            return Some(Resp::status(status));
        }
        let mut resp = Resp::default();
        if !etag.is_empty() {
            resp.header("ETag", &etag);
            // RFC 7232 s3.1: If-Match uses strong comparison, so a weak ETag never matches.
            let im = r.header("If-Match");
            if !im.is_empty() && (im != etag || etag.starts_with("W/")) {
                return Some(Resp::status(412));
            }
        }
        if !last_modified.is_empty() {
            resp.header("Last-Modified", &last_modified);
        }
        if ignore_range {
            // writeWhole: a 200 in flushed chunks so a client that closes the
            // body early makes the write fail; written then stays below len(data).
            resp.status = 200;
            resp.body = data;
            resp.chunk = Some(32 << 10);
            resp.written_to = Some(self.clone());
            return Some(resp);
        }

        let Some((mut start, mut end)) = parse_test_range(&r.header("Range")) else {
            let mut e = Resp::status(400);
            e.body = b"bad range\n".to_vec();
            return Some(e);
        };
        let size = data.len() as i64;
        let mut total = size;
        if change_total != 0 {
            total = change_total;
        }
        if start >= size {
            resp.header("Content-Range", &format!("bytes */{size}"));
            resp.status = 416;
            return Some(resp);
        }
        if end >= size {
            end = size - 1;
        }
        if shift_back && start > 0 {
            start -= 1;
        }
        let (mut cr_start, mut cr_end) = (start, end);
        if bad_start {
            cr_start += 1;
        }
        if short_range && cr_end > cr_start {
            cr_end = cr_start;
        }
        resp.header(
            "Content-Range",
            &format!("bytes {cr_start}-{cr_end}/{total}"),
        );
        let mut body = data[start as usize..=end as usize].to_vec();
        if short_body > 0 && body.len() > short_body {
            body.truncate(body.len() - short_body);
        }
        resp.declared_len = Some(body.len());
        resp.status = 206;
        if truncate > 0 {
            if truncate >= body.len() {
                body.clear();
            } else {
                body.truncate(body.len() - truncate);
            }
        }
        resp.body = body;
        resp.written_to = Some(self.clone());
        Some(resp)
    }

    fn add_written(&self, n: i64) {
        self.st.lock().unwrap().written += n;
    }

    fn count(&self) -> usize {
        self.st.lock().unwrap().requests
    }

    fn ranges_seen(&self) -> Vec<String> {
        self.st.lock().unwrap().ranges.clone()
    }

    fn if_match_seen(&self) -> Vec<String> {
        self.st.lock().unwrap().if_matches.clone()
    }

    fn written_bytes(&self) -> i64 {
        self.st.lock().unwrap().written
    }

    fn set_etag(&self, v: &str) {
        self.st.lock().unwrap().etag = v.to_string();
    }
    fn set_ignore_range(&self, v: bool) {
        self.st.lock().unwrap().ignore_range = v;
    }
    fn set_truncate(&self, n: usize) {
        self.st.lock().unwrap().truncate = n;
    }
    fn set_bad_start(&self, v: bool) {
        self.st.lock().unwrap().bad_start = v;
    }
    fn set_shift_back(&self, v: bool) {
        self.st.lock().unwrap().shift_back = v;
    }
    fn set_short_body(&self, n: usize) {
        self.st.lock().unwrap().short_body = n;
    }
    fn set_short_range(&self, v: bool) {
        self.st.lock().unwrap().short_range = v;
    }
    fn set_change_total(&self, n: i64) {
        self.st.lock().unwrap().change_total = n;
    }
    fn set_block_until_cancel(&self, v: bool) {
        self.st.lock().unwrap().block = v;
    }
    fn set_notify(&self, started: Option<SyncSender<()>>, done: Option<SyncSender<()>>) {
        let mut s = self.st.lock().unwrap();
        s.started = started;
        s.done = done;
    }
}

fn parse_test_range(s: &str) -> Option<(i64, i64)> {
    let rest = s.strip_prefix("bytes=")?;
    let (a, b) = rest.split_once('-')?;
    let start: i64 = a.parse().ok()?;
    let end: i64 = b.parse().ok()?;
    if end < start {
        return None;
    }
    Some((start, end))
}

fn test_data(n: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 131 + 17) % 251) as u8).collect()
}

fn secret_url(base: &str) -> String {
    format!("{base}/movie.mp4?token=SECRET")
}

fn bg() -> Context {
    Context::background()
}

fn must_open(raw_url: &str, client: Option<&HttpClient>, opts: &[OpenOption]) -> Box<dyn File> {
    open(&bg(), raw_url, client, opts).unwrap_or_else(|e| panic!("Open: {e}"))
}

fn contains_secret(e: &Error) -> bool {
    e.to_string().contains("SECRET")
}

fn is_eof(e: &Option<Error>) -> bool {
    e.as_ref().is_some_and(|e| e.is(&EOF))
}

fn recv(rx: &Receiver<()>, secs: u64) -> bool {
    rx.recv_timeout(Duration::from_secs(secs)).is_ok()
}

/// http.ParseTime on the fixed test date.
fn want_time(lm: &str) -> Time {
    parse_http_time(lm).expect("ParseTime")
}

#[test]
fn open_first_request() {
    let data = test_data(1000);
    let lm = "Wed, 21 Oct 2015 07:28:00 GMT";
    let fk = Fake::new(|s| {
        s.data = data.clone();
        s.etag = "\"abc\"".into();
        s.last_modified = lm.into();
    });
    let srv = fk.server();

    let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
    let _ = &f;

    assert_eq!(srv.count(), 1, "server requests");
    assert_eq!(
        srv.ranges_seen(),
        vec!["bytes=0-63".to_string()],
        "range headers"
    );
    assert_eq!(f.size(), data.len() as i64, "Size");
    assert!(
        f.mod_time().equal(&want_time(lm)),
        "ModTime = {:?}",
        f.mod_time()
    );
    assert_eq!(f.version(), "etag:\"abc\"", "Version");
    let stats = stats_of(&*f).expect("StatsOf returned ok=false for a file from this package");
    assert!(
        stats.requests == 1 && stats.bytes == 64,
        "Stats = {stats:?}, want Requests=1 Bytes=64"
    );

    let mut buf = vec![0u8; 64];
    let (n, err) = f.read_at(&mut buf, 0);
    assert!(
        err.is_none() && n == 64,
        "ReadAt inside first window = {n}, {err:?}; want 64, nil"
    );
    assert_eq!(buf, data[..64], "ReadAt returned wrong bytes");
    assert_eq!(
        srv.count(),
        1,
        "read inside the first window made a request: {} total",
        srv.count()
    );
}

#[test]
fn open_default_window() {
    let data = test_data(300000);
    let fk = Fake::new(|s| s.data = data.clone());
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[]);
    assert_eq!(
        srv.ranges_seen(),
        vec!["bytes=0-262143".to_string()],
        "range headers"
    );
    let stats = stats_of(&*f).expect("stats");
    assert_eq!(stats.bytes, 262144, "Stats = {stats:?}");
}

#[test]
fn open_status_mapping() {
    let cases = [
        ("not found", 404u16, "404", true),
        ("forbidden", 403, "403", false),
        ("unauthorized", 401, "401", false),
        ("server error", 500, "500", false),
    ];
    for (name, status, want_code, want_not_found) in cases {
        let fk = Fake::new(|s| {
            s.data = test_data(100);
            s.status = status;
        });
        let srv = fk.server();
        let r = open(&bg(), &secret_url(srv.url()), None, &[]);
        let Err(err) = r else {
            panic!("{name}: Open succeeded, want error with status {want_code}");
        };
        assert!(
            err.to_string().contains(want_code),
            "{name}: error {err} does not contain status {want_code}"
        );
        assert_eq!(
            err.is(&ERR_NOT_FOUND),
            want_not_found,
            "{name}: errors.Is(err, ErrNotFound)"
        );
        assert!(
            !contains_secret(&err),
            "{name}: error leaks the token: {err}"
        );
    }
}

#[test]
fn open_range_unsupported_does_not_drain() {
    let data = test_data(16 << 20);
    let (done_tx, done_rx) = sync_channel(1);
    let fk = Fake::new(|s| {
        s.data = data.clone();
        s.ignore_range = true;
        s.done = Some(done_tx);
    });
    let srv = fk.server();

    let Err(err) = open(&bg(), &secret_url(srv.url()), None, &[with_window(1024)]) else {
        panic!("Open succeeded");
    };
    assert!(
        err.is(&ERR_RANGE_UNSUPPORTED),
        "Open error = {err}, want ErrRangeUnsupported"
    );
    assert!(!contains_secret(&err), "error leaks the token: {err}");
    assert!(
        recv(&done_rx, 10),
        "handler did not stop after the body was closed"
    );
    // The writer credits `written` after it stops; wait for it to settle.
    std::thread::sleep(Duration::from_millis(50));
    let written = srv.written_bytes();
    assert!(
        written < data.len() as i64,
        "server wrote {written} of {} bytes: the body was fully consumed",
        data.len()
    );
    let got = srv.ranges_seen();
    assert!(
        !got.is_empty() && got[0] == "bytes=0-1023",
        "range headers = {got:?}, want the first one to be bytes=0-1023"
    );
}

#[test]
fn empty_object() {
    let fk = Fake::new(|_| {});
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
    assert_eq!(f.size(), 0, "Size");
    assert_eq!(f.version(), "size:0", "Version");
    assert!(
        f.mod_time().is_zero(),
        "ModTime = {:?}, want zero",
        f.mod_time()
    );
    let (n, err) = f.read_at(&mut [0u8; 1], 0);
    assert!(
        n == 0 && is_eof(&err),
        "ReadAt(1, 0) = {n}, {err:?}; want 0, io.EOF"
    );
    let (n, err) = f.read_at(&mut [], 0);
    assert!(
        n == 0 && is_eof(&err),
        "ReadAt(0, 0) = {n}, {err:?}; want 0, io.EOF"
    );
    assert_eq!(srv.count(), 1, "server requests");
}

#[test]
fn version_forms() {
    let data = test_data(1234);
    let cases = [
        ("etag", "\"v1\"", "", "etag:\"v1\""),
        ("weak etag", "W/\"weak\"", "", "etag:W/\"weak\""),
        (
            "last modified",
            "",
            "Wed, 21 Oct 2015 07:28:00 GMT",
            "lm:1234-Wed, 21 Oct 2015 07:28:00 GMT",
        ),
        ("size only", "", "", "size:1234"),
    ];
    for (name, etag, lm, want) in cases {
        let fk = Fake::new(|s| {
            s.data = data.clone();
            s.etag = etag.into();
            s.last_modified = lm.into();
        });
        let srv = fk.server();
        let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
        assert_eq!(f.version(), want, "{name}: Version");
        assert!(
            !f.version().contains("SECRET"),
            "{name}: Version leaks the token: {}",
            f.version()
        );
        if lm.is_empty() && !f.mod_time().is_zero() {
            panic!(
                "{name}: ModTime = {:?}, want zero without Last-Modified",
                f.mod_time()
            );
        }
    }
}

/// A small deterministic generator standing in for math/rand.
struct Rng(u64);

impl Rng {
    fn intn(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

#[test]
fn read_at_property_loop() {
    let data = test_data(5000);
    for window in [64usize, 256, 1024] {
        let fk = Fake::new(|s| {
            s.data = data.clone();
            s.etag = "\"p\"".into();
        });
        let srv = fk.server();
        let f = must_open(&secret_url(srv.url()), None, &[with_window(window as i64)]);

        let mut rng = Rng(window as u64 * 0x9e3779b97f4a7c15 + 1);
        for _ in 0..500 {
            let off = rng.intn(data.len() + 100) as i64 - 50;
            let length = rng.intn(2 * window + 10);
            let mut p = vec![0u8; length];
            let (n, err) = f.read_at(&mut p, off);

            if off < 0 {
                assert!(
                    err.is_some(),
                    "window {window}: ReadAt(len={length}, off={off}) = {n}, nil; want an error"
                );
                assert_eq!(
                    n, 0,
                    "window {window}: ReadAt(len={length}, off={off}) = {n}; want 0"
                );
                continue;
            }
            if off >= data.len() as i64 {
                assert!(n == 0 && is_eof(&err), "window {window}: ReadAt(len={length}, off={off}) = {n}, {err:?}; want 0, io.EOF");
                continue;
            }

            let mut want_n = length;
            if want_n as i64 > data.len() as i64 - off {
                want_n = (data.len() as i64 - off) as usize;
            }
            let at_end = off + want_n as i64 == data.len() as i64;
            assert_eq!(
                n, want_n,
                "window {window}: ReadAt(len={length}, off={off}) n"
            );
            if at_end {
                assert!(is_eof(&err), "window {window}: ReadAt(len={length}, off={off}) err = {err:?}, want io.EOF at end");
            } else {
                assert!(
                    err.is_none(),
                    "window {window}: ReadAt(len={length}, off={off}) err = {err:?}, want nil"
                );
            }
            if want_n > 0 {
                assert_eq!(
                    &p[..want_n],
                    &data[off as usize..off as usize + want_n],
                    "window {window}: ReadAt(len={length}, off={off}) returned wrong bytes"
                );
            }
        }
    }
}

#[test]
fn sequential_read_budget() {
    let data = test_data(100000);
    const WINDOW: i64 = 4096;
    let fk = Fake::new(|s| {
        s.data = data.clone();
        s.etag = "\"budget\"".into();
    });
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(WINDOW)]);

    for i in 0..1000usize {
        let off = (i * 100) as i64;
        let mut buf = vec![0u8; 100];
        let (n, err) = f.read_at(&mut buf, off);
        assert_eq!(n, 100, "read {i} at {off}: n");
        let at_end = off + 100 == data.len() as i64;
        if at_end {
            assert!(is_eof(&err), "last read err = {err:?}, want io.EOF");
        } else {
            assert!(err.is_none(), "read {i} at {off}: {err:?}");
        }
        assert_eq!(
            buf,
            data[off as usize..off as usize + 100],
            "read {i} at {off}: wrong bytes"
        );
    }

    let stats = stats_of(&*f).expect("StatsOf returned ok=false");
    let limit = (data.len() as i64 + WINDOW - 1) / WINDOW + 2;
    assert!(
        stats.requests >= 2,
        "requests = {}, want more than the Open request",
        stats.requests
    );
    assert!(
        stats.requests <= limit,
        "requests = {}, want at most {limit} (ceil({}/{WINDOW})+2)",
        stats.requests,
        data.len()
    );
}

#[test]
fn large_read_bypasses_window() {
    let data = test_data(1 << 20);
    let fk = Fake::new(|s| {
        s.data = data.clone();
        s.etag = "\"big\"".into();
    });
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(1024)]);

    let before = srv.count();
    let off = 5000i64;
    let mut buf = vec![0u8; 4096];
    let (n, err) = f.read_at(&mut buf, off);
    assert!(
        err.is_none() && n == buf.len(),
        "ReadAt = {n}, {err:?}; want {}, nil",
        buf.len()
    );
    assert_eq!(
        buf,
        data[off as usize..off as usize + buf.len()],
        "large read returned wrong bytes"
    );
    assert_eq!(
        srv.count() - before,
        1,
        "large read made wrong number of requests, want exactly 1"
    );
    let ranges = srv.ranges_seen();
    assert_eq!(
        ranges.last().unwrap(),
        "bytes=5000-9095",
        "large read range"
    );
}

#[test]
fn read_at_bad_content_range() {
    type Setup = fn(&Fake);
    let cases: [(&str, Setup); 3] = [
        ("start mismatch", |f| f.set_bad_start(true)),
        ("end does not cover", |f| f.set_short_range(true)),
        ("start shifted back, length consistent", |f| {
            f.set_shift_back(true)
        }),
    ];
    for (name, setup) in cases {
        let fk = Fake::new(|s| {
            s.data = test_data(10000);
            s.etag = "\"r\"".into();
        });
        let srv = fk.server();
        let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
        setup(&fk);
        let (n, err) = f.read_at(&mut [0u8; 100], 5000);
        let err = err.unwrap_or_else(|| panic!("{name}: ReadAt = {n}, nil; want an error"));
        assert!(
            !contains_secret(&err),
            "{name}: error leaks the token: {err}"
        );
    }
}

#[test]
fn read_at_truncated_body() {
    let fk = Fake::new(|s| {
        s.data = test_data(10000);
        s.etag = "\"t\"".into();
    });
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
    srv.set_truncate(10);
    let (n, err) = f.read_at(&mut [0u8; 100], 5000);
    let err = err.unwrap_or_else(|| panic!("ReadAt = {n}, nil; want io.ErrUnexpectedEOF"));
    assert!(
        err.is(&ERR_UNEXPECTED_EOF),
        "ReadAt = {n}, {err}; want io.ErrUnexpectedEOF"
    );
    assert!(!contains_secret(&err), "error leaks the token: {err}");
}

/// A body that is shorter than its Content-Range but agrees with its own
/// Content-Length is a clean end of stream, not a transport error: only the
/// explicit length check can see it.
#[test]
fn read_at_short_body_consistent_length() {
    let fk = Fake::new(|s| {
        s.data = test_data(10000);
        s.etag = "\"s\"".into();
    });
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
    srv.set_short_body(10);
    let (n, err) = f.read_at(&mut [0u8; 100], 5000);
    assert!(
        err.as_ref().is_some_and(|e| e.is(&ERR_UNEXPECTED_EOF)),
        "ReadAt = {n}, {err:?}; want io.ErrUnexpectedEOF"
    );
}

#[test]
fn read_at_range_unsupported() {
    let fk = Fake::new(|s| {
        s.data = test_data(8192);
        s.etag = "\"u\"".into();
    });
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
    srv.set_ignore_range(true);
    let (_, err) = f.read_at(&mut [0u8; 100], 5000);
    let err = err.expect("ReadAt error");
    assert!(
        err.is(&ERR_RANGE_UNSUPPORTED),
        "ReadAt error = {err}, want ErrRangeUnsupported"
    );
    assert!(!contains_secret(&err), "error leaks the token: {err}");
}

#[test]
fn if_match_and_changed() {
    let fk = Fake::new(|s| {
        s.data = test_data(10000);
        s.etag = "\"v1\"".into();
    });
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);

    // A fetch after Open must carry the ETag from the first response.
    let (_, err) = f.read_at(&mut [0u8; 10], 5000);
    assert!(err.is_none(), "first uncached read: {err:?}");
    let seen = srv.if_match_seen();
    assert!(
        seen.len() >= 2 && seen.last().unwrap() == "\"v1\"",
        "If-Match headers = {seen:?}, want the last one to be \"v1\""
    );

    // Replace the object: the server answers 412 to If-Match.
    srv.set_etag("\"v2\"");
    let (n, err) = f.read_at(&mut [0u8; 100], 8000);
    let err = err.unwrap_or_else(|| panic!("ReadAt = {n}, nil; want ErrChanged"));
    assert!(err.is(&ERR_CHANGED), "ReadAt = {n}, {err}; want ErrChanged");
    assert!(!contains_secret(&err), "error leaks the token: {err}");
}

/// The raw HTTP/1.1 fallback keeps httpfile's range and validator semantics:
/// the target is not representable by the URL crate (literal dot segments),
/// yet the first request is the ranged GET and a later read carries the strong
/// ETag from Open as If-Match.
#[test]
fn raw_path_reads_ranges_and_forwards_the_validator() {
    let fk = Fake::new(|s| {
        s.data = test_data(10000);
        s.etag = "\"v1\"".into();
    });
    let srv = fk.server();
    let url = format!("{}/a/../movie.mp4?token=SECRET", srv.url());
    let f = must_open(&url, None, &[with_window(64)]);
    assert_eq!(f.size(), 10000);
    assert_eq!(srv.ranges_seen(), vec!["bytes=0-63"]);

    let (n, err) = f.read_at(&mut [0u8; 10], 5000);
    assert_eq!(n, 10);
    assert!(err.is_none(), "raw-path read: {err:?}");
    let ranges = srv.ranges_seen();
    assert_eq!(ranges[1], "bytes=5000-5063", "ranges = {ranges:?}");
    let validators = srv.if_match_seen();
    assert_eq!(validators[0], "", "Open has no validator yet");
    assert_eq!(validators[1], "\"v1\"", "validators = {validators:?}");
}

/// A hostile `Content-Range` whose range length is `math.MaxInt64` overflows
/// `want + 1` in both implementations. Go's `io.LimitReader` receives the
/// wrapped negative limit, reads nothing, so `readExact` sees a short body and
/// returns `io.ErrUnexpectedEOF`; the connection is closed without draining the
/// 16 MiB the server offers. Both transports share `readExact`, so both routes
/// are pinned, and the server's write counter proves the stream was not read.
#[test]
fn hostile_content_range_is_bounded_on_both_routes() {
    const BODY: usize = 16 << 20;
    for (name, target) in [("reqwest", "/movie.mp4"), ("raw", "/a/../movie.mp4")] {
        let written = Fake::new(|_| {});
        let body = test_data(BODY);
        let handler_body = body.clone();
        let counter = written.clone();
        let srv = TestServer::start(Arc::new(move |_: &Req| {
            Some(Resp {
                status: 206,
                headers: vec![(
                    "Content-Range".to_string(),
                    "bytes 0-9223372036854775806/9223372036854775807".to_string(),
                )],
                body: handler_body.clone(),
                declared_len: Some(handler_body.len()),
                written_to: Some(counter.clone()),
                ..Default::default()
            })
        }));
        let url = format!("{}{}?token=SECRET", srv.url, target);
        let err = match open(&bg(), &url, None, &[with_window(64)]) {
            Ok(_) => panic!("{name}: hostile Content-Range opened successfully"),
            Err(e) => e,
        };
        assert!(
            err.is(&ERR_UNEXPECTED_EOF),
            "{name}: Open error = {err}, want io.ErrUnexpectedEOF"
        );
        assert!(
            !contains_secret(&err),
            "{name}: error leaks the token: {err}"
        );
        // The client must not read the body: the server's write of 16 MiB onto
        // a connection nobody drains cannot finish.
        std::thread::sleep(Duration::from_millis(150));
        let written = written.written_bytes() as usize;
        assert!(
            written < BODY / 2,
            "{name}: read {written} of {BODY} body bytes before failing"
        );
    }
}

/// A cancelled Context releases a dial that is still resolving/connecting and
/// reports the context error, not a transport or short-body one.
#[test]
fn raw_dial_releases_on_context_cancel() {
    let (ctx, cancel) = Context::background().with_cancel();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        cancel.cancel();
    });
    let dialer = Dialer::for_test(
        |_, _| Ok(vec!["127.0.0.1:9".parse().expect("addr")]),
        |_| {
            Box::pin(async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionRefused,
                    "connect was not reached",
                ))
            })
        },
        Duration::from_secs(30),
    );
    let _guard = TestDialer::install("raw-dial-cancel.test", dialer);

    let started = Instant::now();
    let err = match open(
        &ctx,
        "http://raw-dial-cancel.test/a/../movie.mp4",
        None,
        &[with_window(64)],
    ) {
        Ok(_) => panic!("a cancelled open succeeded"),
        Err(e) => e,
    };
    assert!(
        err.is(&CONTEXT_CANCELED),
        "Open error = {err}, want context.Canceled"
    );
    let bound = crate::test_support::prompt_bound(Duration::from_millis(100));
    assert!(
        started.elapsed() < bound,
        "Open took {:?} after the cancel, past {bound:?}",
        started.elapsed()
    );
}

/// A weak ETag cannot be used with If-Match (strong comparison), so Open must not
/// send it: doing so would fail every later read with a false ErrChanged.
#[test]
fn weak_etag_is_not_sent_as_if_match() {
    let fk = Fake::new(|s| {
        s.data = test_data(10000);
        s.etag = "W/\"weak\"".into();
    });
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
    let (_, err) = f.read_at(&mut [0u8; 10], 5000);
    assert!(err.is_none(), "uncached read with a weak ETag: {err:?}");
    for v in srv.if_match_seen() {
        assert!(v.is_empty(), "If-Match {v:?} sent for a weak ETag");
    }
}

#[test]
fn total_change_without_etag() {
    let fk = Fake::new(|s| s.data = test_data(10000));
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
    assert_eq!(f.version(), "size:10000", "Version");
    srv.set_change_total(20000);
    let (n, err) = f.read_at(&mut [0u8; 100], 5000);
    let err = err.unwrap_or_else(|| panic!("ReadAt = {n}, nil; want ErrChanged"));
    assert!(err.is(&ERR_CHANGED), "ReadAt = {n}, {err}; want ErrChanged");
    assert!(!contains_secret(&err), "error leaks the token: {err}");
}

#[test]
fn concurrent_read_at() {
    let data = Arc::new(test_data(128 * 1024));
    let fk = Fake::new(|s| {
        s.data = (*data).clone();
        s.etag = "\"c\"".into();
    });
    let srv = fk.server();
    let f: Arc<dyn File> = Arc::from(must_open(
        &secret_url(srv.url()),
        None,
        &[with_window(4096)],
    ));

    const GOROUTINES: usize = 16;
    const READS_EACH: usize = 100;
    const READ_SIZE: usize = 256;
    let handles: Vec<_> = (0..GOROUTINES)
        .map(|g| {
            let (f, data) = (f.clone(), data.clone());
            std::thread::spawn(move || -> std::result::Result<(), String> {
                let mut buf = vec![0u8; READ_SIZE];
                for i in 0..READS_EACH {
                    let off = (g * 101 + i * 7919) % (data.len() - READ_SIZE);
                    let (n, err) = f.read_at(&mut buf, off as i64);
                    if let Some(e) = err {
                        return Err(format!("ReadAt({off}): {e}"));
                    }
                    if n != READ_SIZE || buf[..] != data[off..off + READ_SIZE] {
                        return Err(format!("ReadAt({off}) returned wrong bytes"));
                    }
                }
                Ok(())
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap().unwrap();
    }
}

#[test]
fn context_cancel_after_cancel() {
    let fk = Fake::new(|s| s.data = test_data(10000));
    let srv = fk.server();
    let (ctx, cancel) = bg().with_cancel();
    let f = open(&ctx, &secret_url(srv.url()), None, &[with_window(64)]).expect("Open");
    cancel.cancel();
    let (n, err) = f.read_at(&mut [0u8; 100], 5000);
    let err =
        err.unwrap_or_else(|| panic!("ReadAt = {n}, nil; want an error wrapping context.Canceled"));
    assert!(
        err.is(&CONTEXT_CANCELED),
        "ReadAt = {n}, {err}; want an error wrapping context.Canceled"
    );
    assert!(!contains_secret(&err), "error leaks the token: {err}");
    let _ = f.close();
}

#[test]
fn context_cancel_in_flight() {
    let fk = Fake::new(|s| s.data = test_data(10000));
    let srv = fk.server();
    let (ctx, cancel) = bg().with_cancel();
    let f: Arc<dyn File> =
        Arc::from(open(&ctx, &secret_url(srv.url()), None, &[with_window(64)]).expect("Open"));

    let (started_tx, started_rx) = sync_channel(1);
    let (done_tx, done_rx) = sync_channel(1);
    srv.set_notify(Some(started_tx), Some(done_tx));
    srv.set_block_until_cancel(true);

    let (errc_tx, errc_rx) = sync_channel(1);
    let f2 = f.clone();
    std::thread::spawn(move || {
        let (_, err) = f2.read_at(&mut [0u8; 100], 5000);
        let _ = errc_tx.send(err);
    });
    assert!(
        recv(&started_rx, 5),
        "read request never reached the server"
    );
    cancel.cancel();
    match errc_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(err) => {
            let err = err.expect("ReadAt error");
            assert!(
                err.is(&CONTEXT_CANCELED),
                "ReadAt error = {err}, want context.Canceled"
            );
            assert!(!contains_secret(&err), "error leaks the token: {err}");
        }
        Err(_) => panic!("ReadAt did not return after context cancellation"),
    }
    assert!(recv(&done_rx, 5), "handler did not stop after cancellation");
    let _ = f.close();
}

#[test]
fn close_semantics() {
    let fk = Fake::new(|s| {
        s.data = test_data(1000);
        s.etag = "\"x\"".into();
    });
    let srv = fk.server();
    let f = open(&bg(), &secret_url(srv.url()), None, &[with_window(64)]).expect("Open");
    f.close().expect("first Close");
    f.close().expect("second Close");
    let (n, err) = f.read_at(&mut [0u8; 1], 0);
    assert!(
        n == 0 && err.as_ref().is_some_and(|e| e.is(&ERR_CLOSED)),
        "ReadAt after Close = {n}, {err:?}; want 0, os.ErrClosed"
    );
    assert_eq!(f.size(), 1000, "Size after Close");
    assert!(!f.version().is_empty(), "Version after Close is empty");
}

#[test]
fn redirect_followed() {
    let data = test_data(1000);
    let fk = Fake::new(|s| {
        s.data = data.clone();
        s.etag = "\"rd\"".into();
    });
    let fk2 = fk.clone();
    let srv = TestServer::start(Arc::new(move |r: &Req| {
        if r.path.starts_with("/movie.mp4") {
            let mut resp = Resp::status(302);
            resp.header("Location", "/final?token=SECRET");
            return Some(resp);
        }
        fk2.serve(r)
    }));

    let f = must_open(&secret_url(&srv.url), None, &[with_window(64)]);
    let mut buf = vec![0u8; 64];
    let (n, err) = f.read_at(&mut buf, 0);
    assert!(
        err.is_none() && n == 64 && buf == data[..64],
        "ReadAt after redirect = {n}, {err:?}"
    );
    assert!(
        !f.version().contains("SECRET"),
        "Version leaks the token: {}",
        f.version()
    );
}

#[test]
fn redirect_forwards_the_validator() {
    let data = test_data(1000);
    let fk = Fake::new(|s| {
        s.data = data.clone();
        s.etag = "\"v1\"".into();
    });
    let redirecting = Arc::new(AtomicBool::new(false));
    let fk2 = fk.clone();
    let flag = redirecting.clone();
    let srv = TestServer::start(Arc::new(move |r: &Req| {
        if flag.load(Ordering::SeqCst) && r.path.starts_with("/movie.mp4") {
            let mut resp = Resp::status(302);
            resp.header("Location", "/final?token=SECRET");
            return Some(resp);
        }
        fk2.serve(r)
    }));

    // A window smaller than the read makes the second ReadAt issue a fresh
    // ranged GET, after Open has cached the ETag.
    let f = must_open(&secret_url(&srv.url), None, &[with_window(10)]);
    redirecting.store(true, Ordering::SeqCst);
    let mut buf = vec![0u8; 64];
    let (n, err) = f.read_at(&mut buf, 500);
    assert!(
        err.is_none() && n == 64 && buf == data[500..564],
        "ReadAt after redirect = {n}, {err:?}"
    );
    assert_eq!(
        fk.if_match_seen(),
        vec!["".to_string(), "\"v1\"".to_string()],
        "the redirected GET must carry Open's strong ETag as If-Match"
    );
    assert_eq!(
        fk.ranges_seen(),
        vec!["bytes=0-9".to_string(), "bytes=500-563".to_string()],
        "Range must be rebuilt for the redirected GET"
    );
}

fn assert_error_redacted(r: Result<()>, server_url: &str) {
    let err = r.expect_err("operation succeeded, want an error");
    for secret in ["SECRET", "token=", server_url] {
        assert!(
            !err.to_string().contains(secret),
            "error {err} leaks {secret:?}"
        );
    }
}

#[test]
fn redaction() {
    let data = test_data(4096);
    let open_err = |url: &str, ctx: &Context, client: Option<&HttpClient>| -> Result<()> {
        open(ctx, url, client, &[]).map(|_| ())
    };

    // 404
    {
        let fk = Fake::new(|s| {
            s.data = data.clone();
            s.status = 404;
        });
        let srv = fk.server();
        assert_error_redacted(open_err(&secret_url(srv.url()), &bg(), None), srv.url());
    }
    // 500
    {
        let fk = Fake::new(|s| {
            s.data = data.clone();
            s.status = 500;
        });
        let srv = fk.server();
        assert_error_redacted(open_err(&secret_url(srv.url()), &bg(), None), srv.url());
    }
    // range unsupported
    {
        let fk = Fake::new(|s| {
            s.data = data.clone();
            s.ignore_range = true;
        });
        let srv = fk.server();
        assert_error_redacted(open_err(&secret_url(srv.url()), &bg(), None), srv.url());
    }
    // connection refused
    {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = ln.local_addr().unwrap().to_string();
        drop(ln);
        let client = HttpClient::with_timeout(Duration::from_secs(1));
        assert_error_redacted(
            open_err(
                &format!("http://{addr}/movie.mp4?token=SECRET"),
                &bg(),
                Some(&client),
            ),
            &addr,
        );
    }
    // timeout
    {
        let (done_tx, done_rx) = sync_channel(1);
        let fk = Fake::new(|s| {
            s.data = data.clone();
            s.block = true;
            s.done = Some(done_tx);
        });
        let srv = fk.server();
        let client = HttpClient::with_timeout(Duration::from_millis(50));
        assert_error_redacted(
            open_err(&secret_url(srv.url()), &bg(), Some(&client)),
            srv.url(),
        );
        assert!(
            recv(&done_rx, 5),
            "handler did not stop after the client timed out"
        );
    }
    // cancel
    {
        let fk = Fake::new(|s| s.data = data.clone());
        let srv = fk.server();
        let (ctx, cancel) = bg().with_cancel();
        cancel.cancel();
        assert_error_redacted(open_err(&secret_url(srv.url()), &ctx, None), srv.url());
    }
    // 412
    {
        let fk = Fake::new(|s| {
            s.data = data.clone();
            s.etag = "\"r1\"".into();
        });
        let srv = fk.server();
        let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
        srv.set_etag("\"r2\"");
        let (_, err) = f.read_at(&mut [0u8; 100], 3000);
        assert_error_redacted(err.map_or(Ok(()), Err), srv.url());
    }
    // redirect to 404
    {
        let srv = TestServer::start(Arc::new(|r: &Req| {
            if r.path.starts_with("/movie.mp4") {
                let mut resp = Resp::status(302);
                resp.header("Location", "/missing?token=SECRET");
                return Some(resp);
            }
            let mut resp = Resp::status(404);
            resp.body = b"404 page not found\n".to_vec();
            Some(resp)
        }));
        assert_error_redacted(open_err(&secret_url(&srv.url), &bg(), None), &srv.url);
    }
    // userinfo
    {
        let fk = Fake::new(|s| {
            s.data = data.clone();
            s.status = 404;
        });
        let srv = fk.server();
        let raw =
            srv.url().replacen("http://", "http://user-u7:pass-p9@", 1) + "/movie.mp4?token=SECRET";
        let err = open_err(&raw, &bg(), None).expect_err("Open succeeded, want an error");
        for secret in ["SECRET", "token=", "user-u7", "pass-p9"] {
            assert!(
                !err.to_string().contains(secret),
                "error {err} leaks {secret:?}"
            );
        }
    }
}

/// The Go test's `urlSource`.
struct UrlSource {
    raw_url: String,
}

impl Source for UrlSource {
    fn open(&self, ctx: &Context, _id: &crate::source::Id) -> Result<Box<dyn File>> {
        open(ctx, &self.raw_url, None, &[])
    }
}

#[test]
fn works_with_source_and_counting_source() {
    let data = test_data(2000);
    let fk = Fake::new(|s| {
        s.data = data.clone();
        s.etag = "\"cs\"".into();
    });
    let srv = fk.server();

    let cs = CountingSource::new(Arc::new(UrlSource {
        raw_url: secret_url(srv.url()),
    }));
    let f = cs
        .open(&bg(), &"any-id".into())
        .expect("Open through CountingSource");

    assert!(
        stats_of(&*f).is_none(),
        "StatsOf succeeded on a wrapped file, want ok=false"
    );

    let mut buf = vec![0u8; 100];
    let (n, err) = f.read_at(&mut buf, 700);
    assert!(
        err.is_none() && n == 100 && buf == data[700..800],
        "ReadAt = {n}, {err:?}"
    );
    assert_eq!(cs.open_calls(), 1, "OpenCalls");
    assert_eq!(cs.read_at_calls(), 1, "ReadAtCalls");
    assert_eq!(cs.bytes_read(), 100, "BytesRead");
    let _ = f.close();
}

/// A File from another implementation.
struct NotOurFile(Box<dyn File>);

impl File for NotOurFile {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        self.0.read_at(buf, off)
    }
    fn close(&self) -> Result<()> {
        self.0.close()
    }
    fn size(&self) -> i64 {
        self.0.size()
    }
    fn mod_time(&self) -> Time {
        self.0.mod_time()
    }
    fn version(&self) -> String {
        self.0.version()
    }
}

#[test]
fn stats_of_non_package_file() {
    // Go also checks StatsOf(nil); a Rust reference is never nil.
    let fk = Fake::new(|s| s.data = test_data(10));
    let srv = fk.server();
    let f = NotOurFile(must_open(&secret_url(srv.url()), None, &[]));
    assert!(
        stats_of(&f).is_none(),
        "StatsOf(foreign file) ok = true, want false"
    );
}

#[test]
fn open_nil_client_uses_default() {
    let data = test_data(1000);
    let fk = Fake::new(|s| s.data = data.clone());
    let srv = fk.server();
    let f = must_open(&secret_url(srv.url()), None, &[with_window(64)]);
    let mut buf = vec![0u8; 10];
    let (_, err) = f.read_at(&mut buf, 0);
    assert!(err.is_none(), "ReadAt: {err:?}");
    assert_eq!(buf, data[..10], "wrong bytes");
}

#[test]
fn content_range_parsers() {
    assert_eq!(parse_content_range("bytes 0-63/1000"), (0, 63, 1000, true));
    assert!(!parse_content_range("bytes 0-63/*").3);
    assert!(!parse_content_range("bytes 5-3/10").3);
    assert!(!parse_content_range("items 0-1/2").3);
    assert!(!parse_content_range("bytes 0-1").3);
    assert!(!parse_content_range("bytes a-1/2").3);
    assert_eq!(parse_unsatisfied_range("bytes */0"), (0, true));
    assert_eq!(parse_unsatisfied_range("bytes */12"), (12, true));
    assert!(!parse_unsatisfied_range("bytes 0-1/2").1);
    assert!(!parse_unsatisfied_range("bytes */-1").1);
}
