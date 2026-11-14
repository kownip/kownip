//! Package httpfile implements source.File over an http(s) URL with ranged
//! GETs, for WebDAV and presigned object-store links.
//!
//! The URL is a bearer credential: it never appears in a returned error, a log
//! line or a Version value.
//!
//! `read_at` is blocking, as the File trait is. It drives an async client on a
//! private runtime and races every request against the file's Context, so a
//! cancelled Context releases a blocked read. Call it from a plain or
//! `spawn_blocking` thread, never from inside an async task.

use std::any::Any;
use std::future::Future;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use super::{File, ERR_CHANGED, ERR_NOT_FOUND};
use crate::context::Context;
use crate::error::{
    Error, Result, CONTEXT_CANCELED, DEADLINE_EXCEEDED, EOF, ERR_CLOSED, ERR_UNEXPECTED_EOF,
};
use crate::gotime::{parse_http_time, Time};

/// defaultWindow is the read-ahead size used when no WithWindow option is given.
const DEFAULT_WINDOW: i64 = 256 << 10;

sentinel!(
    /// ErrRangeUnsupported is returned when the server answers a ranged GET
    /// with 200 instead of a partial response.
    pub ERR_RANGE_UNSUPPORTED, "vod: server does not support range requests"
);

sentinel!(errBadResponse, "vod: invalid remote response");
sentinel!(errBadRange, "vod: invalid content range");

/// ErrChanged is returned when the remote object was replaced while it was
/// being read: an ETag no longer matches, or the size changed. It is the same
/// value as source::ERR_CHANGED so the engine can classify it without
/// importing this module.
pub fn err_changed() -> &'static Error {
    &ERR_CHANGED
}

/// Option configures Open.
#[derive(Clone, Copy, Debug)]
pub enum OpenOption {
    Window(i64),
}

/// WithWindow sets the read-ahead window in bytes. The default is 256 KiB;
/// non-positive values leave the default unchanged.
pub fn with_window(n: i64) -> OpenOption {
    OpenOption::Window(n)
}

struct Config {
    window: i64,
}

/// Stats counts the HTTP requests and response-body bytes used by a File.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub requests: i64,
    pub bytes: i64,
}

/// StatsOf returns the counters of a File returned by Open. None for a File
/// from another implementation.
pub fn stats_of(f: &dyn File) -> Option<Stats> {
    let hf = f.as_any()?.downcast_ref::<HttpFile>()?;
    Some(Stats {
        requests: hf.requests.load(Ordering::SeqCst),
        bytes: hf.bytes.load(Ordering::SeqCst),
    })
}

/// The `*http.Client` of the Go API: a connection pool plus the whole-request
/// timeout (`http.Client.Timeout`). Redirects are followed (at most 10), as
/// Go's default client does.
#[derive(Clone)]
pub struct HttpClient {
    client: reqwest::Client,
    timeout: Option<Duration>,
}

impl HttpClient {
    pub fn new() -> HttpClient {
        HttpClient {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::limited(10))
                .user_agent("Go-http-client/1.1")
                .build()
                .expect("reqwest client"),
            timeout: None,
        }
    }

    /// `&http.Client{Timeout: d}`.
    pub fn with_timeout(d: Duration) -> HttpClient {
        let mut c = HttpClient::new();
        c.timeout = Some(d);
        c
    }
}

impl Default for HttpClient {
    fn default() -> HttpClient {
        HttpClient::new()
    }
}

static DEFAULT_CLIENT: LazyLock<HttpClient> = LazyLock::new(HttpClient::new);

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("vod-httpfile")
        .enable_all()
        .build()
        .expect("httpfile runtime")
});

/// Open returns a File for rawURL. It issues one ranged GET for the first
/// window; the response headers supply Size, ModTime and Version.
pub fn open(
    ctx: &Context,
    raw_url: &str,
    c: Option<&HttpClient>,
    opts: &[OpenOption],
) -> Result<Box<dyn File>> {
    let mut cfg = Config { window: DEFAULT_WINDOW };
    for opt in opts {
        match *opt {
            OpenOption::Window(n) if n > 0 => cfg.window = n,
            OpenOption::Window(_) => {}
        }
    }
    let client = c.unwrap_or(&DEFAULT_CLIENT).clone();
    let mut f = HttpFile {
        ctx: ctx.clone(),
        client,
        raw_url: raw_url.to_string(),
        window: cfg.window,
        requests: AtomicI64::new(0),
        bytes: AtomicI64::new(0),
        size: 0,
        mod_time: Time::default(),
        etag: String::new(),
        version: String::new(),
        state: Mutex::new(State { buf: Vec::new(), buf_off: 0, closed: false }),
    };

    let mut resp = f.request(0, cfg.window)?;
    let status = resp.status().as_u16();
    let hdr = |resp: &reqwest::Response, name: &str| header(resp, name);

    match status {
        206 => {
            let (start, end, total, ok) = parse_content_range(&hdr(&resp, "Content-Range"));
            if !ok || start != 0 || total <= 0 || end < start || end >= total {
                return Err(errBadRange.clone());
            }
            let body = f.read_exact(&mut resp, end - start + 1)?;
            f.size = total;
            f.etag = hdr(&resp, "ETag");
            let lm = hdr(&resp, "Last-Modified");
            f.mod_time = parse_mod_time(&lm);
            f.version = version_for(&f.etag, total, &lm);
            let mut st = f.state.lock().unwrap();
            st.buf = body;
            st.buf_off = 0;
            drop(st);
            Ok(Box::new(f))
        }
        // The server ignored Range. Do not drain the body: close it now.
        200 => Err(ERR_RANGE_UNSUPPORTED.clone()),
        // A 416 for bytes=0-... with a zero total is an empty object.
        416 => {
            let (total, ok) = parse_unsatisfied_range(&hdr(&resp, "Content-Range"));
            if !ok || total != 0 {
                return Err(status_error(status));
            }
            f.etag = hdr(&resp, "ETag");
            let lm = hdr(&resp, "Last-Modified");
            f.mod_time = parse_mod_time(&lm);
            f.version = version_for(&f.etag, 0, &lm);
            Ok(Box::new(f))
        }
        _ => Err(status_error(status)),
    }
}

fn header(resp: &reqwest::Response, name: &str) -> String {
    resp.headers()
        .get(name)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .unwrap_or_default()
}

/// file is one opened remote object. size, mod_time, etag and version are set
/// once by open; the read-ahead window is guarded by `state`.
pub struct HttpFile {
    ctx: Context,
    client: HttpClient,
    raw_url: String,
    window: i64,

    requests: AtomicI64,
    bytes: AtomicI64,

    size: i64,
    mod_time: Time,
    etag: String,
    version: String,
    state: Mutex<State>,
}

struct State {
    buf: Vec<u8>,
    buf_off: i64,
    closed: bool,
}

impl File for HttpFile {
    fn size(&self) -> i64 {
        self.size
    }

    fn mod_time(&self) -> Time {
        self.mod_time
    }

    fn version(&self) -> String {
        self.version.clone()
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }

    fn close(&self) -> Result<()> {
        let mut st = self.state.lock().unwrap();
        if st.closed {
            return Ok(());
        }
        st.closed = true;
        st.buf = Vec::new();
        Ok(())
    }

    fn read_at(&self, p: &mut [u8], off: i64) -> (usize, Option<Error>) {
        match self.read_at_inner(p, off) {
            Ok((n, at_eof)) => read_result(n, at_eof),
            Err(e) => (0, Some(e)),
        }
    }
}

fn read_result(n: usize, at_eof: bool) -> (usize, Option<Error>) {
    if at_eof {
        (n, Some(EOF.clone()))
    } else {
        (n, None)
    }
}

impl HttpFile {
    fn read_at_inner(&self, p: &mut [u8], off: i64) -> Result<(usize, bool)> {
        if off < 0 {
            return Err(Error::new("vod: negative read offset"));
        }

        let (closed, size) = {
            let st = self.state.lock().unwrap();
            (st.closed, self.size)
        };
        if closed {
            return Err(err_closed());
        }
        if off >= size {
            return Err(EOF.clone());
        }

        let mut n = p.len();
        if n as i64 > size - off {
            n = (size - off) as usize;
        }
        if n == 0 {
            return Ok((0, false));
        }
        let at_eof = off + n as i64 == size;

        // Serve from the cached window when it contains the whole read.
        {
            let st = self.state.lock().unwrap();
            if st.closed {
                return Err(err_closed());
            }
            if !st.buf.is_empty()
                && off >= st.buf_off
                && off + n as i64 <= st.buf_off + st.buf.len() as i64
            {
                let s = (off - st.buf_off) as usize;
                p[..n].copy_from_slice(&st.buf[s..s + n]);
                return Ok((n, at_eof));
            }
        }

        if self.ctx.err().is_some() {
            return Err(ctx_error(&self.ctx));
        }

        if n as i64 > self.window {
            // A read larger than the window is fetched exactly and does not
            // replace the read-ahead buffer.
            let data = self.fetch(off, n as i64)?;
            if data.len() < n {
                return Err(ERR_UNEXPECTED_EOF.clone());
            }
            p[..n].copy_from_slice(&data[..n]);
            return Ok((n, at_eof));
        }

        let mut length = self.window;
        if length > size - off {
            length = size - off;
        }
        let data = self.fetch(off, length)?;
        if data.len() < n {
            return Err(ERR_UNEXPECTED_EOF.clone());
        }
        {
            let mut st = self.state.lock().unwrap();
            if st.closed {
                return Err(err_closed());
            }
            p[..n].copy_from_slice(&data[..n]);
            st.buf = data;
            st.buf_off = off;
        }
        Ok((n, at_eof))
    }

    fn fetch(&self, start: i64, length: i64) -> Result<Vec<u8>> {
        let mut resp = self.request(start, length)?;
        let status = resp.status().as_u16();
        match status {
            206 => {
                let (rstart, rend, total, ok) = parse_content_range(&header(&resp, "Content-Range"));
                if !ok {
                    return Err(errBadRange.clone());
                }
                let mut want_end = start + length - 1;
                if want_end >= self.size {
                    want_end = self.size - 1;
                }
                if rstart != start || rend < want_end {
                    return Err(errBadRange.clone());
                }
                if total != self.size {
                    return Err(Error::wrap(
                        format!("{}: remote size is now {}", *ERR_CHANGED, total),
                        &ERR_CHANGED,
                    ));
                }
                if rend >= total {
                    return Err(errBadRange.clone());
                }
                self.read_exact(&mut resp, rend - rstart + 1)
            }
            200 => Err(ERR_RANGE_UNSUPPORTED.clone()),
            412 => Err(Error::wrap(
                format!("{}: remote status {}", *ERR_CHANGED, status),
                &ERR_CHANGED,
            )),
            _ => Err(status_error(status)),
        }
    }

    /// request issues one ranged GET. The optional ETag from Open is sent as
    /// If-Match so a replaced object fails instead of producing mixed bytes.
    fn request(&self, start: i64, length: i64) -> Result<reqwest::Response> {
        let Ok(url) = reqwest::Url::parse(&self.raw_url) else {
            // The error from a malformed URL contains the URL: drop it.
            return Err(Error::new("vod: invalid remote URL"));
        };
        let mut req = self
            .client
            .client
            .get(url)
            .header("Range", format!("bytes={}-{}", start, start + length - 1));
        // If-Match needs a strong validator (RFC 7232 s3.1); a weak ETag would 412
        // every read, so for those the Content-Range total check is the guard.
        if !self.etag.is_empty() && !self.etag.starts_with("W/") {
            req = req.header("If-Match", self.etag.as_str());
        }
        if let Some(t) = self.client.timeout {
            req = req.timeout(t);
        }
        self.requests.fetch_add(1, Ordering::SeqCst);
        let ctx = self.ctx.clone();
        let r = block_on(async move {
            tokio::select! {
                r = req.send() => Some(r),
                _ = ctx.done() => None,
            }
        });
        match r {
            Some(Ok(resp)) => Ok(resp),
            Some(Err(e)) => Err(transport_error(&e)),
            None => Err(transport_ctx_error(&self.ctx)),
        }
    }

    /// readExact reads want bytes and never reports a silent short read.
    fn read_exact(&self, resp: &mut reqwest::Response, want: i64) -> Result<Vec<u8>> {
        // io.ReadAll(io.LimitReader(r, want+1))
        let limit = (want + 1) as usize;
        let ctx = self.ctx.clone();
        let (body, failed) = block_on(async {
            let mut body: Vec<u8> = Vec::new();
            while body.len() < limit {
                let chunk = tokio::select! {
                    c = resp.chunk() => c,
                    _ = ctx.done() => return (body, true),
                };
                match chunk {
                    Ok(Some(c)) => {
                        let take = c.len().min(limit - body.len());
                        body.extend_from_slice(&c[..take]);
                    }
                    Ok(None) => break,
                    Err(_) => return (body, true),
                }
            }
            (body, false)
        });
        self.bytes.fetch_add(body.len() as i64, Ordering::SeqCst);
        if failed {
            if self.ctx.err().is_some() {
                return Err(ctx_error(&self.ctx));
            }
            return Err(ERR_UNEXPECTED_EOF.clone());
        }
        if (body.len() as i64) < want {
            return Err(ERR_UNEXPECTED_EOF.clone());
        }
        if body.len() as i64 > want {
            return Err(Error::wrap(
                format!("{}: body longer than its Content-Range", *errBadResponse),
                &errBadResponse,
            ));
        }
        Ok(body)
    }
}

fn block_on<F: Future>(f: F) -> F::Output {
    RUNTIME.block_on(f)
}

fn err_closed() -> Error {
    Error::wrap(format!("vod: file is closed: {}", *ERR_CLOSED), &ERR_CLOSED)
}

fn ctx_error(ctx: &Context) -> Error {
    let cause = ctx.err().expect("ctx_error on a live context");
    Error::wrap(format!("vod: http request: {cause}"), &cause)
}

/// The transport error for a request whose Context ended first.
fn transport_ctx_error(ctx: &Context) -> Error {
    let cause = ctx.err().expect("context done");
    if cause.is(&CONTEXT_CANCELED) {
        Error::wrap(
            format!("vod: http request canceled: {}", *CONTEXT_CANCELED),
            &CONTEXT_CANCELED,
        )
    } else {
        Error::wrap(
            format!("vod: http request timed out: {}", *DEADLINE_EXCEEDED),
            &DEADLINE_EXCEEDED,
        )
    }
}

/// transportError deliberately drops the text of the client error (and of the
/// cause) because it can contain the URL, including its query string and
/// userinfo.
fn transport_error(err: &reqwest::Error) -> Error {
    if err.is_timeout() {
        return Error::wrap(
            format!("vod: http request timed out: {}", *DEADLINE_EXCEEDED),
            &DEADLINE_EXCEEDED,
        );
    }
    let mut src: Option<&(dyn std::error::Error + 'static)> = Some(err);
    let mut conn = err.is_connect();
    while let Some(e) = src {
        if e.downcast_ref::<std::io::Error>().is_some() {
            conn = true;
        }
        src = e.source();
    }
    if conn {
        return Error::new("vod: http request failed: connection error");
    }
    Error::new("vod: http request failed")
}

/// statusError describes a non-206 response without exposing the request URL.
fn status_error(code: u16) -> Error {
    match code {
        404 => Error::wrap(format!("{}: remote status {}", *ERR_NOT_FOUND, code), &ERR_NOT_FOUND),
        412 => Error::wrap(format!("{}: remote status {}", *ERR_CHANGED, code), &ERR_CHANGED),
        _ => Error::new(format!("vod: remote returned status {code}")),
    }
}

fn parse_mod_time(last_modified: &str) -> Time {
    if last_modified.is_empty() {
        return Time::default();
    }
    parse_http_time(last_modified).unwrap_or_default()
}

/// versionFor builds the weak content identity. Without an ETag it is only as
/// strong as the size and Last-Modified pair.
fn version_for(etag: &str, size: i64, last_modified: &str) -> String {
    if !etag.is_empty() {
        return format!("etag:{etag}");
    }
    if !last_modified.is_empty() {
        return format!("lm:{size}-{last_modified}");
    }
    format!("size:{size}")
}

/// `strconv.ParseInt(s, 10, 64)`: optional sign, digits only, no whitespace.
fn parse_int(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// parseContentRange parses "bytes START-END/TOTAL".
fn parse_content_range(s: &str) -> (i64, i64, i64, bool) {
    const FAIL: (i64, i64, i64, bool) = (0, 0, 0, false);
    let Some(rest) = s.strip_prefix("bytes ") else {
        return FAIL;
    };
    let Some((range_part, total_part)) = rest.split_once('/') else {
        return FAIL;
    };
    if total_part == "*" {
        return FAIL;
    }
    let Some((start_part, end_part)) = range_part.split_once('-') else {
        return FAIL;
    };
    let (Some(start), Some(end), Some(total)) =
        (parse_int(start_part), parse_int(end_part), parse_int(total_part))
    else {
        return FAIL;
    };
    if start < 0 || end < start || total < 0 {
        return FAIL;
    }
    (start, end, total, true)
}

/// parseUnsatisfiedRange parses the Content-Range of a 416: "bytes */TOTAL".
fn parse_unsatisfied_range(s: &str) -> (i64, bool) {
    let Some(rest) = s.strip_prefix("bytes ") else {
        return (0, false);
    };
    let Some(t) = rest.strip_prefix("*/") else {
        return (0, false);
    };
    match parse_int(t) {
        Some(total) if total >= 0 => (total, true),
        _ => (0, false),
    }
}

#[cfg(test)]
mod httpfile_tests;
