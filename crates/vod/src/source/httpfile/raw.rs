//! Go's HTTP/1.1 wire for the direct requests the URL crate cannot represent.
//!
//! `reqwest` stays the transport for every request whose WHATWG parser keeps
//! Go's scheme, dialled host, port and request target (`gourl::request_url`).
//! This module is the fallback for the rest: literal or percent-encoded dot
//! segments, a raw query byte such as a space, and host spellings the URL crate
//! rewrites (numeric shorthands, uppercase names, an explicit default port).
//! It writes Go's `Request.write` bytes, dials Go's `canonicalAddr` host
//! (IDNA-mapped) through the platform resolver in resolver order under Go's
//! shared dial deadline, and frames the response with
//! `net/http/transfer.go`'s rules.
//!
//! The route is chosen by Go's own proxy decision, never by convenience:
//! [`Route::Direct`] dials the origin, and [`Route::Proxy`] dials the proxy Go
//! would have dialled and speaks the protocol that proxy URL selects —
//!
//! - `http://`: absolute-form requests for an `http` origin and a real
//!   `CONNECT` tunnel for an `https` one, with the proxy's Basic credential on
//!   that hop only;
//! - `https://`: the same HTTP proxy protocol, but TLS to the proxy first,
//!   verified against the proxy's own `canonicalAddr` name;
//! - `socks5`/`socks5h`: RFC 1928/1929 negotiation with Go's remote-DNS and
//!   credential rules, then the request itself over that connection.
//!
//! This module never turns a proxied request into a direct one. `https://`
//! origins are terminated here with rustls, verified by the same platform
//! verifier reqwest's rustls route uses (so the host's trust policy applies,
//! not a second webpki-only one), against the IDNA-mapped origin host
//! (`canonicalAddr`) — the proxy sees a `CONNECT` authority, never the origin
//! certificate — with Go's separate 10 s TLS handshake timeout bounded by the
//! request deadline. Behind a TLS proxy the origin's TLS session is nested
//! inside the proxy's, and its identity is verified independently. A raw
//! request opens its own connection: there is no idle pool, so a fallback
//! request pays one handshake, and a proxied one pays a proxy dial plus the
//! tunnel. `docs/rust-port-notes.md` records the exact supported routes and the
//! residual differences (h2, pooling, ALPN, a zoned or numeric-shorthand
//! identity).

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use rustls_platform_verifier::BuilderVerifierExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::ClientConfig;
#[cfg(test)]
use tokio_rustls::rustls::RootCertStore;
use tokio_rustls::TlsConnector;

use super::gourl::GoUrl;
use super::proxy::idna_ascii;

/// Go's `DefaultTransport.DialContext` timeout. `http.Client.Timeout`, when
/// set, is a request deadline that covers this dial and can fire sooner.
const DIAL_TIMEOUT: Duration = Duration::from_secs(30);

/// Go's `DefaultTransport.TLSHandshakeTimeout`: a TLS handshake gets its own
/// 10 s, separate from the 30 s dial. An earlier `http.Client.Timeout` cancels
/// the request (and so the handshake) first. A handshake that hits this timeout
/// is Go's `net/http: TLS handshake timeout`, not a context deadline.
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Go's `maxHeaderResponseSize`: `Transport.MaxResponseHeaderBytes` defaults to
/// 10 MiB.
const MAX_HEAD_BYTES: usize = 10 << 20;

/// The most headers a single response head may carry. `httparse` needs a fixed
/// slice; Go's `textproto` has no count limit. A server over this fails closed
/// (plain transport error) instead of being parsed with a truncated header set.
const MAX_HEADERS: usize = 256;

/// Go's `maxLineLength` for a chunk-size line and the trailer block bound.
const MAX_CHUNK_LINE: usize = 4096;
const MAX_TRAILER_BYTES: usize = 4096;

/// How a raw request failed, mapped by the caller onto Go's redacted transport
/// error texts. No value carries a host, a target or any other part of the
/// bearer URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// A request or dial deadline expired (`http.Client.Timeout`, the transport
    /// dial timeout, or a resolver/connect attempt inside it).
    Timeout,
    /// Go's `*net.OpError` cases: resolution, connect, read and write errors,
    /// and a socket error inside a TLS handshake.
    Connection,
    /// Everything else: a malformed response, an invalid Host or TLS name, a
    /// failed punycode mapping, a missing URL host, and a TLS handshake that
    /// failed on a certificate, hostname or alert (Go returns those outside
    /// `*net.OpError`, as a plain transport failure).
    Other,
}

/// The head bytes Go's `Request.write` would put on the wire for a direct GET.
///
/// `extra` holds the request headers in any order; they are written in Go's
/// sorted order. `Authorization` is derived from the URL's userinfo unless an
/// explicit one is present, as `http.Client.send` does. No proxy credential is
/// ever part of this head: a direct hop does not have one, and inside a
/// `CONNECT` tunnel the origin request carries none either.
pub(super) fn request_head(url: &GoUrl, extra: &[(String, Vec<u8>)]) -> Result<Vec<u8>, Failure> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Failure::Other);
    }
    let host = wire_host(url)?;
    let target = url.request_target();
    // `stringContainsCTLByte(ruri)`: unreachable after `url.Parse`, which
    // rejects control bytes, but keep Go's check as the last line of defence.
    if target.iter().any(|&b| b < 0x20 || b == 0x7f) {
        return Err(Failure::Other);
    }
    Ok(assemble(
        b"GET",
        &target,
        &host,
        &header_set(url, extra, None),
    ))
}

/// The head a plain-HTTP forward proxy receives: Go's `Request.write` with
/// `usingProxy = true`. The request target is absolute-form
/// (`scheme://host:port/path?query`, spelled exactly as Go spells the Host
/// header) and the hop carries the transport-level `Proxy-Authorization`.
///
/// Go writes the absolute form only when `URL.Opaque` is empty; an opaque URL
/// has no host, and `Request.write` fails on that before any of this, so it is
/// the same pre-send failure here. A Host that is invalid as a header field is
/// an error for a proxied request (Go's "http: invalid Host header") instead of
/// the empty field a direct request sends.
pub(super) fn forward_request_head(
    url: &GoUrl,
    extra: &[(String, Vec<u8>)],
    proxy: &ProxyAddr,
) -> Result<Vec<u8>, Failure> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Failure::Other);
    }
    let host = proxy_wire_host(url)?;
    let target = url.request_target();
    if target.iter().any(|&b| b < 0x20 || b == 0x7f) {
        return Err(Failure::Other);
    }
    let mut absolute = Vec::with_capacity(url.scheme().len() + host.len() + target.len() + 3);
    absolute.extend_from_slice(url.scheme().as_bytes());
    absolute.extend_from_slice(b"://");
    absolute.extend_from_slice(&host);
    absolute.extend_from_slice(&target);
    let mut headers = header_set(url, extra, None);
    // Go writes transport-added proxy credentials after the request headers.
    if let Some(value) = &proxy.authorization {
        headers.push(("Proxy-Authorization".to_string(), value.clone()));
    }
    Ok(assemble(b"GET", &absolute, &host, &headers))
}

/// The `CONNECT` request this port writes for an `https` origin through a
/// plain HTTP proxy: authority-form target, the same text as `Host`, the
/// default `User-Agent`, then the proxy's `Proxy-Authorization` when its URL
/// had a userinfo — and nothing derived from the origin URL.
///
/// Go's `Request.write` keeps an IPv6 zone in the request-target (it writes
/// `URL.Opaque` verbatim) and strips it only from `Host:`; this function
/// strips it from both, but a zoned origin is rejected at `server_name` before
/// this point, so that difference is unreachable. Go's `usingProxy = false`
/// rule empties an invalid Host field while the target still comes from the
/// opaque authority; here both are emptied. The real path's authority comes
/// from `canonicalAddr` and is always a valid Host.
pub(super) fn connect_head(authority: &[u8], authorization: Option<&[u8]>) -> Vec<u8> {
    let authority = if valid_host_header(authority) {
        remove_zone(authority)
    } else {
        Vec::new()
    };
    let mut headers: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(value) = authorization {
        headers.push(("Proxy-Authorization".to_string(), value.to_vec()));
    }
    assemble(b"CONNECT", &authority, &authority, &headers)
}

/// `Request.write`'s Host cleaning for a request that goes to a proxy.
///
/// The `PunycodeHostPort` + `ValidHostHeader` + `removeZone` sequence is the
/// same as [`wire_host`], except that an invalid Host is an error (Go's "http:
/// invalid Host header", so a proxy is never handed a request with no Host)
/// and a URL that has no host at all is Go's `errMissingHost`.
fn proxy_wire_host(url: &GoUrl) -> Result<Vec<u8>, Failure> {
    if url.host_bytes().is_empty() {
        return Err(Failure::Other);
    }
    let raw = punycode_host_port(url.host_bytes())?;
    if !valid_host_header(&raw) {
        return Err(Failure::Other);
    }
    Ok(remove_zone(&raw))
}

/// `Header.writeSubset`'s set in Go's order: the caller's headers canonicalized,
/// the URL userinfo credential (as `Client.send` adds it) unless an explicit
/// `Authorization` is already there, and the transport's proxy credential when
/// this head is for a proxy hop. Sorted by canonical name, as `textproto` does.
fn header_set(
    url: &GoUrl,
    extra: &[(String, Vec<u8>)],
    transport_auth: Option<&[u8]>,
) -> Vec<(String, Vec<u8>)> {
    let mut headers: Vec<(String, Vec<u8>)> = extra
        .iter()
        .map(|(name, value)| (canonical_header_name(name), value.clone()))
        .collect();
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
    {
        if let Some(value) = basic_auth(url) {
            headers.push(("Authorization".to_string(), value));
        }
    }
    if let Some(value) = transport_auth {
        headers.push(("Proxy-Authorization".to_string(), value.to_vec()));
    }
    headers.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    headers
}

/// Go's `Request.write` framing around a request line: `Host:`, the default
/// `User-Agent:`, the already-sorted header set, and the empty line.
fn assemble(method: &[u8], target: &[u8], host: &[u8], headers: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        method.len()
            + target.len()
            + host.len()
            + 64
            + headers
                .iter()
                .map(|h| h.0.len() + h.1.len() + 4)
                .sum::<usize>(),
    );
    out.extend_from_slice(method);
    out.push(b' ');
    out.extend_from_slice(target);
    out.extend_from_slice(b" HTTP/1.1\r\nHost: ");
    out.extend_from_slice(host);
    out.extend_from_slice(b"\r\nUser-Agent: Go-http-client/1.1\r\n");
    for (name, value) in headers {
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out
}

/// `textproto.CanonicalMIMEHeaderKey`: the first letter and every letter after
/// a `-` upper-cased, the rest lower-cased. `HeaderName::as_str()` is
/// lower-case, so this is what puts Go's `Range:`, not `range:`, on the wire.
fn canonical_header_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper = true;
    for byte in name.bytes() {
        if upper && byte.is_ascii_alphabetic() {
            out.push(char::from(byte.to_ascii_uppercase()));
        } else if byte.is_ascii_alphabetic() {
            out.push(char::from(byte.to_ascii_lowercase()));
        } else {
            out.push(char::from(byte));
        }
        upper = byte == b'-';
    }
    out
}

/// `httpguts.PunycodeHostPort` + `ValidHostHeader` + `removeZone`, exactly as
/// `Request.write` cleans the Host header.
///
/// A host that is not a valid header byte sequence is emptied (Go sends an
/// empty `Host` on a direct request and lets the dial fail), never truncated:
/// truncation is a request-smuggling vector.
fn wire_host(url: &GoUrl) -> Result<Vec<u8>, Failure> {
    let host = punycode_host_port(url.host_bytes())?;
    let host = if valid_host_header(&host) {
        host
    } else {
        Vec::new()
    };
    Ok(remove_zone(&host))
}

/// `golang.org/x/net/http/httpguts.PunycodeHostPort`. ASCII passes through
/// untouched; a non-ASCII name is mapped with the IDNA lookup profile. `None`
/// is Go's mapping error, a plain transport failure.
fn punycode_host_port(host: &[u8]) -> Result<Vec<u8>, Failure> {
    if host.is_ascii() {
        return Ok(host.to_vec());
    }
    let (name, port) = match split_host_port(host) {
        Some((name, port)) => (name, port),
        None => (host, &b""[..]),
    };
    let name = std::str::from_utf8(name).map_err(|_| Failure::Other)?;
    let ascii = idna_ascii(name).ok_or(Failure::Other)?;
    let mut out = ascii.into_bytes();
    out.extend_from_slice(port);
    Ok(out)
}

/// `net.SplitHostPort` for the forms `PunycodeHostPort` feeds it: a bracketed
/// IPv6 literal with an optional `:port`, or a name with `:port`. It returns
/// `(name, ":port")` with the colon kept, or `None` when the value is only a
/// host (Go then tries the whole string as a name).
fn split_host_port(host: &[u8]) -> Option<(&[u8], &[u8])> {
    if host.first() == Some(&b'[') {
        let close = host.iter().position(|&b| b == b']')?;
        let rest = &host[close + 1..];
        if rest.is_empty() || rest.first() != Some(&b':') {
            return Some((&host[1..close], &b""[..]));
        }
        return Some((&host[1..close], rest));
    }
    let colon = host.iter().rposition(|&b| b == b':')?;
    if host[..colon].contains(&b':') {
        return None;
    }
    Some((&host[..colon], &host[colon..]))
}

/// `httpguts.validHostByte`: alphanumerics plus the RFC 3986 host and
/// Host-header punctuation Go accepts.
fn valid_host_header(host: &[u8]) -> bool {
    host.iter().all(|&b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'$'
                    | b'%'
                    | b'&'
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b'-'
                    | b'.'
                    | b':'
                    | b';'
                    | b'='
                    | b'['
                    | b'\''
                    | b']'
                    | b'_'
                    | b'~'
            )
    })
}

/// `removeZone`: strip an RFC 6874 zone from a bracketed literal, keeping the
/// brackets and any port. `[::1%25lo0]:8080` -> `[::1]:8080`.
fn remove_zone(host: &[u8]) -> Vec<u8> {
    if host.first() != Some(&b'[') {
        return host.to_vec();
    }
    let Some(close) = host.iter().rposition(|&b| b == b']') else {
        return host.to_vec();
    };
    let Some(zone) = host[..close].iter().rposition(|&b| b == b'%') else {
        return host.to_vec();
    };
    let mut out = host[..zone].to_vec();
    out.extend_from_slice(&host[close..]);
    out
}

/// `Client.send`'s URL userinfo credential: `Basic base64(user:pass)`.
fn basic_auth(url: &GoUrl) -> Option<Vec<u8>> {
    let (user, password) = url.user_credentials()?;
    let mut plain = user.to_vec();
    plain.push(b':');
    plain.extend_from_slice(password.unwrap_or(&[]));
    let mut out = b"Basic ".to_vec();
    out.extend_from_slice(base64(&plain).as_bytes());
    Some(out)
}

/// Standard base64 with padding. Kept local so the wire module does not pull a
/// new dependency in for one header, and shared with the proxy decision layer,
/// which needs Go's `basicAuth` for `Proxy-Authorization`.
pub(super) fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// One response on a raw connection.
pub(super) struct Response {
    status: u16,
    headers: Vec<(Vec<u8>, Vec<u8>)>,
    body: Body,
    conn: Conn,
}

/// The byte stream a raw response is read from: a plain TCP connection or a
/// rustls session over one (possibly inside another TLS session, for an
/// `https` origin behind a TLS proxy). Boxed so the response type does not
/// carry the transport, and so dropping the response closes the connection
/// promptly.
trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// The largest TLS record body plus its headers (TLS 1.2 allows 2 KiB of
/// expansion, TLS 1.3 256 bytes; anything above TLS 1.2's limit is not a
/// record this stack could have produced or accepted).
const MAX_TLS_RECORD: usize = (1 << 14) + 2048;

/// The byte stream under rustls, tracking TLS record framing so the reader can
/// tell Go's clean end-of-stream from a cut record.
///
/// Go's `crypto/tls` returns `io.EOF` when the peer closes between records and
/// `io.ErrUnexpectedEOF` when a record header or payload is cut short. rustls
/// reports both as `UnexpectedEof`, so the distinction has to be observed on
/// the wire. A TLS record header is plaintext (content type, version, length),
/// so the framing can be followed without decrypting anything. Writes go
/// through rustls and need no tracking.
///
/// Go applies that rule *per layer*: `crypto/tls/conn.go` turns an
/// `ErrUnexpectedEOF` from the connection into `io.EOF` "if and only if at the
/// record boundary", which is `c.rawInput.Len() == 0` — the *session's own*
/// framing, not the transport's. A session nested inside another TLS session
/// therefore sees the tunnel's `UnexpectedEof` and accepts it when its own
/// records end cleanly. The tracker does the same at every layer: a close
/// between this layer's records is an end-of-stream, a partial record is not,
/// whatever the layer below did.
#[derive(Default)]
struct RecordTracking {
    /// Bytes still expected in the current record body.
    remaining: usize,
    /// A partially received five-byte record header.
    header: [u8; 5],
    header_len: usize,
    /// A length no TLS record can have, so the stream never ended cleanly.
    malformed: bool,
}

impl RecordTracking {
    /// Feed bytes rustls read from the socket into the record tracker.
    fn track(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            if self.remaining == 0 {
                while self.header_len < 5 && !bytes.is_empty() {
                    self.header[self.header_len] = bytes[0];
                    self.header_len += 1;
                    bytes = &bytes[1..];
                }
                if self.header_len < 5 {
                    return;
                }
                let length = u16::from_be_bytes([self.header[3], self.header[4]]) as usize;
                if length > MAX_TLS_RECORD {
                    self.malformed = true;
                }
                self.remaining = length;
                self.header_len = 0;
            }
            let take = self.remaining.min(bytes.len());
            self.remaining -= take;
            bytes = &bytes[take..];
        }
    }

    /// Whether the stream ended exactly between two records.
    fn at_boundary(&self) -> bool {
        !self.malformed && self.remaining == 0 && self.header_len == 0
    }
}

struct TlsByteStream<S> {
    inner: S,
    tracking: RecordTracking,
    /// Set when the read side reached EOF exactly at a record boundary.
    eof_at_boundary: Arc<AtomicBool>,
}

impl<S> TlsByteStream<S> {
    fn new(inner: S, eof_at_boundary: Arc<AtomicBool>) -> TlsByteStream<S> {
        TlsByteStream {
            inner,
            tracking: RecordTracking::default(),
            eof_at_boundary,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for TlsByteStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let me = self.get_mut();
        let before = buf.filled().len();
        match Pin::new(&mut me.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                let filled = &buf.filled()[before..];
                if filled.is_empty() {
                    let boundary = me.tracking.at_boundary();
                    me.eof_at_boundary.store(boundary, Ordering::SeqCst);
                } else {
                    me.tracking.track(filled);
                }
                Poll::Ready(Ok(()))
            }
            // A close without `close_notify` that lands between *this layer's*
            // records is Go's `io.EOF`, and it must be reported as an
            // end-of-stream rather than as rustls's `UnexpectedEof`: a session
            // nested in a tunnel gets the tunnel's error, not an EOF of its
            // own, and only this translation lets it end cleanly when its own
            // framing is whole. A partial record still stays an error.
            Poll::Ready(Err(e))
                if e.kind() == io::ErrorKind::UnexpectedEof && me.tracking.at_boundary() =>
            {
                me.eof_at_boundary.store(true, Ordering::SeqCst);
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for TlsByteStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

impl Response {
    pub(super) fn status(&self) -> u16 {
        self.status
    }

    /// The first value of a header, case-insensitively, as raw bytes: a
    /// `Location` may be obs-text and must not be lossily converted before it
    /// reaches the Go URL parser.
    pub(super) fn header(&self, name: &str) -> Option<&[u8]> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name.as_bytes()))
            .map(|(_, value)| value.as_slice())
    }

    /// The framing length when the body is Content-Length delimited, for Go's
    /// redirect slurp decision. `None` for chunked or EOF-delimited bodies.
    pub(super) fn content_length(&self) -> Option<u64> {
        match self.body {
            Body::Length(n) => Some(n),
            _ => None,
        }
    }

    /// The next piece of the body, or `None` at its end.
    pub(super) async fn chunk(&mut self) -> io::Result<Option<Vec<u8>>> {
        let Self { body, conn, .. } = self;
        match body {
            Body::None => Ok(None),
            Body::Length(remaining) => {
                if *remaining == 0 {
                    return Ok(None);
                }
                let want = (*remaining).min(8192) as usize;
                let data = conn.read_up_to(want).await?.ok_or_else(unexpected_eof)?;
                *remaining -= data.len() as u64;
                Ok(Some(data))
            }
            Body::Eof => conn.read_up_to(8192).await,
            Body::Chunked(state) => next_chunked(conn, state).await,
        }
    }
}

fn unexpected_eof() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected eof")
}

#[derive(Debug)]
enum Body {
    None,
    Length(u64),
    Chunked(Chunked),
    Eof,
}

#[derive(Debug)]
struct Chunked {
    remaining: u64,
    need_footer: bool,
    done: bool,
}

/// Where one hop connects and what it says first.
///
/// Chosen by Go's proxy decision for the hop (`HttpFile::send_chain`), never by
/// this module: a proxied hop cannot become a direct one here.
pub(super) enum Route {
    /// Connect to the origin and send Go's origin-form request.
    Direct,
    /// Connect to a proxy and speak the protocol its URL selects.
    Proxy(ProxyAddr),
}

/// A proxy as Go's `canonicalAddr` would dial it, plus the protocol and
/// credentials for that hop.
pub(super) struct ProxyAddr {
    /// The IDNA-mapped proxy host (`canonicalAddr`).
    pub(super) host: String,
    /// The proxy port, already checked to be a real `u16` (Go's dial would
    /// reject anything else with a `*net.OpError`).
    pub(super) port: u16,
    /// An `https://` proxy URL: terminate TLS to the proxy itself before any
    /// HTTP proxy protocol, verified against [`ProxyAddr::host`].
    pub(super) tls: bool,
    /// A `socks5`/`socks5h` proxy URL: SOCKS5 negotiation, then the request
    /// itself over the negotiated connection.
    pub(super) socks: bool,
    /// `Basic …` for the hop to this proxy, from the proxy URL's userinfo. It
    /// is written on the forward request or the `CONNECT`, never on a request
    /// to the origin, and never for SOCKS (`socks_auth` covers that).
    pub(super) authorization: Option<Vec<u8>>,
    /// The SOCKS username/password when the proxy URL had a userinfo at all.
    pub(super) socks_auth: Option<SocksAuth>,
}

impl ProxyAddr {
    /// A plain HTTP proxy (`http://` proxy URL).
    pub(super) fn http(host: String, port: u16, authorization: Option<Vec<u8>>) -> ProxyAddr {
        ProxyAddr {
            host,
            port,
            tls: false,
            socks: false,
            authorization,
            socks_auth: None,
        }
    }

    /// An `https://` proxy: TLS to the proxy, then the HTTP proxy protocol.
    pub(super) fn https(host: String, port: u16, authorization: Option<Vec<u8>>) -> ProxyAddr {
        ProxyAddr {
            tls: true,
            ..ProxyAddr::http(host, port, authorization)
        }
    }

    /// A `socks5`/`socks5h` proxy. It carries no HTTP `Proxy-Authorization`:
    /// Go puts the URL's userinfo in the SOCKS handshake instead.
    pub(super) fn socks5(host: String, port: u16, auth: Option<SocksAuth>) -> ProxyAddr {
        ProxyAddr {
            host,
            port,
            tls: false,
            socks: true,
            authorization: None,
            socks_auth: auth,
        }
    }
}

/// The SOCKS username/password from the proxy URL (`URL.User`). An absent
/// password is the empty string, as Go's `URL.Password()` reports it.
pub(super) struct SocksAuth {
    pub(super) username: Vec<u8>,
    pub(super) password: Vec<u8>,
}

/// Send one direct GET and read the response head.
///
/// A thin wrapper over [`send_routed`] for the direct route, kept so the dial
/// tests can exercise the direct path on its own.
pub(super) async fn send(
    url: &GoUrl,
    head: &[u8],
    deadline: Option<Instant>,
    tls: Option<Arc<ClientConfig>>,
    tls_handshake_timeout: Option<Duration>,
) -> Result<Response, Failure> {
    send_routed(
        url,
        head,
        &Route::Direct,
        deadline,
        tls,
        tls_handshake_timeout,
    )
    .await
}

/// Send one GET over the chosen route and read the response head.
///
/// `head` is what goes to the origin: the origin-form request for a direct hop
/// or a SOCKS tunnel, the absolute-form request for an HTTP-proxied hop, and
/// the origin-form request written *inside* the `CONNECT` tunnel for an
/// `https` origin behind an HTTP proxy. The `CONNECT` request is built here
/// from Go's `canonicalAddr` of the origin, so it always names the authority Go
/// would have tunnelled to.
///
/// The returned future is cancellable: it owns the connection and every await
/// is a tokio readiness wait, so dropping it on a cancelled Context closes the
/// connection promptly (including during a `CONNECT` exchange, a SOCKS
/// negotiation or a TLS handshake). Resolution runs on `spawn_blocking`
/// because `getaddrinfo` is synchronous; a dropped request leaves that thread
/// to finish, exactly as the C library offers no cancellation.
///
/// `deadline` is `http.Client.Timeout`'s absolute deadline for the whole
/// request, if the client has one. It is combined with the transport's own
/// 30 s dial timeout, whichever comes first, and the resulting deadline covers
/// resolution and every address attempt, as Go's `net.Dialer.Timeout` does. A
/// `CONNECT` exchange then gets Go's one-minute bound (its own
/// `testHookProxyConnectTimeout`), a SOCKS negotiation is bounded only by that
/// request deadline (Go sets it as the socket deadline), and a TLS handshake
/// Go's separate 10 s `TLSHandshakeTimeout`; the request deadline caps each.
pub(super) async fn send_routed(
    url: &GoUrl,
    head: &[u8],
    route: &Route,
    deadline: Option<Instant>,
    tls: Option<Arc<ClientConfig>>,
    tls_handshake_timeout: Option<Duration>,
) -> Result<Response, Failure> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Failure::Other);
    }
    let https = url.scheme() == "https";
    // What this hop connects to: the origin for a direct hop, the proxy for a
    // proxied one. Go dialled `cm.addr()` in both cases.
    let (dial_host, dial_port) = match route {
        Route::Direct => dial_host_port(url)?,
        Route::Proxy(proxy) => (proxy.host.clone(), proxy.port),
    };
    // The origin TLS identity: the IDNA-mapped name Go's `canonicalAddr`
    // resolves and `crypto/tls` verifies. An IP literal becomes
    // `ServerName::IpAddress` (no SNI, IP SANs only); a zoned literal or any
    // other name rustls cannot represent fails closed before dialing. A
    // numeric-shorthand host (`127.1`) also fails closed here because
    // rustls-pki-types rejects an all-numeric final label, although Go would
    // verify it as a DNS name; see `server_name`.
    let origin_name = if https {
        Some(server_name(&canonical_host(url)?)?)
    } else {
        None
    };
    // The proxy TLS identity is the proxy's own `canonicalAddr` host, which is
    // what Go's `dialConn` hands `addTLS` (`firstTLSHost`): the origin's name is
    // never reused for it, and the origin's identity is verified separately
    // inside the tunnel. Go fails this handshake inside `wrapErr`, so every
    // failure here but a timeout is a `*net.OpError` (a connection error), not
    // the plain transport failure a direct `https` origin gives.
    let proxy_name = match route {
        Route::Proxy(proxy) if proxy.tls => {
            Some(server_name(&proxy.host).map_err(proxy_identity_failure)?)
        }
        _ => None,
    };
    // Only a TLS hop needs the configuration: a plain `http` hop must never pay
    // for it, and must never fail because a verifier could not be built.
    // Constructing the platform verifier is cheap on Apple (trust evaluation
    // runs in the handshake) and reads the root store on Linux, so it runs on
    // the blocking pool rather than stalling an async worker.
    let config = if origin_name.is_some() || proxy_name.is_some() {
        Some(match tls {
            Some(config) => config,
            // The platform trust store is read with blocking system calls (the
            // macOS keychain on first use), so it is loaded on the blocking
            // pool rather than stalling an async worker. A failure there is a
            // plain transport failure, never an insecure fallback.
            None => match tokio::task::spawn_blocking(native_client_config).await {
                Ok(Ok(config)) => config,
                // The platform verifier could not be built (no usable roots),
                // or the blocking task was lost: fail closed.
                _ => return Err(Failure::Other),
            },
        })
    } else {
        None
    };
    let tcp = connect(&dial_host, dial_port, deadline).await?;
    let _ = tcp.set_nodelay(true);
    // Boxed so each TLS layer can wrap the previous one: a `CONNECT` tunnel
    // under TLS to the proxy carries the origin's TLS session nested inside.
    let mut stream: Box<dyn Stream> = Box::new(tcp);
    // Only a TLS stream needs on-wire record tracking: Go's `crypto/tls`
    // reports a close between records as `io.EOF` and a cut record as
    // `io.ErrUnexpectedEOF`, while rustls reports both as `UnexpectedEof`.
    // The outermost TLS layer is the byte stream the response is read from, so
    // its tracker is the one whose EOF class the body uses.
    let mut eof_at_boundary: Option<Arc<AtomicBool>> = None;
    if let (Some(name), Some(config)) = (proxy_name, config.clone()) {
        let (tls, boundary) = start_tls(stream, name, config, deadline, tls_handshake_timeout)
            .await
            .map_err(proxy_tls_failure)?;
        stream = tls;
        eof_at_boundary = Some(boundary);
    }
    match route {
        Route::Direct => {}
        Route::Proxy(proxy) if proxy.socks => {
            // Go's `socksDialer.connect` reads `cm.targetAddr` — the origin's
            // `canonicalAddr` — as text and sends the name, never a local
            // resolution. Its port validation is `sockssplitHostPort`, a
            // pre-handshake failure that still happens after the proxy dial.
            let (host, port) = canonical_host_port(url)?;
            let target = socks_target(&host, &port)?;
            socks5_connect(&mut *stream, &target, proxy.socks_auth.as_ref(), deadline).await?;
        }
        Route::Proxy(proxy) if https => {
            // Go's `Transport.dialConn`: `CONNECT` with the `canonicalAddr` of
            // the origin as both the target and the Host, the proxy's
            // credential, and its own one-minute bound.
            let authority = canonical_authority(url)?;
            let connect = connect_head(&authority, proxy.authorization.as_deref());
            let at = connect_deadline(Instant::now(), deadline);
            match tokio::time::timeout_at(at, stream.write_all(&connect)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return Err(Failure::Connection),
                Err(_) => return Err(Failure::Timeout),
            }
            let status = match tokio::time::timeout_at(at, read_head(&mut stream, false)).await {
                // Go's `ReadResponse` validates the body framing before the
                // status check, so a malformed CONNECT answer is a plain
                // transport failure, not a 200. Its buffered reader is then
                // discarded when the connection is handed to TLS, so any
                // bytes past the head are dropped here too.
                Ok(Ok((status, headers, http11, _leftover))) => {
                    body_plan(status, http11, &headers)?;
                    status
                }
                Ok(Err(failure)) => return Err(failure),
                Err(_) => return Err(Failure::Timeout),
            };
            if status != 200 {
                // Go returns the proxy's reason phrase as a plain error
                // (never a `*net.OpError`); the caller redacts it.
                return Err(Failure::Other);
            }
        }
        Route::Proxy(_) => {
            // A plain `http` origin behind an HTTP proxy: the absolute-form
            // request already in `head` is what the proxy receives.
        }
    }
    if let (Some(name), Some(config)) = (origin_name, config) {
        // The origin's TLS session, outside the proxy's tunnel. Go's second
        // `addTLS` is not inside `wrapErr`, so a certificate or hostname
        // failure is the plain transport error, not a connection error. A
        // nested session's clean end is decided by its own record framing too
        // (see [`TlsByteStream`]): the tunnel's close reaches it as an error.
        let (tls, boundary) =
            start_tls(stream, name, config, deadline, tls_handshake_timeout).await?;
        stream = tls;
        eof_at_boundary = Some(boundary);
    }
    if stream.write_all(head).await.is_err() {
        return Err(Failure::Connection);
    }
    let (status, headers, http11, leftover) = read_head(&mut stream, true).await?;
    let body = body_plan(status, http11, &headers)?;
    Ok(Response {
        status,
        headers,
        body,
        conn: Conn {
            stream,
            buf: leftover,
            pos: 0,
            eof_at_boundary,
        },
    })
}

/// Go's class for a failed TLS handshake with a proxy: `dialConn` wraps it in
/// `&net.OpError{Op: "proxyconnect"}`, so a certificate, hostname or alert
/// failure is a connection error there (unlike a direct origin handshake). A
/// handshake timeout stays `tlsHandshakeTimeoutError`, whose `Timeout()` is
/// true, so the client reports a timeout.
fn proxy_tls_failure(failure: Failure) -> Failure {
    match failure {
        Failure::Timeout => Failure::Timeout,
        _ => Failure::Connection,
    }
}

/// A proxy identity rustls cannot represent fails before the handshake. Go
/// would fail the same handshake (inside `proxyconnect`, a `*net.OpError`), so
/// the class is a connection error.
fn proxy_identity_failure(_: Failure) -> Failure {
    Failure::Connection
}

/// Dial `host:port` through the resolver's address order under Go's shared dial
/// deadline.
///
/// Go's `Dialer.DialContext` turns `Timeout` into a context deadline and keeps
/// an earlier caller deadline (`http.Client.Timeout`) unchanged. `dialSerial`
/// walks the resolver's addresses in order: each attempt gets a share of the
/// shared deadline, but never more than what is left of it; a timed-out attempt
/// still lets the next address try with what remains, and the caller reports the
/// first address's error, as Go does.
async fn connect(host: &str, port: u16, deadline: Option<Instant>) -> Result<TcpStream, Failure> {
    let dialer = dialer_for(host);
    let dial_deadline = match deadline {
        Some(deadline) => (Instant::now() + dialer.timeout).min(deadline),
        None => Instant::now() + dialer.timeout,
    };
    let addrs = resolve(&dialer, host, port, dial_deadline).await?;
    if addrs.is_empty() {
        return Err(Failure::Connection);
    }
    let count = addrs.len();
    let mut first_failure: Option<Failure> = None;
    for (i, addr) in addrs.into_iter().enumerate() {
        let now = Instant::now();
        let Some(attempt_deadline) = partial_deadline(now, dial_deadline, count - i) else {
            first_failure.get_or_insert(Failure::Timeout);
            break;
        };
        match tokio::time::timeout_at(attempt_deadline, (dialer.connect)(addr)).await {
            Ok(Ok(s)) => return Ok(s),
            Ok(Err(_)) => {
                first_failure.get_or_insert(Failure::Connection);
            }
            Err(_) => {
                first_failure.get_or_insert(Failure::Timeout);
            }
        }
    }
    // A resolution/connect failure is Go's `*net.OpError`; no address at all is
    // a connection failure, as before.
    Err(first_failure.unwrap_or(Failure::Connection))
}

/// Go's `testHookProxyConnectTimeout(ctx, 1*time.Minute)`: the `CONNECT`
/// write-and-read exchange has its own one-minute bound, capped by an earlier
/// request deadline. Both expiries are Go's timeout class, because the
/// resulting error is `context.DeadlineExceeded` either way.
fn connect_deadline(now: Instant, deadline: Option<Instant>) -> Instant {
    const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
    let transport = now + PROXY_CONNECT_TIMEOUT;
    match deadline {
        Some(request) if request <= transport => request,
        _ => transport,
    }
}

/// The SOCKS5 connect address as Go's `socksDialer.connect` writes it: the
/// address type and payload for `cm.targetAddr`, plus the validated port.
#[derive(Debug)]
struct SocksTarget {
    /// 1 = IPv4, 4 = IPv6, 3 = a domain name sent to the proxy as-is.
    atyp: u8,
    address: Vec<u8>,
    port: u16,
}

/// Go's `sockssplitHostPort` and the address-type selection that follows it.
///
/// The port is `strconv.Atoi` then `1 > port || port > 0xffff`; the host is
/// `net.ParseIP`, with an IPv4-mapped IPv6 literal reduced to its 4-byte form
/// (`To4`), otherwise a domain name whose length must fit the one-byte field.
/// No name is resolved here: the proxy resolves it, which is why `socks5` and
/// `socks5h` behave identically in Go.
///
/// A failure is the `*net.OpError` Go's `DialWithConn` returns (it validates
/// the target before writing anything), so the class is a connection error and
/// the proxy connection is closed without a byte being sent.
fn socks_target(host: &str, port: &[u8]) -> Result<SocksTarget, Failure> {
    let text = std::str::from_utf8(port).map_err(|_| Failure::Connection)?;
    let number: i64 = text.parse().map_err(|_| Failure::Connection)?;
    if !(1..=0xffff).contains(&number) {
        return Err(Failure::Connection);
    }
    let port = number as u16;
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => Ok(SocksTarget {
            atyp: 1,
            address: v4.octets().to_vec(),
            port,
        }),
        Ok(IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => Ok(SocksTarget {
                atyp: 1,
                address: v4.octets().to_vec(),
                port,
            }),
            None => Ok(SocksTarget {
                atyp: 4,
                address: v6.octets().to_vec(),
                port,
            }),
        },
        Err(_) => {
            if host.len() > 255 {
                return Err(Failure::Connection);
            }
            Ok(SocksTarget {
                atyp: 3,
                address: host.as_bytes().to_vec(),
                port,
            })
        }
    }
}

/// The proxy-side SOCKS5 exchange Go's `socksDialer.connect` performs: greeting,
/// optional RFC 1929 username/password authentication, then one `CONNECT`
/// command and its reply.
///
/// Matching Go's quirks is part of the contract:
/// - the greeting advertises `00 02` only when the proxy URL had a userinfo
///   (including an empty one), and `00` alone otherwise;
/// - authentication is attempted only when the URL had a userinfo, and only
///   when the server picks `02`; a server that picks `00` gets no credentials
///   even then. An empty username is `invalid username/password`;
/// - every protocol failure is the `*net.OpError` `DialWithConn` wraps, so it
///   maps to a connection error, never a fallback;
/// - the whole exchange is bounded by the request deadline (Go sets it as the
///   connection deadline), and by nothing else when there is none.
async fn socks5_connect<S: AsyncRead + AsyncWrite + Unpin + ?Sized>(
    stream: &mut S,
    target: &SocksTarget,
    auth: Option<&SocksAuth>,
    deadline: Option<Instant>,
) -> Result<(), Failure> {
    let greeting: &[u8] = match auth {
        Some(_) => &[5, 2, 0, 2],
        None => &[5, 1, 0],
    };
    socks_write(stream, greeting, deadline).await?;
    let mut reply = [0u8; 2];
    socks_read(stream, &mut reply, deadline).await?;
    if reply[0] != 5 || reply[1] == 0xff {
        return Err(Failure::Connection);
    }
    if let Some(auth) = auth {
        match reply[1] {
            // `socksAuthMethodNotRequired`: `Authenticate` returns nil without
            // writing anything, even though credentials were configured.
            0 => {}
            2 => {
                if auth.username.is_empty()
                    || auth.username.len() > 255
                    || auth.password.len() > 255
                {
                    return Err(Failure::Connection);
                }
                let mut request = Vec::with_capacity(3 + auth.username.len() + auth.password.len());
                request.push(1);
                request.push(auth.username.len() as u8);
                request.extend_from_slice(&auth.username);
                request.push(auth.password.len() as u8);
                request.extend_from_slice(&auth.password);
                socks_write(stream, &request, deadline).await?;
                let mut status = [0u8; 2];
                socks_read(stream, &mut status, deadline).await?;
                if status[0] != 1 || status[1] != 0 {
                    return Err(Failure::Connection);
                }
            }
            // A method that was not offered is `unsupported authentication
            // method N`.
            _ => return Err(Failure::Connection),
        }
    }
    let mut request = Vec::with_capacity(7 + target.address.len());
    request.extend_from_slice(&[5, 1, 0, target.atyp]);
    if target.atyp == 3 {
        request.push(target.address.len() as u8);
    }
    request.extend_from_slice(&target.address);
    request.extend_from_slice(&target.port.to_be_bytes());
    socks_write(stream, &request, deadline).await?;
    let mut head = [0u8; 4];
    socks_read(stream, &mut head, deadline).await?;
    if head[0] != 5 || head[1] != 0 || head[2] != 0 {
        return Err(Failure::Connection);
    }
    // The bound address the proxy reports, in the same shapes it accepted.
    // Nothing is done with it: Go only exposes it as `BoundAddr`.
    match head[3] {
        1 => socks_read(stream, &mut [0u8; 6], deadline).await?,
        4 => socks_read(stream, &mut [0u8; 18], deadline).await?,
        3 => {
            let mut length = [0u8; 1];
            socks_read(stream, &mut length, deadline).await?;
            let mut bound = vec![0u8; usize::from(length[0]) + 2];
            socks_read(stream, &mut bound, deadline).await?;
        }
        // `unknown address type N`.
        _ => return Err(Failure::Connection),
    }
    Ok(())
}

/// One SOCKS write under the request deadline. Every socket failure is the
/// `*net.OpError` Go reports; an expired deadline is the timeout class.
async fn socks_write<S: AsyncWrite + Unpin + ?Sized>(
    stream: &mut S,
    bytes: &[u8],
    deadline: Option<Instant>,
) -> Result<(), Failure> {
    let write = stream.write_all(bytes);
    match deadline {
        Some(at) => tokio::time::timeout_at(at, write)
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(|_| Failure::Connection),
        None => write.await.map_err(|_| Failure::Connection),
    }
}

/// One SOCKS read under the request deadline, requiring every byte.
async fn socks_read<S: AsyncRead + Unpin + ?Sized>(
    stream: &mut S,
    bytes: &mut [u8],
    deadline: Option<Instant>,
) -> Result<(), Failure> {
    let read = stream.read_exact(bytes);
    match deadline {
        Some(at) => tokio::time::timeout_at(at, read)
            .await
            .map_err(|_| Failure::Timeout)?
            .map(|_| ())
            .map_err(|_| Failure::Connection),
        None => read.await.map(|_| ()).map_err(|_| Failure::Connection),
    }
}

/// Terminate TLS over an already connected stream and start tracking its
/// record framing. The stream is a TCP connection for a direct hop or a TLS
/// proxy, and the proxy's TLS stream for the origin's nested session.
async fn start_tls<S>(
    stream: S,
    name: ServerName<'static>,
    config: Arc<ClientConfig>,
    deadline: Option<Instant>,
    tls_handshake_timeout: Option<Duration>,
) -> Result<(Box<dyn Stream>, Arc<AtomicBool>), Failure>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let boundary = Arc::new(AtomicBool::new(false));
    let tracked = TlsByteStream::new(stream, boundary.clone());
    let tls = tls_handshake(
        tracked,
        name,
        config,
        deadline,
        tls_handshake_timeout.unwrap_or(TLS_HANDSHAKE_TIMEOUT),
    )
    .await?;
    Ok((Box::new(tls), boundary))
}

/// Terminate TLS over a freshly dialled connection.
///
/// The name is the IDNA-mapped dial host, so the certificate is verified for
/// the host Go would have dialled (and SNI carries that A-label). ALPN offers
/// only `http/1.1`: this transport does not speak h2, so a server that insists
/// on h2 fails the handshake instead of being sent HTTP/1.1 by mistake.
///
/// The deadline is Go's separate `TLSHandshakeTimeout`, capped by an earlier
/// `http.Client.Timeout`. Both bounds map to the same error: Go's
/// `tlsHandshakeTimeoutError` implements `net.Error` with `Timeout() == true`,
/// so `httpfile.transportError` classifies it as `context.DeadlineExceeded`
/// exactly like the request deadline. Only the instant differs.
async fn tls_handshake<S>(
    stream: TlsByteStream<S>,
    name: ServerName<'static>,
    config: Arc<ClientConfig>,
    deadline: Option<Instant>,
    transport_timeout: Duration,
) -> Result<tokio_rustls::client::TlsStream<TlsByteStream<S>>, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let at = handshake_deadline(Instant::now(), deadline, transport_timeout);
    let connector = TlsConnector::from(config);
    match tokio::time::timeout_at(at, connector.connect(name, stream)).await {
        Ok(Ok(tls)) => Ok(tls),
        // Certificate, hostname and alert failures are not `*net.OpError` in
        // Go, so `transportError` reduces them to the plain transport error.
        // A real socket failure (reset, aborted) stays a connection error. The
        // text is redacted by the caller either way, so a hostile certificate
        // cannot put its own words into a diagnostic.
        Ok(Err(err)) => Err(tls_failure(&err)),
        Err(_) => Err(Failure::Timeout),
    }
}

/// Go's class for a failed TLS handshake: `*net.OpError` only for a socket
/// error; a certificate, hostname, alert or protocol failure is a plain
/// transport error.
fn tls_failure(err: &io::Error) -> Failure {
    match err.kind() {
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::NotConnected => Failure::Connection,
        _ => Failure::Other,
    }
}

/// The absolute deadline for one TLS handshake. Go applies the transport's
/// `TLSHandshakeTimeout` and the request deadline and the earlier one wins;
/// either one reports the same timeout class.
fn handshake_deadline(now: Instant, deadline: Option<Instant>, transport: Duration) -> Instant {
    let transport = now + transport;
    match deadline {
        Some(request) if request <= transport => request,
        _ => transport,
    }
}

/// The name to verify and send in SNI. `ServerName::try_from` accepts an IP
/// literal or a DNS name; an empty or malformed name is a pre-connection
/// failure, never a connection verified against something else.
///
/// Go compares IP addresses with `net.IP.Equal`, which equates an IPv4
/// address with its IPv4-mapped IPv6 form, so `[::ffff:127.0.0.1]` matches an
/// `IP:127.0.0.1` SAN. webpki compares the address families exactly, so the
/// mapped literal is normalized to its IPv4 form before verification. The
/// reverse direction (a mapped 16-byte SAN matched against an IPv4 host) is
/// inside the verifier and stays a residual.
///
/// A numeric-shorthand host such as `127.1` is *not* an IP to Go (`net.ParseIP`
/// returns nil), so Go verifies it as a DNS name. `rustls-pki-types` rejects a
/// DNS name whose final label is all-numeric, so such a host fails closed
/// before dialing here. Go would connect and verify it as `DNS:127.1`; that
/// difference is documented, not silently normalized to an address.
fn server_name(host: &str) -> Result<ServerName<'static>, Failure> {
    if let Ok(IpAddr::V6(v6)) = host.parse::<IpAddr>() {
        if let Some(v4) = v6.to_ipv4_mapped() {
            return Ok(ServerName::IpAddress(v4.into()));
        }
    }
    ServerName::try_from(host.to_string()).map_err(|_| Failure::Other)
}

/// The process-wide TLS configuration for direct `https://` requests.
///
/// Verification is `rustls-platform-verifier`, the same verifier reqwest's
/// rustls feature uses: on Apple and Windows the platform's own trust
/// evaluation (which ignores `SSL_CERT_FILE`/`SSL_CERT_DIR` and applies the
/// system policy, e.g. Apple's certificate rules), and on Linux webpki over
/// the platform store loaded by `rustls-native-certs` (which, like Go's
/// `crypto/x509`, honours those variables). A configuration that cannot be
/// built — no usable roots — is cached as `None` and fails every request
/// closed rather than falling back to an insecure mode.
///
/// On Apple the verifier constructor is cheap; the platform trust evaluation
/// runs inside the handshake. On Linux the platform store is read there (a
/// blocking call), which is why the lazy initialiser runs on the blocking
/// pool.
pub(super) fn native_client_config() -> Result<Arc<ClientConfig>, Failure> {
    static CONFIG: LazyLock<Option<Arc<ClientConfig>>> = LazyLock::new(|| {
        // An explicit provider, not the process default: the choice is fixed
        // here and does not depend on whether reqwest (or a test) installed
        // one. `with_platform_verifier` keeps that provider.
        let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
        let builder = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("aws-lc-rs supports TLS 1.2 and 1.3");
        let mut config = builder.with_platform_verifier().ok()?.with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Some(Arc::new(config))
    });
    CONFIG.clone().ok_or(Failure::Other)
}

/// A client configuration trusting exactly `certs`. Test-only: the TLS parity
/// tests run a local origin signed by a CA they control, and a production build
/// has no way to reach this constructor.
#[cfg(test)]
pub(super) fn client_config_with_roots(
    certs: impl IntoIterator<Item = tokio_rustls::rustls::pki_types::CertificateDer<'static>>,
) -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    for cert in certs {
        roots.add(cert).expect("a test CA certificate");
    }
    Arc::new(build_client_config(roots))
}

#[cfg(test)]
fn build_client_config(roots: RootCertStore) -> ClientConfig {
    // An explicit provider, not the process default: the choice is fixed here
    // and does not depend on whether reqwest (or a test) installed a default.
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs supports TLS 1.2 and 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

/// Go's `partialDeadline` (`net/dial.go`): the time left on the dial deadline
/// divided among the addresses still to try, with Go's two-second floor. `None`
/// is Go's `errTimeout`: no budget is left for another attempt.
fn partial_deadline(now: Instant, deadline: Instant, addrs_remaining: usize) -> Option<Instant> {
    let remaining = deadline.checked_duration_since(now)?;
    if remaining.is_zero() {
        return None;
    }
    let attempts = u32::try_from(addrs_remaining.max(1)).unwrap_or(u32::MAX);
    let mut timeout = remaining / attempts;
    const SANE_MINIMUM: Duration = Duration::from_secs(2);
    if timeout < SANE_MINIMUM {
        timeout = if remaining < SANE_MINIMUM {
            remaining
        } else {
            SANE_MINIMUM
        };
    }
    Some(now + timeout)
}

/// The dial machinery behind a raw request. Production is libc `getaddrinfo`
/// plus `TcpStream::connect`; tests inject both so resolution order and the
/// shared deadline are pinned deterministically, with no DNS lookup, no
/// privileged port and no wall-clock dependence.
#[derive(Clone)]
pub(super) struct Dialer {
    resolve: Arc<dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync>,
    connect: Arc<dyn Fn(SocketAddr) -> ConnectFuture + Send + Sync>,
    timeout: Duration,
}

pub(super) type ConnectFuture = Pin<Box<dyn Future<Output = io::Result<TcpStream>> + Send>>;

impl Default for Dialer {
    fn default() -> Dialer {
        Dialer {
            resolve: Arc::new(platform_resolve),
            connect: Arc::new(|addr| {
                Box::pin(async move {
                    let stream = TcpStream::connect(addr).await?;
                    #[cfg(test)]
                    trace_completed_dial(&stream);
                    Ok(stream)
                })
            }),
            timeout: DIAL_TIMEOUT,
        }
    }
}

/// Report the local address of a completed connection to the parent test.
///
/// A loopback origin cannot attribute what it accepted to a client: the port is
/// reachable by any local process, and a foreign TLS client's ClientHello is
/// indistinguishable from the client under test's. The proxy/TLS parity tests
/// therefore spawn the client as a child process, tell it to write here, and
/// count only the peers the client itself reported. A shipped build has no such
/// caller: the call site is `#[cfg(test)]` and the variable is only set by a
/// test.
#[cfg(test)]
fn trace_completed_dial(stream: &TcpStream) {
    if let Ok(local) = stream.local_addr() {
        trace_local_addr(local);
    }
}

/// Append one completed connection's local address to the trace the parent test
/// named.
///
/// Shared with the ordinary (`reqwest`) route, which reports the connection its
/// connector made (see `tracedial`): both routes must say which sockets the
/// client under test dialled from, or a loopback double could only count what
/// reached its port.
#[cfg(test)]
pub(super) fn trace_local_addr(local: std::net::SocketAddr) {
    let Ok(path) = std::env::var("VOD_PROXY_CHILD_DIAL_TRACE") else {
        return;
    };
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{local}");
    }
}

#[cfg(test)]
impl Dialer {
    pub(super) fn for_test(
        resolve: impl Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync + 'static,
        connect: impl Fn(SocketAddr) -> ConnectFuture + Send + Sync + 'static,
        timeout: Duration,
    ) -> Dialer {
        Dialer {
            resolve: Arc::new(resolve),
            connect: Arc::new(connect),
            timeout,
        }
    }
}

/// `(host, port).to_socket_addrs()` is libc `getaddrinfo`, the resolver Go's
/// default transport uses on this platform. Order is the resolver's.
fn platform_resolve(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    (host, port)
        .to_socket_addrs()
        .map(|iter| iter.collect::<Vec<_>>())
}

/// Test-only dialers keyed by dial host. Keying (rather than a single slot)
/// keeps tests that run in parallel from touching each other or the real
/// resolver: an unkeyed host always gets the platform dialer.
#[cfg(test)]
static TEST_DIALERS: std::sync::Mutex<Vec<(String, Dialer)>> = std::sync::Mutex::new(Vec::new());

fn dialer_for(host: &str) -> Dialer {
    #[cfg(test)]
    {
        if let Some((_, dialer)) = TEST_DIALERS
            .lock()
            .unwrap()
            .iter()
            .find(|(name, _)| name == host)
        {
            return dialer.clone();
        }
    }
    let _ = host;
    Dialer::default()
}

/// Installs a test dialer for one host name until the guard is dropped.
#[cfg(test)]
pub(super) struct TestDialer {
    host: String,
}

#[cfg(test)]
impl TestDialer {
    pub(super) fn install(host: &str, dialer: Dialer) -> TestDialer {
        TEST_DIALERS
            .lock()
            .unwrap()
            .push((host.to_string(), dialer));
        TestDialer {
            host: host.to_string(),
        }
    }
}

#[cfg(test)]
impl Drop for TestDialer {
    fn drop(&mut self) {
        TEST_DIALERS
            .lock()
            .unwrap()
            .retain(|(name, _)| name != &self.host);
    }
}

/// Go's `idnaASCIIFromURL`: `URL.Hostname()` passed through `idnaASCII` (a
/// unicode name becomes its A-label; ASCII is untouched, case included) with a
/// fallback to the raw name when the mapping fails.
///
/// A missing host is Go's "no Host in request URL" (a plain failure); a
/// non-UTF-8 host cannot be dialled or verified by this port and is a
/// connection error, like Go's failed lookup.
fn canonical_host(url: &GoUrl) -> Result<String, Failure> {
    let hostname = url.hostname();
    if hostname.is_empty() {
        return Err(Failure::Other);
    }
    let raw = std::str::from_utf8(hostname).map_err(|_| Failure::Connection)?;
    Ok(idna_ascii(raw).unwrap_or_else(|| raw.to_string()))
}

/// Go's `canonicalAddr` of the origin split into the pieces the two proxy
/// protocols need: the IDNA-mapped host without brackets, and `URL.Port()` —
/// the literal port as written (leading zeros included) or the scheme's
/// default (`schemePort`).
///
/// Neither part is range-checked or resolved locally here: a `CONNECT` hands
/// the authority to the proxy, and SOCKS hands the port to its own Go-shaped
/// validation (`socks_target`).
fn canonical_host_port(url: &GoUrl) -> Result<(String, Vec<u8>), Failure> {
    let host = canonical_host(url)?;
    let port: Vec<u8> = match url.port_bytes() {
        [] if url.scheme() == "https" => b"443".to_vec(),
        [] => b"80".to_vec(),
        digits => digits.to_vec(),
    };
    Ok((host, port))
}

/// Go's `canonicalAddr` of the origin, byte for byte: `net.JoinHostPort` of
/// the IDNA-mapped host and `URL.Port()`.
///
/// This is the `CONNECT` authority, so it is never range-checked or resolved
/// locally: Go hands it to the proxy, and a port the proxy rejects is the
/// proxy's answer, not a pre-connection failure here. A non-UTF-8 port (which
/// `url.Parse` cannot produce) is the same connection-class refusal as a
/// non-UTF-8 host.
fn canonical_authority(url: &GoUrl) -> Result<Vec<u8>, Failure> {
    let (host, port) = canonical_host_port(url)?;
    let mut out = Vec::with_capacity(host.len() + port.len() + 3);
    // `net.JoinHostPort`: an IPv6 host is bracketed.
    if host.contains(':') {
        out.push(b'[');
        out.extend_from_slice(host.as_bytes());
        out.push(b']');
    } else {
        out.extend_from_slice(host.as_bytes());
    }
    out.push(b':');
    out.extend_from_slice(&port);
    Ok(out)
}

/// The host to dial: Go's `canonicalAddr`, which is [`canonical_host`] plus
/// `URL.Port()` defaulted per scheme.
///
/// A non-numeric or out-of-range port makes the dial fail before a connection
/// (`net.OpError`, so a connection error).
fn dial_host_port(url: &GoUrl) -> Result<(String, u16), Failure> {
    let host = canonical_host(url)?;
    let port = match url.port_bytes() {
        [] => {
            if url.scheme() == "https" {
                443
            } else {
                80
            }
        }
        digits => {
            let text = std::str::from_utf8(digits).map_err(|_| Failure::Connection)?;
            text.parse::<u16>().map_err(|_| Failure::Connection)?
        }
    };
    Ok((host, port))
}

/// Resolve on the blocking pool under the dial deadline. `getaddrinfo` itself
/// cannot be cancelled, so the thread finishes on its own, but the caller is
/// released exactly at Go's deadline. A resolution error is a dial error.
async fn resolve(
    dialer: &Dialer,
    host: &str,
    port: u16,
    deadline: Instant,
) -> Result<Vec<SocketAddr>, Failure> {
    let resolve = dialer.resolve.clone();
    let host = host.to_string();
    let joined = tokio::task::spawn_blocking(move || resolve(&host, port));
    match tokio::time::timeout_at(deadline, joined).await {
        Ok(Ok(Ok(addrs))) => Ok(addrs),
        Ok(Ok(Err(_))) => Err(Failure::Connection),
        // The blocking task panicked or was lost; not a dial error.
        Ok(Err(_)) => Err(Failure::Other),
        Err(_) => Err(Failure::Timeout),
    }
}

/// Read and parse the response head. `skip_interim` skips non-terminal 1xx
/// responses, as `Transport.readLoop` does for a request; the proxy's `CONNECT`
/// answer is read with `false`, because Go parses it with `http.ReadResponse`,
/// which has no interim handling — a 1xx there is the proxy's final answer.
/// Anything after the head is returned as the body's first buffered bytes.
///
/// The double-CRLF terminator is located with a linear scan before `httparse`
/// runs once over the complete head. Re-parsing the whole buffer on every read
/// would be quadratic on a server that sends one enormous header (the 10 MiB
/// cap exists for exactly that case).
///
/// The 10 MiB budget is cumulative across every interim 1xx and the final head,
/// as Go's `pc.readLimit` is: `persistConn.readResponse` resets it only when a
/// trace hook consumed the 1xx, and this client installs no hooks. A server
/// that dribbles out small 1xx responses therefore cannot buy unbounded header
/// bytes one response at a time.
async fn read_head(
    stream: &mut (impl AsyncRead + Unpin),
    skip_interim: bool,
) -> Result<(u16, Vec<(Vec<u8>, Vec<u8>)>, bool, Vec<u8>), Failure> {
    let mut buf: Vec<u8> = Vec::new();
    let mut scanned = 0usize;
    let mut consumed_total = 0usize;
    let mut scratch = [0u8; 8192];
    loop {
        if consumed_total + buf.len() > MAX_HEAD_BYTES {
            return Err(Failure::Other);
        }
        let Some(end) = find_head_end(&buf, scanned) else {
            scanned = buf.len();
            let n = stream.read(&mut scratch).await.map_err(read_failure)?;
            if n == 0 {
                // EOF before a complete head: a fresh connection closed early,
                // which is not a *net.OpError for Go.
                return Err(Failure::Other);
            }
            buf.extend_from_slice(&scratch[..n]);
            continue;
        };
        let head = &buf[..end + 4];
        let complete = {
            let mut headers = vec![httparse::EMPTY_HEADER; MAX_HEADERS];
            let mut parsed = httparse::Response::new(&mut headers);
            match parsed.parse(head) {
                Ok(httparse::Status::Complete(consumed)) => {
                    let status = parsed.code.ok_or(Failure::Other)?;
                    let version = parsed.version.ok_or(Failure::Other)?;
                    let mut owned: Vec<(Vec<u8>, Vec<u8>)> =
                        Vec::with_capacity(parsed.headers.len());
                    for header in parsed.headers.iter() {
                        owned.push((
                            header.name.as_bytes().to_ascii_lowercase(),
                            header.value.to_vec(),
                        ));
                    }
                    Some((status, version, owned, consumed))
                }
                // The terminator was present, so a partial parse or a parse
                // error is a malformed head (obs-fold, too many headers, an
                // invalid token).
                _ => None,
            }
        };
        let Some((status, version, headers, consumed)) = complete else {
            return Err(Failure::Other);
        };
        // Transport.readLoop treats 101 as terminal and skips every other 1xx
        // (Issue 26161). The CONNECT reader skips none.
        if skip_interim && (100..=199).contains(&status) && status != 101 {
            consumed_total += consumed;
            buf.drain(..consumed);
            scanned = 0;
            continue;
        }
        let leftover = buf.split_off(consumed);
        return Ok((status, headers, version != 0, leftover));
    }
}

/// The index of the first `\r\n\r\n` at or after `from - 3`.
fn find_head_end(buf: &[u8], from: usize) -> Option<usize> {
    let start = from.saturating_sub(3);
    if buf.len() < start + 4 {
        return None;
    }
    buf[start..]
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|at| start + at)
}

/// `net.OpError` is what Go wraps a socket read failure in; anything else is
/// the redacted plain error.
fn read_failure(err: io::Error) -> Failure {
    match err.kind() {
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::NotConnected => Failure::Connection,
        _ => Failure::Other,
    }
}

/// `transfer.go`'s framing for a response to a body-less GET.
fn body_plan(status: u16, http11: bool, headers: &[(Vec<u8>, Vec<u8>)]) -> Result<Body, Failure> {
    // parseTransferEncoding runs before fixLength in Go. HTTP/1.0 ignores
    // Transfer-Encoding; otherwise a single `chunked` value only, with no OWS
    // trimming (ascii.EqualFold), or the response is rejected.
    let mut chunked = false;
    if http11 {
        let encodings: Vec<&[u8]> = headers
            .iter()
            .filter(|(name, _)| name == b"transfer-encoding")
            .map(|(_, value)| value.as_slice())
            .collect();
        if !encodings.is_empty() {
            if encodings.len() != 1 || !encodings[0].eq_ignore_ascii_case(b"chunked") {
                return Err(Failure::Other);
            }
            chunked = true;
        }
    }

    // fixLength: duplicate Content-Length values must agree verbatim after OWS
    // trim (Issue 16490), and the value must be digits-only. A chunked body
    // overrides it, but a malformed value is still an error.
    let lengths: Vec<&[u8]> = headers
        .iter()
        .filter(|(name, _)| name == b"content-length")
        .map(|(_, value)| value.as_slice())
        .collect();
    let content_length = match lengths.as_slice() {
        [] => None,
        [only] => Some(parse_content_length(trim_ows(only))?),
        [first, rest @ ..] => {
            let first = trim_ows(first);
            if rest.iter().any(|value| trim_ows(value) != first) {
                return Err(Failure::Other);
            }
            Some(parse_content_length(first)?)
        }
    };

    // `noResponseBodyExpected` (HEAD does not apply: httpfile sends GET) and
    // the statuses with no body.
    if (100..=199).contains(&status) || status == 204 || status == 304 {
        return Ok(Body::None);
    }
    if chunked {
        return Ok(Body::Chunked(Chunked {
            remaining: 0,
            need_footer: false,
            done: false,
        }));
    }
    match content_length {
        Some(n) => Ok(Body::Length(n)),
        // readTransfer: no Content-Length and no chunked body on a response
        // with a body-permitting status is delimited by the connection close.
        None => Ok(Body::Eof),
    }
}

fn trim_ows(value: &[u8]) -> &[u8] {
    let mut start = 0;
    let mut end = value.len();
    while start < end && matches!(value[start], b' ' | b'\t') {
        start += 1;
    }
    while end > start && matches!(value[end - 1], b' ' | b'\t') {
        end -= 1;
    }
    &value[start..end]
}

/// `parseContentLength` / `strconv.ParseUint(s, 10, 63)`: digits only, at
/// least one, no sign or whitespace, at most `i64::MAX`.
fn parse_content_length(value: &[u8]) -> Result<u64, Failure> {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return Err(Failure::Other);
    }
    let text = std::str::from_utf8(value).map_err(|_| Failure::Other)?;
    let n: u64 = text.parse().map_err(|_| Failure::Other)?;
    if n > i64::MAX as u64 {
        return Err(Failure::Other);
    }
    Ok(n)
}

/// `chunkedReader.Read` for one piece of a chunked body.
async fn next_chunked(conn: &mut Conn, state: &mut Chunked) -> io::Result<Option<Vec<u8>>> {
    if state.done {
        return Ok(None);
    }
    if state.need_footer {
        let mut crlf = [0u8; 2];
        conn.read_exact_into(&mut crlf).await?;
        if crlf != *b"\r\n" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "malformed chunked encoding",
            ));
        }
        state.need_footer = false;
    }
    if state.remaining == 0 {
        let line = conn.read_line(MAX_CHUNK_LINE).await?;
        let size = parse_chunk_size(&line)?;
        if size == 0 {
            read_trailers(conn).await?;
            state.done = true;
            return Ok(None);
        }
        state.remaining = size;
    }
    let want = state.remaining.min(8192) as usize;
    let data = conn.read_up_to(want).await?.ok_or_else(unexpected_eof)?;
    state.remaining -= data.len() as u64;
    if state.remaining == 0 {
        state.need_footer = true;
    }
    Ok(Some(data))
}

/// `readChunkLine` + `removeChunkExtension` + `parseHexUint`: trailing OWS is
/// trimmed, the extension after `;` is ignored, and a line with no hex digits
/// is an error.
///
/// Go 1.26's `parseHexUint` rejects an empty value with "empty hex number for
/// chunk length"; a blank or whitespace-only line is therefore never the final
/// chunk, which must be the single digit `0`.
fn parse_chunk_size(line: &[u8]) -> io::Result<u64> {
    let mut end = line.len();
    while end > 0 && matches!(line[end - 1], b' ' | b'\t') {
        end -= 1;
    }
    let line = &line[..end];
    let digits = match line.iter().position(|&b| b == b';') {
        Some(semi) => &line[..semi],
        None => line,
    };
    if digits.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty hex number for chunk length",
        ));
    }
    if digits.len() > 16 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid byte in chunk length",
        ));
    }
    let mut size: u64 = 0;
    for &b in digits {
        let value = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid byte in chunk length",
                ))
            }
        };
        size = (size << 4) | u64::from(value);
    }
    Ok(size)
}

/// `body.readTrailer`: the block after the final chunk is consumed and
/// ignored, bounded to the reader's buffer size (4 KiB) as Go does.
async fn read_trailers(conn: &mut Conn) -> io::Result<()> {
    let mut total = 0;
    loop {
        let line = conn.read_line(MAX_TRAILER_BYTES).await?;
        total += line.len() + 2;
        if total > MAX_TRAILER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "suspiciously long trailer",
            ));
        }
        if line.is_empty() {
            return Ok(());
        }
    }
}

/// Buffered reads over a raw connection. Bytes read past the response head are
/// kept here so they are never lost to the body reader.
struct Conn {
    stream: Box<dyn Stream>,
    buf: Vec<u8>,
    pos: usize,
    /// For a TLS stream, whether the peer closed exactly between two records.
    /// `None` for plain TCP, whose read errors are not ambiguous.
    eof_at_boundary: Option<Arc<AtomicBool>>,
}

impl Conn {
    /// Read more bytes into the buffer. `Ok(false)` is a clean EOF with nothing
    /// buffered; callers decide whether that is allowed.
    async fn fill(&mut self) -> io::Result<bool> {
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        } else if self.pos >= 4096 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let mut scratch = [0u8; 8192];
        let n = match self.stream.read(&mut scratch).await {
            Ok(n) => n,
            // rustls reports a TCP close without `close_notify` as
            // `UnexpectedEof`, even at a record boundary. Go's `crypto/tls`
            // returns `io.EOF` between records and `io.ErrUnexpectedEOF` when
            // a record is cut short, so the on-wire record tracker decides:
            // a boundary close is a clean end-of-stream (an EOF-delimited body
            // then completes, as Go's does), a cut record stays an error (Go
            // would report `io.ErrUnexpectedEOF`).
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                match self.eof_at_boundary.as_ref() {
                    Some(boundary) if !boundary.load(Ordering::SeqCst) => return Err(e),
                    _ => return Ok(false),
                }
            }
            Err(e) => return Err(e),
        };
        if n == 0 {
            return Ok(false);
        }
        self.buf.extend_from_slice(&scratch[..n]);
        Ok(true)
    }

    async fn read_exact_into(&mut self, mut out: &mut [u8]) -> io::Result<()> {
        while !out.is_empty() {
            if self.pos == self.buf.len() && !self.fill().await? {
                return Err(unexpected_eof());
            }
            let available = self.buf.len() - self.pos;
            let take = available.min(out.len());
            out[..take].copy_from_slice(&self.buf[self.pos..self.pos + take]);
            self.pos += take;
            out = &mut out[take..];
        }
        Ok(())
    }

    /// At most `max` bytes, at least one; `None` only on a clean EOF.
    async fn read_up_to(&mut self, max: usize) -> io::Result<Option<Vec<u8>>> {
        while self.pos == self.buf.len() {
            if !self.fill().await? {
                return Ok(None);
            }
        }
        let take = (self.buf.len() - self.pos).min(max.max(1));
        let out = self.buf[self.pos..self.pos + take].to_vec();
        self.pos += take;
        Ok(Some(out))
    }

    /// One CRLF-terminated line without the CRLF. A bare LF, an embedded CR or
    /// a line over `max` is an error, as in `readChunkLine`.
    async fn read_line(&mut self, max: usize) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            if self.pos == self.buf.len() && !self.fill().await? {
                return Err(unexpected_eof());
            }
            let byte = self.buf[self.pos];
            self.pos += 1;
            if byte == b'\n' {
                if line.last() != Some(&b'\r') {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "chunked line ends with bare LF",
                    ));
                }
                line.pop();
                if line.contains(&b'\r') {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid CR in chunked line",
                    ));
                }
                return Ok(line);
            }
            line.push(byte);
            if line.len() >= max {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "header line too long",
                ));
            }
        }
    }
}

#[cfg(test)]
#[path = "raw_tests.rs"]
mod raw_tests;
