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
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, IF_MATCH, RANGE, REFERER};

mod gourl;
mod proxy;
mod raw;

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
///
/// A zero-value `http.Client` has a nil `Transport`, so it uses
/// `http.DefaultTransport` and `http.ProxyFromEnvironment`; this client does
/// the same (see [`proxy`]).
#[derive(Clone)]
pub struct HttpClient {
    client: reqwest::Client,
    timeout: Option<Duration>,
    /// The TLS configuration for the raw direct transport. `None` in production
    /// means [`raw::native_client_config`] (the platform verifier); only test
    /// constructors set `Some`, so no test seam can make a shipped build trust
    /// a different store. reqwest keeps its own TLS setup for representable
    /// URLs.
    tls: Option<Arc<rustls::ClientConfig>>,
    /// A test-only `Transport.TLSHandshakeTimeout`. Production always uses
    /// [`raw`]'s 10 s constant; the child-runner tests shorten it so the
    /// transport bound (rather than the client deadline) can fire quickly.
    #[cfg(test)]
    tls_handshake_timeout: Option<Duration>,
}

/// One response from the redirect chain, plus the `http.Client.Timeout`
/// deadline that still applies while its body is read. Go's timeout starts
/// before the first `Do` and covers every redirect hop *and* the body of the
/// final response.
struct RemoteResponse {
    inner: Remote,
    deadline: Option<tokio::time::Instant>,
}

/// The transport that answered one hop. A representable URL goes through
/// `reqwest`; a hop whose Go target or Host the WHATWG parser would rewrite is
/// written on the wire by [`raw`] — over TCP, or over rustls for `https` —
/// either directly or through the plain HTTP proxy Go's own decision selected
/// (absolute-form for `http`, a real `CONNECT` tunnel for `https`). No hop ever
/// falls back to a direct connection when Go would have used a proxy.
enum Remote {
    Reqwest(reqwest::Response),
    Raw(raw::Response),
}

impl RemoteResponse {
    fn status(&self) -> u16 {
        match &self.inner {
            Remote::Reqwest(resp) => resp.status().as_u16(),
            Remote::Raw(resp) => resp.status(),
        }
    }

    fn header_bytes(&self, name: &str) -> Option<&[u8]> {
        match &self.inner {
            Remote::Reqwest(resp) => resp.headers().get(name).map(|v| v.as_bytes()),
            Remote::Raw(resp) => resp.header(name),
        }
    }

    fn header(&self, name: &str) -> String {
        self.header_bytes(name)
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .unwrap_or_default()
    }

    fn content_length(&self) -> Option<u64> {
        match &self.inner {
            Remote::Reqwest(resp) => resp.content_length(),
            Remote::Raw(resp) => resp.content_length(),
        }
    }

    async fn chunk(&mut self) -> std::result::Result<Option<Vec<u8>>, ()> {
        match &mut self.inner {
            Remote::Reqwest(resp) => resp
                .chunk()
                .await
                .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
                .map_err(|_| ()),
            Remote::Raw(resp) => resp.chunk().await.map_err(|_| ()),
        }
    }
}

/// `defaultCheckRedirect`: Go fails the chain once ten requests have already
/// been made. The tenth redirect response is therefore not followed.
const MAX_REDIRECTS: usize = 10;

/// `maxBodySlurpSize`: a small redirect body is read before the response is
/// closed so the transport can reuse the connection.
const MAX_REDIRECT_BODY_SLURP: usize = 2 << 10;

impl HttpClient {
    fn builder() -> reqwest::ClientBuilder {
        #[allow(unused_mut)]
        let mut builder = reqwest::Client::builder()
            // Redirects are followed by `HttpFile::send_chain`, not by reqwest.
            // reqwest computes transport-level proxy credentials (`proxy_auth`
            // for an http destination, the connector for `CONNECT`) when it
            // builds a request, and its redirect layer copies request headers
            // instead of rebuilding them. A fresh request per hop is what
            // makes `Proxy-Authorization` match Go's `connectMethod.proxyAuth`
            // on a cross-host hop; see `send_chain`.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("Go-http-client/1.1")
            // Go sends `Proxy-Authorization: Basic Og==` for an empty proxy
            // userinfo (`http://@proxy`, `http://:@proxy`), but the URL type
            // cannot carry empty credentials, so reqwest cannot derive it from
            // the proxy URL. It is attached here as a transport-level proxy
            // credential instead: this matcher only ever matches a request whose
            // hop goes to such a proxy, so the header is written on the request
            // to the proxy (the absolute-form forward request) or on the CONNECT
            // tunnel, and never on an origin request. It is registered first
            // because reqwest takes the first matching proxy.
            .proxy(
                reqwest::Proxy::custom(|url| {
                    proxy::config().resolve(url).empty_userinfo_transport_url()
                })
                .basic_auth("", ""),
            )
            // http.ProxyFromEnvironment, evaluated per request URL. The
            // environment is read on the first lookup, not here, like Go's
            // envProxyOnce.
            .proxy(reqwest::Proxy::custom(|url| {
                proxy::config().resolve(url).transport_url()
            }));
        // Test-only: report each connection this client makes, so a test can
        // attribute a double's counters to the client under test instead of to
        // whatever else on the machine reached the port.
        #[cfg(test)]
        {
            builder = builder.connector_layer(tracedial::DialTrace);
        }
        builder
    }

    pub fn new() -> HttpClient {
        HttpClient {
            client: Self::builder().build().expect("reqwest client"),
            timeout: None,
            tls: None,
            #[cfg(test)]
            tls_handshake_timeout: None,
        }
    }

    /// `&http.Client{Timeout: d}`.
    pub fn with_timeout(d: Duration) -> HttpClient {
        let mut c = HttpClient::new();
        c.timeout = Some(d);
        c
    }

    /// A client that accepts any server certificate. Test-only: the
    /// HTTPS-redirect parity test terminates TLS with a local self-signed
    /// origin, and the certificate is not what that test is about. This only
    /// relaxes the reqwest route; the raw transport keeps its own verified
    /// configuration and no production build can reach this constructor.
    #[cfg(test)]
    pub(crate) fn new_insecure_for_test() -> HttpClient {
        HttpClient {
            client: Self::builder()
                .danger_accept_invalid_certs(true)
                .build()
                .expect("reqwest client"),
            timeout: None,
            tls: None,
            #[cfg(test)]
            tls_handshake_timeout: None,
        }
    }

    /// A client whose TLS trust store is exactly `roots`, on **both** routes:
    /// the raw `https` transport and reqwest's. Test-only: the TLS parity
    /// origins are signed by a CA the test controls, and a shipped build always
    /// uses the platform verifier.
    ///
    /// `tls_certs_only` is deliberate: reqwest's default verifier with extra
    /// roots is still the platform verifier, whose subscriber-validity policy
    /// rejects the embedded 10-year test leaf on Apple. The raw route already
    /// builds a webpki store over these roots, so both routes apply the same
    /// test trust decision.
    #[cfg(test)]
    pub(crate) fn new_with_test_roots(
        roots: impl IntoIterator<Item = rustls::pki_types::CertificateDer<'static>>,
    ) -> HttpClient {
        let roots: Vec<_> = roots.into_iter().collect();
        let certs = roots
            .iter()
            .map(|der| reqwest::Certificate::from_der(der.as_ref()).expect("test root certificate"))
            .collect::<Vec<_>>();
        let mut builder = Self::builder();
        if !certs.is_empty() {
            builder = builder.tls_certs_only(certs);
        }
        HttpClient {
            client: builder.build().expect("reqwest client"),
            timeout: None,
            tls: Some(raw::client_config_with_roots(roots)),
            #[cfg(test)]
            tls_handshake_timeout: None,
        }
    }

    /// Apply an `http.Client.Timeout` to an already-built test client.
    #[cfg(test)]
    pub(crate) fn with_test_timeout(mut self, d: Duration) -> HttpClient {
        self.timeout = Some(d);
        self
    }

    /// Shorten the transport's `TLSHandshakeTimeout` for a test. Test-only:
    /// production keeps Go's 10 s constant.
    #[cfg(test)]
    pub(crate) fn with_test_tls_handshake_timeout(mut self, d: Duration) -> HttpClient {
        self.tls_handshake_timeout = Some(d);
        self
    }

    /// The raw transport's TLS configuration when a test injected one. `None`
    /// in a shipped build: the raw transport then builds the platform verifier
    /// itself, on the blocking pool, only for an `https` hop.
    fn tls_config(&self) -> Option<Arc<rustls::ClientConfig>> {
        self.tls.clone()
    }

    /// The test-only handshake bound; `None` (Go's 10 s) in a shipped build.
    fn tls_handshake_timeout(&self) -> Option<Duration> {
        #[cfg(test)]
        {
            self.tls_handshake_timeout
        }
        #[cfg(not(test))]
        {
            None
        }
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
    let mut cfg = Config {
        window: DEFAULT_WINDOW,
    };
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
        state: Mutex::new(State {
            buf: Vec::new(),
            buf_off: 0,
            closed: false,
        }),
    };

    let mut resp = f.request(0, cfg.window)?;
    let status = resp.status();

    match status {
        206 => {
            let (start, end, total, ok) = parse_content_range(&resp.header("Content-Range"));
            if !ok || start != 0 || total <= 0 || end < start || end >= total {
                return Err(errBadRange.clone());
            }
            let body = f.read_exact(&mut resp, end - start + 1)?;
            f.size = total;
            f.etag = resp.header("ETag");
            let lm = resp.header("Last-Modified");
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
            let (total, ok) = parse_unsatisfied_range(&resp.header("Content-Range"));
            if !ok || total != 0 {
                return Err(status_error(status));
            }
            f.etag = resp.header("ETag");
            let lm = resp.header("Last-Modified");
            f.mod_time = parse_mod_time(&lm);
            f.version = version_for(&f.etag, 0, &lm);
            Ok(Box::new(f))
        }
        _ => Err(status_error(status)),
    }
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
        let status = resp.status();
        match status {
            206 => {
                let (rstart, rend, total, ok) = parse_content_range(&resp.header("Content-Range"));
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

    /// request issues one ranged GET and follows up to ten redirects, one
    /// fresh request per hop so transport-level proxy credentials are
    /// recalculated. The optional ETag from Open is sent as If-Match so a
    /// replaced object fails instead of producing mixed bytes.
    fn request(&self, start: i64, length: i64) -> Result<RemoteResponse> {
        // `http.NewRequest` parses the URL with `net/url`, not WHATWG. A Go
        // parse failure is the port's "invalid remote URL" (the underlying
        // `*url.Error` would contain the URL, a bearer credential).
        let Ok(mut url) = gourl::parse(self.raw_url.as_bytes()) else {
            return Err(Error::new("vod: invalid remote URL"));
        };
        // `http.NewRequest` also drops a trailing empty port from the request
        // URL; `URL.Parse` for a redirect Location does not, so this is applied
        // to the initial URL only.
        url.remove_empty_port();
        // Go's Transport sets Proxy-Authorization on the connection to the
        // proxy (`pconn.mutateHeaderFunc` for a forward request, the CONNECT
        // request for a tunnel), never as a header of the request to the
        // origin. The client's transport matchers do the same, including the
        // empty-userinfo `Basic Og==` (see `HttpClient::builder`), so nothing is
        // added here. Rebuilding each redirect hop is what lets those matchers
        // run again for the new URL.
        let mut headers = HeaderMap::new();
        headers.insert(
            RANGE,
            HeaderValue::from_str(&format!("bytes={}-{}", start, start + length - 1))
                .expect("a range header is ASCII"),
        );
        // If-Match needs a strong validator (RFC 7232 s3.1); a weak ETag would 412
        // every read, so for those the Content-Range total check is the guard.
        if !self.etag.is_empty() && !self.etag.starts_with("W/") {
            if let Ok(value) = HeaderValue::from_str(&self.etag) {
                headers.insert(IF_MATCH, value);
            }
        }
        self.requests.fetch_add(1, Ordering::SeqCst);

        let deadline = self.client.timeout.map(|t| tokio::time::Instant::now() + t);
        let ctx = self.ctx.clone();
        let r = block_on(async move {
            let chain = self.send_chain(url, headers, deadline);
            // http.Client.Timeout starts before the first request and covers
            // every redirect hop and the body of the final response. The
            // deadline is returned with the response so `read_exact` uses the
            // same one.
            let work = async {
                match deadline {
                    Some(d) => match tokio::time::timeout_at(d, chain).await {
                        Ok(r) => r,
                        Err(_) => Err(request_timeout_error()),
                    },
                    None => chain.await,
                }
            };
            tokio::select! {
                r = work => Some(r),
                _ = ctx.done() => None,
            }
        });
        match r {
            Some(Ok(resp)) => Ok(resp),
            Some(Err(e)) => Err(e),
            None => Err(transport_ctx_error(&self.ctx)),
        }
    }

    /// `Client.do`'s redirect loop for a body-less GET. Go copies the
    /// *initial* request headers onto every hop (stripping sensitive ones once
    /// a hop leaves the initial domain), sets a Referer from the previous URL,
    /// resolves Location against the current URL, and calls the transport afresh:
    /// each `send` builds a new request, so the proxy credential is recomputed
    /// for that hop, exactly where Go's `connectMethod.proxyAuth` does.
    ///
    /// A hop whose Go URL the WHATWG parser can represent goes through
    /// `reqwest`. Otherwise [`raw`] writes the hop directly or through the
    /// proxy Go selected, terminating TLS for `https` origins and for
    /// `https://` proxies. A refusal (CGI) fails before connecting; nothing
    /// ever falls back to a direct connection.
    async fn send_chain(
        &self,
        mut url: gourl::GoUrl,
        initial_headers: HeaderMap,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<RemoteResponse> {
        let initial_url = url.clone();
        let mut sent = 0usize;
        let mut strip_sensitive = false;
        let mut referer: Option<HeaderValue> = None;
        // Go's refererForURL keeps an explicitly set Referer instead of
        // deriving one; the initial headers are copied onto every hop.
        let explicit_referer = initial_headers.contains_key(REFERER);
        loop {
            let remote = match gourl::request_url(&url) {
                Ok(request_url) => {
                    // Go's Transport calls Proxy after resolving the redirect
                    // target. A refusal must abort the hop rather than fall
                    // through to a direct connection; reqwest's proxy closure
                    // cannot report an error.
                    if !proxy::config().resolve(&request_url).usable_proxy() {
                        return Err(Error::new("vod: http request failed"));
                    }
                    let mut req = self.client.client.get(request_url);
                    for (name, value) in &initial_headers {
                        if strip_sensitive && is_sensitive_header(name.as_str()) {
                            continue;
                        }
                        req = req.header(name, value);
                    }
                    if let Some(r) = referer.as_ref() {
                        req = req.header(REFERER, r.clone());
                    }
                    Remote::Reqwest(req.send().await.map_err(|e| transport_error(&e))?)
                }
                Err(_) => {
                    // The URL crate would change the request target or the
                    // Host. Go's proxy decision is made from Go's own host and
                    // port bytes here, and the raw writer follows it: a Direct
                    // decision dials the origin, and a Proxy decision dials that
                    // proxy and speaks the protocol its URL selects — absolute
                    // form or a `CONNECT` tunnel over HTTP (plain or TLS), or
                    // SOCKS5 negotiation. A proxy Go could not dial is a
                    // pre-connection failure. An unrepresentable hop therefore
                    // never bypasses a proxy.
                    let route = raw_route(&url)?;
                    let mut raw_headers: Vec<(String, Vec<u8>)> = Vec::new();
                    for (name, value) in &initial_headers {
                        if strip_sensitive && is_sensitive_header(name.as_str()) {
                            continue;
                        }
                        raw_headers.push((name.as_str().to_string(), value.as_bytes().to_vec()));
                    }
                    if let Some(r) = referer.as_ref() {
                        raw_headers.push(("Referer".to_string(), r.as_bytes().to_vec()));
                    }
                    let head = match &route {
                        // An HTTP proxy (plain or TLS) is sent the absolute
                        // form for an `http` origin; an `https` origin gets this
                        // origin-form head inside its tunnel, and a SOCKS
                        // connection always carries the origin-form request.
                        raw::Route::Proxy(proxy) if !proxy.socks && url.scheme() == "http" => {
                            raw::forward_request_head(&url, &raw_headers, proxy)
                        }
                        _ => raw::request_head(&url, &raw_headers),
                    }
                    .map_err(raw_error)?;
                    // The test-injected TLS configuration applies to every TLS
                    // hop this request needs: an `https` origin, the origin's
                    // nested session behind a TLS proxy, and the TLS session to
                    // an `https` proxy itself. A shipped build has none here and
                    // the raw transport builds the platform verifier only when a
                    // hop is actually TLS; a plain `http` hop never touches it.
                    let tls = self.client.tls_config();
                    let resp = raw::send_routed(
                        &url,
                        &head,
                        &route,
                        deadline,
                        tls,
                        self.client.tls_handshake_timeout(),
                    )
                    .await
                    .map_err(raw_error)?;
                    Remote::Raw(resp)
                }
            };
            let mut resp = RemoteResponse {
                inner: remote,
                deadline,
            };
            sent += 1;

            let status = resp.status();
            if !matches!(status, 301 | 302 | 303 | 307 | 308) {
                return Ok(resp);
            }
            let location = match resp.header_bytes("location") {
                Some(value) => value.to_vec(),
                // A 3xx without Location is returned to the caller.
                None => return Ok(resp),
            };
            if location.is_empty() {
                return Ok(resp);
            }
            // Go's `req.URL.Parse(loc)`: `url.Parse` (bytes, net/url rules)
            // then `ResolveReference` against the current URL. Using the URL
            // crate's `join` here would treat `/\host/path` as a different
            // host, which Go does not.
            let next = match gourl::parse(&location)
                .and_then(|reference| gourl::resolve_reference(&url, &reference))
            {
                Ok(u) => u,
                Err(_) => {
                    drain_redirect_body(&mut resp).await;
                    return Err(Error::new("vod: http request failed"));
                }
            };

            let over_limit = sent >= MAX_REDIRECTS;
            // Go closes the previous response body before following the hop
            // (and before reporting the redirect-limit error); a small body is
            // slurped so the connection can be reused.
            drain_redirect_body(&mut resp).await;
            drop(resp);
            if over_limit {
                return Err(Error::new("vod: http request failed"));
            }

            // Go compares the raw initial Host with the hop's Host and keeps
            // sensitive headers for the same domain (including another port or
            // scheme, which `shouldCopyHeaderOnRedirect` ignores).
            if !strip_sensitive
                && host_changed(&initial_url, &next)
                && !should_copy_sensitive_headers(&initial_url, &next)
            {
                strip_sensitive = true;
            }
            if !explicit_referer {
                referer = referer_for_url(&url, &next);
            }
            url = next;
        }
    }

    /// readExact reads want bytes and never reports a silent short read.
    fn read_exact(&self, remote: &mut RemoteResponse, want: i64) -> Result<Vec<u8>> {
        // Go: `io.ReadAll(io.LimitReader(r, want+1))`. The addition is int64
        // arithmetic: for want == math.MaxInt64 it wraps to math.MinInt64, and
        // LimitReader with a negative N reads nothing and reports EOF. The body
        // is then shorter than want and readExact returns io.ErrUnexpectedEOF.
        // A checked add is therefore both the exact port and the memory guard:
        // no read is attempted, so a hostile Content-Range cannot make this
        // buffer an effectively unbounded stream.
        let Some(limit) = want.checked_add(1) else {
            return Err(ERR_UNEXPECTED_EOF.clone());
        };
        let ctx = self.ctx.clone();
        let deadline = remote.deadline;
        let (body, failure) = block_on(async {
            let mut body: Vec<u8> = Vec::new();
            while (body.len() as i64) < limit {
                let chunk = async {
                    match deadline {
                        Some(d) => match tokio::time::timeout_at(d, remote.chunk()).await {
                            Ok(c) => TimedChunk::Ready(c),
                            Err(_) => TimedChunk::TimedOut,
                        },
                        None => TimedChunk::Ready(remote.chunk().await),
                    }
                };
                let outcome = tokio::select! {
                    c = chunk => c,
                    _ = ctx.done() => return (body, ReadFailure::Context),
                };
                match outcome {
                    TimedChunk::TimedOut => return (body, ReadFailure::Timeout),
                    TimedChunk::Ready(Ok(Some(c))) => {
                        let left = usize::try_from(limit - body.len() as i64).unwrap_or(c.len());
                        let take = c.len().min(left);
                        body.extend_from_slice(&c[..take]);
                    }
                    TimedChunk::Ready(Ok(None)) => break,
                    TimedChunk::Ready(Err(_)) => return (body, ReadFailure::Unexpected),
                }
            }
            (body, ReadFailure::None)
        });
        self.bytes.fetch_add(body.len() as i64, Ordering::SeqCst);
        match failure {
            ReadFailure::None => {}
            ReadFailure::Context => return Err(ctx_error(&self.ctx)),
            // The http.Client timeout ends the *request's* context, not the
            // file's: Go's readExact sees a body read error while
            // `f.ctx.Err()` is nil, so it reports io.ErrUnexpectedEOF. Only a
            // done file Context is the context error (checked first, because
            // both readiness branches can be ready when the file Context ends
            // at the same moment).
            ReadFailure::Timeout => {
                if self.ctx.err().is_some() {
                    return Err(ctx_error(&self.ctx));
                }
                return Err(ERR_UNEXPECTED_EOF.clone());
            }
            ReadFailure::Unexpected => {
                if self.ctx.err().is_some() {
                    return Err(ctx_error(&self.ctx));
                }
                return Err(ERR_UNEXPECTED_EOF.clone());
            }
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

enum TimedChunk<T> {
    Ready(T),
    TimedOut,
}

enum ReadFailure {
    None,
    Context,
    Timeout,
    Unexpected,
}

/// Go's `copyHeaders`: the initial request's sensitive headers are dropped once
/// a hop leaves the initial domain. Body headers are irrelevant here (the file
/// source only sends a ranged GET).
fn is_sensitive_header(name: &str) -> bool {
    matches!(
        name,
        "authorization"
            | "www-authenticate"
            | "cookie"
            | "cookie2"
            | "proxy-authorization"
            | "proxy-authenticate"
    )
}

/// Go's `reqs[0].URL.Host != req.URL.Host` test, over the raw parsed Host
/// (case, explicit port and brackets included, exactly as Go compares them).
fn host_changed(initial: &gourl::GoUrl, next: &gourl::GoUrl) -> bool {
    initial.host_bytes() != next.host_bytes()
}

/// `shouldCopyHeaderOnRedirect`: sensitive headers may go from `foo.com` to
/// `sub.foo.com` (and between ports or schemes of one host), but not to another
/// domain.
fn should_copy_sensitive_headers(initial: &gourl::GoUrl, next: &gourl::GoUrl) -> bool {
    let host = |u: &gourl::GoUrl| {
        let raw = String::from_utf8_lossy(u.hostname()).into_owned();
        proxy::idna_ascii(&raw).unwrap_or(raw)
    };
    is_domain_or_subdomain(&host(next), &host(initial))
}

/// Go's `isDomainOrSubdomain` on canonical hosts.
fn is_domain_or_subdomain(sub: &str, parent: &str) -> bool {
    if sub == parent {
        return true;
    }
    if sub.contains(':') || sub.contains('%') {
        return false;
    }
    if !sub.ends_with(parent) || sub.len() <= parent.len() {
        return false;
    }
    sub.as_bytes()[sub.len() - parent.len() - 1] == b'.'
}

/// Go's `refererForURL`: no referer on an https->http hop, otherwise
/// `URL.String()` of the previous request URL without its userinfo. A pathless
/// URL therefore keeps no trailing slash (`http://host`, not `http://host/`).
fn referer_for_url(last: &gourl::GoUrl, next: &gourl::GoUrl) -> Option<HeaderValue> {
    if last.scheme() == "https" && next.scheme() == "http" {
        return None;
    }
    HeaderValue::from_bytes(&last.without_user().to_bytes()).ok()
}

/// Go slurps at most 2 KiB of a redirect body when its length is unknown or
/// small, so the connection can be reused, then closes it.
async fn drain_redirect_body(resp: &mut RemoteResponse) {
    let slurp = !matches!(
        resp.content_length(),
        Some(n) if n > MAX_REDIRECT_BODY_SLURP as u64
    );
    if !slurp {
        return;
    }
    let mut left = MAX_REDIRECT_BODY_SLURP;
    while left > 0 {
        match resp.chunk().await {
            Ok(Some(c)) => {
                if c.len() >= left {
                    return;
                }
                left -= c.len();
            }
            _ => return,
        }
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

/// `http.Client.Timeout` expired. Go's transport error is a timeout; the
/// text is redacted the same way as any other transport failure.
fn request_timeout_error() -> Error {
    Error::wrap(
        format!("vod: http request timed out: {}", *DEADLINE_EXCEEDED),
        &DEADLINE_EXCEEDED,
    )
}

/// The raw HTTP/1.1 transport's failures, mapped onto the same redacted texts
/// as reqwest's: a dial, TLS or socket error is a connection error; a request
/// deadline, Go's transport-level TLS handshake timeout, and the `CONNECT`
/// exchange's own one-minute bound are the timeout; everything else (malformed
/// response, invalid Host, punycode failure) is the plain transport error. No
/// text from the wire, the resolver or a certificate is included.
fn raw_error(failure: raw::Failure) -> Error {
    match failure {
        // Go's `Transport.TLSHandshakeTimeout` is a `net.Error` with
        // `Timeout() == true`, and the `CONNECT` bound ends as
        // `context.DeadlineExceeded`; `transportError` maps both onto the
        // deadline sentinel just like `http.Client.Timeout`, so neither
        // reaches the plain transport failure.
        raw::Failure::Timeout => request_timeout_error(),
        // Resolution, connect and socket read/write failures are `*net.OpError`.
        raw::Failure::Connection => Error::new("vod: http request failed: connection error"),
        // Certificate, hostname, alert and framing failures are not; Go
        // reports the plain transport error.
        raw::Failure::Other => Error::new("vod: http request failed"),
    }
}

/// The raw route for a hop whose URL the WHATWG parser cannot represent.
///
/// Go's proxy decision is taken from Go's own host and port bytes, and the
/// route follows the proxy URL's scheme exactly as `net/http` does:
///
/// - `socks5`/`socks5h`: dial the proxy, run Go's SOCKS5 negotiation (remote
///   DNS, the URL userinfo in the handshake), then the request itself over that
///   connection.
/// - `https`: dial the proxy in plain TCP and terminate TLS to it, verified
///   against the proxy's own `canonicalAddr` name, then speak the HTTP proxy
///   protocol (absolute form or `CONNECT`) over that session.
/// - Anything else: a plain HTTP proxy in absolute form (`http` origin) or a
///   `CONNECT` tunnel (`https` origin).
///
/// Every route carries only that proxy hop's credential: the HTTP
/// `Proxy-Authorization` header for an HTTP proxy (never on the origin
/// request), or the SOCKS username/password inside the handshake. A decision
/// whose proxy Go could not dial (no host, no port and no default, a port out
/// of range) is a connection error, and nothing here ever turns a proxied hop
/// into a direct one.
fn raw_route(url: &gourl::GoUrl) -> Result<raw::Route> {
    match proxy::config().resolve_go(url.scheme(), url.hostname(), url.port_bytes()) {
        proxy::ProxyChoice::Direct => Ok(raw::Route::Direct),
        proxy::ProxyChoice::Refuse => Err(Error::new("vod: http request failed")),
        proxy::ProxyChoice::Proxy(proxy) => {
            let Some((host, port)) = proxy.dial_target() else {
                // Go's proxy dial would fail here (no hostname, or no port and
                // no default for the scheme), and that failure is a
                // `*net.OpError`.
                return Err(Error::new("vod: http request failed: connection error"));
            };
            let Ok(port) = port.parse::<u16>() else {
                // Out of range: `net.Dial` rejects the port, so the same class.
                return Err(Error::new("vod: http request failed: connection error"));
            };
            let route = if matches!(proxy.scheme(), "socks5" | "socks5h") {
                raw::Route::Proxy(raw::ProxyAddr::socks5(
                    host,
                    port,
                    proxy
                        .socks_credentials()
                        .map(|(username, password)| raw::SocksAuth { username, password }),
                ))
            } else if proxy.scheme() == "https" {
                raw::Route::Proxy(raw::ProxyAddr::https(
                    host,
                    port,
                    proxy.proxy_authorization(),
                ))
            } else {
                raw::Route::Proxy(raw::ProxyAddr::http(
                    host,
                    port,
                    proxy.proxy_authorization(),
                ))
            };
            Ok(route)
        }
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
        404 => Error::wrap(
            format!("{}: remote status {}", *ERR_NOT_FOUND, code),
            &ERR_NOT_FOUND,
        ),
        412 => Error::wrap(
            format!("{}: remote status {}", *ERR_CHANGED, code),
            &ERR_CHANGED,
        ),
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
    let (Some(start), Some(end), Some(total)) = (
        parse_int(start_part),
        parse_int(end_part),
        parse_int(total_part),
    ) else {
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

#[cfg(test)]
mod testpeers;

#[cfg(test)]
mod tracedial;
