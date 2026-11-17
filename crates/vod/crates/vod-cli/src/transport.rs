//! Go-compatible request targets and HTTP/1 framing for the dev binary.
//!
//! The library is byte-exact for the same `Request`; what differs is how the
//! two HTTP front ends turn bytes into one. net/http's HTTP/1 server and hyper
//! disagree on the request line, on the head, and on connection lifetime:
//!
//! * Go 1.26's `url.ParseRequestURI` is byte-oriented: it splits the target at
//!   the first `?` and keeps a literal `#` in the path (so
//!   `master.m3u8#frag` is Go's 400 `unidentified request "master.m3u8#frag"`),
//!   and it accepts raw non-ASCII bytes (Go's 404 `failed to open
//!   "caf\xff.mp4"`). hyper truncates at `#`, decodes nothing, and rejects
//!   bytes its URI grammar calls invalid.
//! * hyper caps a request target at 65534 bytes (`MAX_LEN` in the `http`
//!   crate) and its read buffer at ~400 KiB by default; net/http accepts a
//!   1 MiB head in total (`initialReadLimitSize` = 1 MiB + 4 KiB).
//! * hyper's default HTTP/1 server discards a half-closed connection, so a
//!   client that sends a request and immediately shuts down its write side
//!   gets no response. net/http always answers.
//! * net/http rejects a leading empty line before a request line (except one
//!   tolerance after a POST, below), requires `Host` on HTTP/1.1, answers
//!   `OPTIONS *` itself with a 200, and accepts more than 100 header lines.
//!   hyper skips any number of empty lines, has no `Host` rule, has no
//!   asterisk-form handler, and stops at 100 headers by default.
//!
//! [`GoTargetStream`] buffers each request head (bodies stream through), makes
//! it hyper-safe, and hands the result to the service over
//! [`Verdicts`] so the handler can reconstruct what Go would have seen:
//!
//! * The target is rewritten only when hyper would refuse it: the bytes hyper's
//!   URI grammar rejects are percent-encoded (`"`, `#`, `<`, `>`, `\`, `` ` ``
//!   and everything above 0x7f), and a target hyper still cannot carry (over
//!   65534 bytes, an absolute URI, asterisk-form, `CONNECT` authority-form) is
//!   replaced by `/`. The [`Verdict::Target`] then carries Go's exact path
//!   (percent-encoded the way the front end sends it) and Go's raw query
//!   bytes, which hyper cannot represent (a raw `#` or a non-UTF-8 byte).
//! * A request net/http refuses before any handler runs becomes
//!   [`Verdict::Reject`]; the service answers with Go's status and body and
//!   closes. Only a minimal synthetic request is sent to hyper, and the rest
//!   of the connection is swallowed: a refused request must not let hyper
//!   parse (and answer) bytes net/http would have dropped. `Expect` values
//!   other than `100-continue` are refused here with Go's 417.
//! * `OPTIONS *` becomes [`Verdict::OptionsStar`]: Go's `globalOptionsHandler`
//!   answers 200 with `Content-Length: 0` before the engine sees it, after
//!   reading up to 4 KiB of the body. The synthetic request keeps the body
//!   framing (and `Expect: 100-continue`), so the service's 4 KiB bound and
//!   the interim 100 are net/http's.
//! * A FIN in the middle of a request head is net/http's 400; a FIN between
//!   requests is a silent close.
//! * Headers are a byte map, not text: values may be obs-text, and a repeated
//!   name is kept in wire order with `Header.Get`'s first-value rule. A folded
//!   continuation is joined exactly as `textproto` joins it (one space, each
//!   line trimmed, the accumulated value never re-trimmed) before `Host`,
//!   framing and `Expect` are read from it.
//! * A chunked request's `Trailer` header goes through `fixTrailer`: naming
//!   `Content-Length`, `Trailer` or `Transfer-Encoding` (in any element of any
//!   `Trailer` value, folded included) is net/http's plain 400, answered after
//!   the `fixLength` checks and before the version and `Host` checks, so a bad
//!   key is never reported as 505 or as a missing `Host`. A non-chunked
//!   request keeps the header and is not an error (go.dev/issue/27197).
//! * The chunked body's framing is read by this stream, not by hyper, and
//!   re-emitted canonically (`size\r\n`, the data verbatim, the CRLF footer,
//!   then an empty trailer block). hyper's chunked parser and net/http's
//!   `internal/chunked.go` disagree on `5 ;ext`, a 17-digit size, a bare-LF
//!   line and a bare-LF chunk footer, and their trailer parsers disagree on a
//!   bare-LF block, an obs-fold and a space before the colon. Two parsers
//!   disagreeing about where a body ends is a request-smuggling shape: hyper
//!   would read the next request's head as trailer data while the verdict
//!   queue had already moved on, so the request after it got the wrong path
//!   and credentials. net/http's own limits are applied instead: a chunk-size
//!   line of at most 4096 bytes (CRLF included), one to sixteen hex digits
//!   (trailing OWS trimmed, extension cut at `;` first), 16 KiB of non-data
//!   overhead, and a trailer whose `\r\n\r\n` ends within 4096 bytes. A body
//!   net/http would fail ends the read side here: the reply is still written
//!   (with `Connection: close`, from the failed drain) and nothing after the
//!   body reaches hyper's parser.
//!
//! The service (main.rs) then completes the port of `response.finishRequest`:
//! an unread request body is drained up to `maxPostHandlerReadBytes` (256 KiB)
//! so a pipelined request is still answered, a larger body or a read error
//! answers `Connection: close`, and an unread `Expect: 100-continue` body is
//! never read (no interim 100, answer closes), all matching net/http.
//!
//! What is still different, and why it is recorded rather than fixed:
//!
//! * The pre-handler errors come from `fmt.Fprintf(c.rwc, ...)` in Go, i.e.
//!   without `Content-Length` and delimited by close. The port's response goes
//!   through hyper, which frames the body with a `Content-Length`. Status line
//!   (reason phrase included), `Date` absence, body and close behaviour match.
//! * When a body is refused for size (at/over the drain budget, an oversized
//!   `OPTIONS *` body), Go calls `closeWriteAndWait` (FIN, then a 500 ms wait)
//!   before closing; hyper closes the socket. The complete response is written
//!   in both cases, but a client that keeps sending may see a reset from the
//!   port where Go's FIN arrives first.
//! * `GET *` (asterisk-form on a method other than OPTIONS) reaches the engine
//!   with Go's path `*`; Go's `ServeMux` 400 for `*` does not apply, because
//!   the process uses the engine's handler directly.
//! * Header *count*: net/http has no count limit (only the 1 MiB byte limit).
//!   hyper allocates per-header scratch, so the port caps the count at
//!   [`MAX_HEADERS`] (512); a head under 1 MiB with more header lines is
//!   refused 431 where Go would accept it.
//! * A header value or name that net/http's `textproto` accepts but its server
//!   rejects is refused with Go's body (`invalid header name`), and its reason
//!   phrase carries the detail.
//! * `ReadHeaderTimeout`/`IdleTimeout`: the process configures neither. Go's
//!   `cmd/vod` sets 10s/60s; hyper's header timeout needs a timer, which this
//!   binary does not install, and hyper has no idle timeout. The byte budget
//!   above still bounds memory; only the time bound is missing.
//! * Trailer *fields* are validated but not forwarded to the handler. net/http
//!   merges them into `Request.Trailer` after the body is read; the library
//!   `Request` has no trailer view and the engine never reads one, so hyper is
//!   given the empty trailer block. A field net/http accepts with a space
//!   before the colon could not be spelled in hyper's `HeaderMap` anyway. A
//!   trailer net/http *rejects* is still rejected here.
//! * `internal/chunked.go`'s excess-overhead budget is ported, but hyper's own
//!   `CHUNKED_EXTENSIONS_LIMIT` is not reached: the transport drops extension
//!   text after validating the line, so only Go's 16 KiB rule applies.
//! * An absolute-form IP literal is not validated (`netip` parsing is not
//!   ported): `http://[not-an-ip]/x` is served here and refused 400 by Go.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// net/http's head budget: `Server.initialReadLimitSize` is
/// `DefaultMaxHeaderBytes` (1 MiB) plus 4 KiB of bufio slop. A request whose
/// head is larger is answered 431 and the connection is closed.
pub const GO_HEAD_LIMIT: usize = (1 << 20) + 4096;

/// hyper's hard request-target cap: `MAX_LEN` in the `http` crate is
/// `u16::MAX - 1`. Longer targets are sent to hyper as `/` and reconstructed
/// from the verdict.
pub const HYPER_TARGET_LIMIT: usize = (u16::MAX - 1) as usize;

/// hyper's per-request header scratch is a fixed allocation of this many slots
/// (~48 bytes each, so about 24 KiB at 512), while net/http has no count limit,
/// only the byte limit above. 512 is five times hyper's default 100 and covers
/// any realistic head without paying hyper's 16k-slot (768 KiB per request)
/// allocation; a head under 1 MiB with more than 512 header lines is refused
/// 431 where Go would accept it.
pub const MAX_HEADERS: usize = 512;

/// Largest head this front end sends to hyper: the client's head (at most
/// [`GO_HEAD_LIMIT`]) plus a rewritten target (at most [`HYPER_TARGET_LIMIT`]).
pub const MAX_HEAD_SIZE: usize = GO_HEAD_LIMIT + HYPER_TARGET_LIMIT;

/// net/http's `maxPostHandlerReadBytes`: how much of a request body a handler
/// may leave unread and still have the server consume it to keep the
/// connection alive. A larger body makes the response `Connection: close`.
pub const MAX_POST_HANDLER_READ_BYTES: u64 = 256 << 10;

/// `internal/chunked.go`'s `maxLineLength`, and the size of net/http's
/// connection `bufio.Reader`: a chunk-size line, terminator included, may not
/// be longer than this (`ErrLineTooLong`). The transport counts the whole
/// physical line, because `bufio.Reader.ReadSlice` fails once the delimiter
/// does not fit the buffer.
pub const GO_CHUNK_LINE_LIMIT: usize = 4096;

/// net/http's trailer bound. `readTrailer` peeks for a `\r\n\r\n` inside the
/// same 4096-byte `bufio.Reader` before it parses anything; a trailer whose
/// terminator does not end within that window is "http: suspiciously long
/// trailer after chunked body".
pub const GO_TRAILER_LIMIT: usize = 4096;

/// `internal/chunked.go`'s non-data budget: the running `excess` may not grow
/// past 16 KiB, or the body is "chunked encoding contains too much non-data".
/// Go spends 16 bytes of overhead per chunk plus twice the chunk's data.
const CHUNKED_EXCESS_LIMIT: i64 = 16 * 1024;

/// hyper's connection buffer must be able to hold that head before it parses.
pub const MAX_BUF_SIZE: usize = MAX_HEAD_SIZE + (1 << 16);

/// What the front end knows about one request that the parsed hyper request
/// cannot carry. One verdict is queued per request head handed to hyper, in
/// order; the service pops one per dispatched request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Verdict {
    /// hyper received the target bytes as sent; nothing to reconstruct.
    #[default]
    AsSent,
    /// hyper received an escaped or replaced target; this is what Go parsed.
    Target(Target),
    /// `OPTIONS *`: net/http answers before the engine runs.
    OptionsStar,
    /// net/http refused the request before any handler ran.
    Reject(Reject),
}

/// Go's request target, as `url.ParseRequestURI` sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The path as Go's `Request.URL.EscapedPath()` returns it: the bytes as
    /// sent, with the bytes hyper cannot carry percent-encoded. The engine
    /// percent-decodes it, exactly as it does for an unrewritten target.
    pub path: String,
    /// Go's `Request.URL.RawQuery`: the bytes after the first `?`, undecoded.
    pub query: Vec<u8>,
}

/// A request net/http refuses at the transport, with the status and body Go
/// writes for it (`net/http`'s `serve` error path).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    /// A plain error: bad request line, missing/multiple `Host`, bad
    /// `Content-Length`, an invalid header line or header value.
    BadRequest,
    /// `missing required Host header` (HTTP/1.1 without `Host`).
    MissingHost,
    /// `malformed Host header` (one `Host` that fails `ValidHostHeader`).
    MalformedHost,
    /// `invalid header name` (a name `textproto` tolerated, e.g. a space).
    InvalidHeaderName,
    /// A version net/http does not serve (`HTTP/0.9`, `HTTP/2.0`).
    HttpVersion,
    /// The head exceeded [`GO_HEAD_LIMIT`].
    TooLarge,
    /// A `Transfer-Encoding` other than exactly `chunked`.
    UnsupportedTransferEncoding,
    /// `Expect` named something other than `100-continue`: net/http's
    /// `sendExpectationFailed` answers 417, closes, and never runs a handler.
    ExpectationFailed,
}

impl Reject {
    /// The status code Go's error path writes.
    pub fn status(self) -> u16 {
        match self {
            Reject::BadRequest
            | Reject::MissingHost
            | Reject::MalformedHost
            | Reject::InvalidHeaderName => 400,
            Reject::HttpVersion => 505,
            Reject::TooLarge => 431,
            Reject::UnsupportedTransferEncoding => 501,
            Reject::ExpectationFailed => 417,
        }
    }

    /// The body Go writes after the head (no trailing newline).
    pub fn body(self) -> &'static [u8] {
        match self {
            Reject::BadRequest => b"400 Bad Request",
            Reject::MissingHost => b"400 Bad Request: missing required Host header",
            Reject::MalformedHost => b"400 Bad Request: malformed Host header",
            Reject::InvalidHeaderName => b"400 Bad Request: invalid header name",
            Reject::HttpVersion => b"505 HTTP Version Not Supported: unsupported protocol version",
            Reject::TooLarge => b"431 Request Header Fields Too Large",
            Reject::UnsupportedTransferEncoding => b"Unsupported transfer encoding",
            // `sendExpectationFailed` writes the status with no body at all.
            Reject::ExpectationFailed => b"",
        }
    }

    /// The `Content-Type` Go writes for this answer. `sendExpectationFailed`
    /// goes through `WriteHeader` with no handler header, so the 417 carries
    /// none (hyper adds `Content-Length: 0`); the transport errors are
    /// `text/plain`.
    pub fn content_type(self) -> Option<&'static str> {
        match self {
            Reject::ExpectationFailed => None,
            _ => Some("text/plain; charset=utf-8"),
        }
    }

    /// The reason phrase in Go's status line. net/http's early error path
    /// writes `HTTP/1.1 <code> <StatusText>[: <detail>]` straight to the
    /// socket, so the detail lives in the phrase (not only in the body):
    /// `400 Bad Request: missing required Host header`, `505 HTTP Version Not
    /// Supported: unsupported protocol version`. `sendExpectationFailed`
    /// (417) goes through the normal response writer and carries the plain
    /// phrase.
    pub fn reason(self) -> &'static [u8] {
        match self {
            Reject::BadRequest => b"Bad Request",
            Reject::MissingHost => b"Bad Request: missing required Host header",
            Reject::MalformedHost => b"Bad Request: malformed Host header",
            Reject::InvalidHeaderName => b"Bad Request: invalid header name",
            Reject::HttpVersion => b"HTTP Version Not Supported: unsupported protocol version",
            Reject::TooLarge => b"Request Header Fields Too Large",
            Reject::UnsupportedTransferEncoding => b"Not Implemented",
            Reject::ExpectationFailed => b"Expectation Failed",
        }
    }
}

/// The ordered hand-off from the stream to the service. Both live in the same
/// connection task, so the lock is uncontended; ordering is guaranteed because
/// a verdict is queued while the head is buffered, before any of its bytes are
/// returned to hyper.
#[derive(Clone, Default)]
pub struct Verdicts {
    inner: Arc<Mutex<VecDeque<Verdict>>>,
}

impl Verdicts {
    pub fn pop(&self) -> Option<Verdict> {
        let mut queue = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queue.pop_front()
    }

    fn push(&self, verdict: Verdict) {
        let mut queue = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queue.push_back(verdict);
    }
}

/// The header list exactly as `textproto` produced it (folded continuations
/// included) for each served request, in dispatch order.
///
/// hyper trims trailing OWS from a header value, so its parsed view cannot
/// carry the trailing space an empty continuation leaves in Go's value; the
/// service uses this list for the library `Request`, as Go's handler would.
/// Names are the bytes as sent (validated tokens); values are the folded bytes.
pub type HeaderLines = Vec<(Vec<u8>, Vec<u8>)>;

#[derive(Clone, Default)]
pub struct ExactHeaders {
    inner: Arc<Mutex<VecDeque<HeaderLines>>>,
}

impl ExactHeaders {
    /// The next served request's headers. A refused request pushes no entry,
    /// so the service only pops for `AsSent`/`Target` verdicts.
    pub fn pop(&self) -> Option<HeaderLines> {
        let mut queue = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queue.pop_front()
    }

    fn push(&self, headers: HeaderLines) {
        let mut queue = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queue.push_back(headers);
    }
}

/// Bytes that hyper's URI grammar rejects but Go's request-URI parser accepts.
///
/// The `http` crate's path scanner rejects `"`, `<`, `>`, `\` and `` ` `` (it
/// happens to accept `{`, `}`, `|`, `^` and `~`), truncates at `#`, and rejects
/// bytes above 0x7f that are not valid UTF-8. Escaping all of them keeps the
/// rewrite simple. Control bytes (including space and DEL) are deliberately
/// left alone: Go rejects those targets with 400 before hyper sees the head.
fn needs_escape(byte: u8) -> bool {
    matches!(byte, b'"' | b'#' | b'<' | b'>' | b'\\' | b'`' | 0x80..=0xff)
}

fn escape(byte: u8, out: &mut Vec<u8>) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push(b'%');
    out.push(HEX[(byte >> 4) as usize]);
    out.push(HEX[(byte & 0x0f) as usize]);
}

/// Every byte hyper refuses, escaped. Go splits the target at the first `?`;
/// `?` is never escaped here, so both halves round-trip through the engine's
/// decoding.
pub fn rewrite_target(target: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(target.len() + 8);
    for &byte in target {
        if needs_escape(byte) {
            escape(byte, &mut out);
        } else {
            out.push(byte);
        }
    }
    out
}

/// The path and query Go's `url.ParseRequestURI` derives from a target.
///
/// `authority_form` is Go's `justAuthority` handling for `CONNECT`, where the
/// target is parsed as `http://<target>` and therefore has no path of its own.
/// An invalid target (Go's `ParseRequestURI` error) has already been refused
/// by [`Head::request_line`]; this returns empty parts rather than panicking.
pub fn split_target(target: &[u8], authority_form: bool) -> (&[u8], &[u8]) {
    parse_target(target, authority_form).unwrap_or((b"", b""))
}

/// Go's `url.ParseRequestURI` for a request target, as far as the engine can
/// observe it: the path (`URL.Path`, still escaped) and the raw query
/// (`URL.RawQuery`).
///
/// None is Go's parse error: an empty target, an origin-form target with a
/// malformed percent escape, or a target that is neither a path nor an
/// absolute URI (Go's "invalid URI for request").
fn parse_target(target: &[u8], authority_form: bool) -> Option<(&[u8], &[u8])> {
    if target.is_empty() {
        return None;
    }
    if target == b"*" {
        return Some((target, b""));
    }
    let (rest, query) = match target.iter().position(|&byte| byte == b'?') {
        Some(at) => (&target[..at], &target[at + 1..]),
        None => (target, &b""[..]),
    };
    if rest.first() == Some(&b'/') {
        if !valid_percent_escapes(rest) {
            return None;
        }
        return Some((rest, query));
    }
    if authority_form {
        // Go prepends "http://" to a CONNECT target and then strips the
        // scheme: the authority runs to the first slash, and the rest is the
        // path (empty for the usual `host:port`).
        let (authority, path): (&[u8], &[u8]) = match rest.iter().position(|&byte| byte == b'/') {
            Some(at) => (&rest[..at], &rest[at..]),
            None => (rest, b""),
        };
        if !valid_authority(b"http", authority) || !valid_percent_escapes(path) {
            return None;
        }
        return Some((path, query));
    }
    let scheme_len = scheme(rest)?;
    let after = &rest[scheme_len + 1..];
    if !after.starts_with(b"/") {
        // A rootless absolute URI (`mailto:x`) is opaque in Go's URL: no path.
        return Some((b"", query));
    }
    if !after.starts_with(b"//") {
        // `scheme:/path`: Go marks the host omitted (`OmitHost`, issue 46059)
        // and the path is everything after the colon. It is not opaque.
        if !valid_percent_escapes(after) {
            return None;
        }
        return Some((after, query));
    }
    let authority = &after[2..];
    let (authority, path): (&[u8], &[u8]) = match authority.iter().position(|&byte| byte == b'/') {
        Some(at) => (&authority[..at], &authority[at..]),
        None => (authority, b""),
    };
    if !valid_authority(&rest[..scheme_len], authority) || !valid_percent_escapes(path) {
        return None;
    }
    Some((path, query))
}

/// Go's `parseAuthority`/`parseHost` for a request target: the userinfo
/// character set and escapes, the bracket structure, and the port. The
/// contents of an IP literal are not checked (`netip` parsing is not ported),
/// so `http://[not-an-ip]/x` is served here and refused 400 by net/http.
fn valid_authority(scheme: &[u8], authority: &[u8]) -> bool {
    let host_port = match authority.iter().rposition(|&byte| byte == b'@') {
        Some(at) => {
            let userinfo = &authority[..at];
            if !userinfo.iter().all(|&byte| is_userinfo_byte(byte))
                || !valid_percent_escapes(userinfo)
            {
                return false;
            }
            &authority[at + 1..]
        }
        None => authority,
    };
    if let Some(open) = host_port.iter().position(|&byte| byte == b'[') {
        if open != 0 {
            // Go: "invalid IP-literal".
            return false;
        }
        let Some(close) = host_port.iter().rposition(|&byte| byte == b']') else {
            return false;
        };
        return valid_optional_port(&host_port[close + 1..])
            && valid_percent_escapes(&host_port[..=close]);
    }
    // Go is strict (only the first colon may introduce a port) for http and
    // https, and lenient (the last colon) for every other scheme.
    let strict = scheme.eq_ignore_ascii_case(b"http") || scheme.eq_ignore_ascii_case(b"https");
    let colon = if strict {
        host_port.iter().position(|&byte| byte == b':')
    } else {
        host_port.iter().rposition(|&byte| byte == b':')
    };
    match colon {
        Some(colon) => {
            valid_optional_port(&host_port[colon..]) && valid_percent_escapes(&host_port[..colon])
        }
        None => valid_percent_escapes(host_port),
    }
}

/// Go's `validOptionalPort`: empty, or `:` followed by digits.
fn valid_optional_port(port: &[u8]) -> bool {
    match port {
        [] => true,
        [b':', digits @ ..] => digits.iter().all(|byte| byte.is_ascii_digit()),
        _ => false,
    }
}

/// Go's `validUserinfo`.
fn is_userinfo_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'-' | b'.'
                | b'_'
                | b':'
                | b'~'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b'='
                | b'%'
                | b'@'
        )
}

/// The length of a URL scheme at the front of `target`, if there is one.
/// Go's `getScheme`: the first byte must be a letter.
fn scheme(target: &[u8]) -> Option<usize> {
    let first = *target.first()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    for (index, &byte) in target.iter().enumerate() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'+' | b'-' | b'.' => {}
            b':' => return Some(index),
            _ => return None,
        }
    }
    None
}

fn is_tchar(byte: u8) -> bool {
    matches!(
        byte,
        b'!' | b'#'
            | b'$'
            | b'%'
            | b'&'
            | b'\''
            | b'*'
            | b'+'
            | b'-'
            | b'.'
            | b'^'
            | b'_'
            | b'`'
            | b'|'
            | b'~'
    ) || byte.is_ascii_alphanumeric()
}

fn is_ctl(byte: u8) -> bool {
    byte < 0x20 || byte == 0x7f
}

/// `transfer.go`'s `fixTrailer` reserved-key rule, from `httpx` so the binary
/// and an embedding server share one implementation: `Trailer:
/// Transfer-Encoding`, `Trailer` or `Content-Length` on a chunked request is
/// an error. The folded values are what net/http's MIME parser would hand the
/// server, so `Trailer: X,\r\n Content-Length` is caught like the one-line
/// spelling.
fn has_reserved_trailer_key(headers: &[(Vec<u8>, Vec<u8>)]) -> bool {
    vod::httpx::bad_trailer_key(
        headers
            .iter()
            .map(|(name, value)| (name.as_slice(), value.as_slice())),
    )
    .is_some()
}

/// Go's `httpguts`/`net/http` `hasToken` (`header.go`): `token` appears as a
/// whole value or between space, comma or tab boundaries, ASCII-folded.
pub fn has_token(value: &[u8], token: &[u8]) -> bool {
    if token.is_empty() || token.len() > value.len() {
        return false;
    }
    if value == token {
        return true;
    }
    for start in 0..=value.len() - token.len() {
        if start > 0 && !is_token_boundary(value[start - 1]) {
            continue;
        }
        let end = start + token.len();
        if end != value.len() && !is_token_boundary(value[end]) {
            continue;
        }
        if value[start..end].eq_ignore_ascii_case(token) {
            return true;
        }
    }
    false
}

/// Go's `isTokenBoundary`: space, comma or tab.
fn is_token_boundary(byte: u8) -> bool {
    matches!(byte, b' ' | b',' | b'\t')
}

/// `textproto`'s `validHeaderValueByte`: HTAB, printable ASCII and obs-text.
fn is_header_value_byte(byte: u8) -> bool {
    byte == b'\t' || (0x20..=0x7e).contains(&byte) || (0x80..=0xff).contains(&byte)
}

/// `httpguts.ValidHeaderFieldName`: a token.
fn is_header_name(name: &[u8]) -> bool {
    !name.is_empty() && name.iter().all(|&byte| is_tchar(byte))
}

/// `httpguts.ValidHostHeader`'s allowed bytes.
fn is_host_byte(byte: u8) -> bool {
    matches!(
        byte,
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
            | b']'
            | b'_'
            | b'~'
            | b'\''
    ) || byte.is_ascii_alphanumeric()
}

fn valid_host(value: &[u8]) -> bool {
    value.iter().all(|&byte| is_host_byte(byte))
}

/// Go's `url.unescape`: every `%` must be followed by two hex digits.
fn valid_percent_escapes(path: &[u8]) -> bool {
    let mut index = 0;
    while index < path.len() {
        if path[index] == b'%' {
            if index + 2 >= path.len()
                || !path[index + 1].is_ascii_hexdigit()
                || !path[index + 2].is_ascii_hexdigit()
            {
                return false;
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    true
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|byte| !matches!(byte, b' ' | b'\t'))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|byte| !matches!(byte, b' ' | b'\t'))
        .map_or(start, |end| end + 1);
    &bytes[start..end]
}

/// The request head being validated. Header names and values are kept as sent
/// (values trimmed the way `textproto` trims them) so the head can be rebuilt
/// without hyper's grammar seeing anything net/http would have refused.
/// Go's request protocol version, as far as the transport needs it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Version {
    /// HTTP/1.x; the value is Go's `ProtoMinor`.
    Http1(u8),
    /// The h2c preface (`PRI * HTTP/2.0`), which net/http's HTTP/1 server
    /// lets through to the handler. hyper cannot parse the version, so it is
    /// carried as HTTP/1.1.
    Http2Pri,
    /// A version net/http does not serve; the value is `ProtoMajor`.
    Unsupported(u8),
}

#[derive(Default)]
struct Head {
    /// Head bytes consumed so far, for [`GO_HEAD_LIMIT`]. The bytes
    /// themselves are not kept: the parsed method/target/headers are.
    bytes: usize,
    started: bool,
    method: Vec<u8>,
    target: Vec<u8>,
    version: Option<Version>,
    /// Every header line as `textproto` produced it: the name as sent, the
    /// value trimmed and with folded continuations already joined. Nothing
    /// else is cached here: `Host`, framing and `Expect` are derived from this
    /// list in [`plan`], after folding, so a continuation cannot leave a
    /// stale copy behind.
    headers: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Head {
    /// Parse the request line. False means Go's request-line parse fails.
    fn request_line(&mut self, line: &[u8]) -> bool {
        let Some(first) = line.iter().position(|&byte| byte == b' ') else {
            return false;
        };
        let rest = &line[first + 1..];
        let Some(second) = rest.iter().position(|&byte| byte == b' ') else {
            return false;
        };
        let (method, target, proto) = (&line[..first], &rest[..second], &rest[second + 1..]);
        if !is_header_name(method) {
            // Go's validMethod is the same token grammar.
            return false;
        }
        let version = match proto {
            [b'H', b'T', b'T', b'P', b'/', major, b'.', minor]
                if major.is_ascii_digit() && minor.is_ascii_digit() =>
            {
                if *major == b'1' {
                    Version::Http1(minor - b'0')
                } else if *major == b'2' && *minor == b'0' && method == b"PRI" && target == b"*" {
                    Version::Http2Pri
                } else {
                    Version::Unsupported(major - b'0')
                }
            }
            _ => return false,
        };
        // Go's url.ParseRequestURI: control bytes fail first, then the URI
        // grammar (a path with a bad escape, or no path or scheme at all).
        if target.iter().any(|&byte| is_ctl(byte)) {
            return false;
        }
        if parse_target(target, method == b"CONNECT").is_none() {
            return false;
        }
        self.method = method.to_vec();
        self.target = target.to_vec();
        self.version = Some(version);
        true
    }

    /// One header line (folded continuations included). An error is the
    /// `Reject` net/http answers.
    fn header_line(&mut self, line: &[u8]) -> Result<(), Reject> {
        if matches!(line.first(), Some(b' ' | b'\t')) {
            // Obs-fold: textproto joins the trimmed lines with one space, then
            // `TrimLeft`s the value as a whole. The accumulated value is never
            // re-trimmed, so two whitespace-only continuations leave two
            // trailing spaces; while the value is still empty the separator
            // counts as leading whitespace and disappears.
            let Some((_, value)) = self.headers.last_mut() else {
                // "malformed MIME header initial line".
                return Err(Reject::BadRequest);
            };
            let continuation = trim_ascii(line);
            if value.is_empty() {
                *value = continuation.to_vec();
            } else {
                let mut folded = value.clone();
                folded.push(b' ');
                folded.extend_from_slice(continuation);
                *value = folded;
            }
            return Ok(());
        }
        let Some(colon) = line.iter().position(|&byte| byte == b':') else {
            return Err(Reject::BadRequest);
        };
        let name = &line[..colon];
        // textproto tolerates a space before the colon; any other non-token
        // byte is a malformed line (a plain 400, not the later name check).
        if name.is_empty() || name.iter().any(|&byte| !is_tchar(byte) && byte != b' ') {
            return Err(Reject::BadRequest);
        }
        let value = trim_ascii(&line[colon + 1..]);
        if !value.iter().all(|&byte| is_header_value_byte(byte)) {
            return Err(Reject::BadRequest);
        }
        self.headers.push((name.to_vec(), value.to_vec()));
        Ok(())
    }
    /// Every value of `name` (case-insensitive), in wire order, with folded
    /// continuations already joined.
    fn values<'a>(&'a self, name: &'a [u8]) -> impl Iterator<Item = &'a [u8]> + 'a {
        self.headers
            .iter()
            .filter(move |(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_slice())
    }
}

/// How the request body is framed; both this front end and hyper must agree,
/// or the next request line could be found inside a body.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Framing {
    Length(u64),
    Chunked,
}

/// What to hand hyper and the service for one validated head.
struct Plan {
    verdict: Verdict,
    target: Vec<u8>,
    version: &'static [u8],
    framing: Framing,
    /// HTTP/1.0 ignores `Transfer-Encoding` entirely (Go deletes the header).
    drop_transfer_encoding: bool,
    /// Chunked framing wins over `Content-Length` (RFC 9112), and Go deletes
    /// the header. hyper would otherwise see both and disable keep-alive as a
    /// smuggling guard, closing a connection net/http keeps.
    drop_content_length: bool,
    options_star: bool,
    /// net/http wraps the body in `expectContinueReader` (`expectsContinue()
    /// && ProtoAtLeast(1,1) && ContentLength != 0`), so a read sends the
    /// interim 100. The synthetic `OPTIONS *` request carries the header for
    /// hyper to send it too.
    expect_continue: bool,
    /// `isH2Upgrade` (PRI * HTTP/2.0 with no headers): net/http marks it
    /// `Close` and replies before closing.
    force_close: bool,
    keep_alive: bool,
}

/// Validate a complete head the way `conn.readRequest` does, in its order:
/// `Host` count, `readTransfer` (`parseTransferEncoding` then `fixLength`),
/// the HTTP version, the `Host` requirement, `Host` bytes, header names, and
/// finally net/http's `Expect` rule from `serve`.
fn plan(head: &Head) -> Result<Plan, Reject> {
    let Some(version) = head.version else {
        return Err(Reject::BadRequest);
    };
    // Every view of a header is derived here, from the post-fold list, so an
    // obs-folded `Host`, `Content-Length`, `Transfer-Encoding` or `Expect` is
    // seen with the value net/http's MIME parser would hand the server.
    let values = |name: &'static [u8]| head.values(name).collect::<Vec<_>>();
    let host_values = values(b"host");
    if host_values.len() > 1 {
        // net/http's readRequest: "too many Host headers" (a plain error).
        return Err(Reject::BadRequest);
    }
    // readTransfer: parseTransferEncoding() runs before fixLength(), and both
    // run before serve() checks the protocol version. A bad Content-Length with
    // HTTP/2.0 is therefore readTransfer's plain 400, not 505.
    let transfer_encodings = values(b"transfer-encoding");
    let chunked = !transfer_encodings.is_empty();
    let mut ignore_transfer_encoding = false;
    // Issue 12785: HTTP/1.0 (and older) requests ignore Transfer-Encoding.
    if chunked && (version == Version::Http1(0) || version == Version::Unsupported(0)) {
        ignore_transfer_encoding = true;
    } else if chunked {
        // parseTransferEncoding: exactly one header whose whole value is
        // "chunked"; anything else is 501, as nginx does.
        let valid =
            transfer_encodings.len() == 1 && transfer_encodings[0].eq_ignore_ascii_case(b"chunked");
        if !valid {
            return Err(Reject::UnsupportedTransferEncoding);
        }
    }
    // fixLength: duplicate Content-Length values must agree, and the value
    // must be Go's decimal 63-bit integer. It validates the header even when
    // chunked (which then wins and deletes it), so this runs before the
    // version check.
    let content_lengths = values(b"content-length");
    let mut length = 0u64;
    if let Some(first) = content_lengths.first() {
        if content_lengths
            .iter()
            .any(|value| trim_ascii(value) != trim_ascii(first))
        {
            return Err(Reject::BadRequest);
        }
        let value = trim_ascii(first);
        if value.is_empty() || !value.iter().all(|byte| byte.is_ascii_digit()) {
            return Err(Reject::BadRequest);
        }
        let text = std::str::from_utf8(value).map_err(|_| Reject::BadRequest)?;
        length = text.parse::<u64>().map_err(|_| Reject::BadRequest)?;
        if length > i64::MAX as u64 {
            return Err(Reject::BadRequest);
        }
    }
    // fixTrailer: a chunked request may not name a reserved field in its
    // `Trailer` header. net/http runs this after fixLength and before serve's
    // version and `Host` checks, so `HTTP/2.0` with a bad key is readTransfer's
    // 400 (not 505) and a missing `Host` does not win either. A non-chunked
    // request keeps the header and is not an error (go.dev/issue/27197), which
    // is also why the HTTP/1.0 ignore rule above skips this check.
    if chunked && !ignore_transfer_encoding && has_reserved_trailer_key(&head.headers) {
        return Err(Reject::BadRequest);
    }
    if matches!(version, Version::Unsupported(_)) {
        return Err(Reject::HttpVersion);
    }
    // net/http's isH2Upgrade: exactly the preface, with no headers at all. It
    // is exempt from the Host requirement and closes after the reply.
    let h2_upgrade = version == Version::Http2Pri && head.headers.is_empty();
    let http_11 =
        matches!(version, Version::Http1(minor) if minor >= 1) || version == Version::Http2Pri;
    if http_11 && head.method != b"CONNECT" && !h2_upgrade && host_values.is_empty() {
        return Err(Reject::MissingHost);
    }
    if let Some(host) = host_values.first() {
        // No trimming: net/http validates the MIME value as-is, and a folded
        // empty continuation can leave a trailing space that makes it invalid.
        if !valid_host(host) {
            return Err(Reject::MalformedHost);
        }
    }
    for (name, _) in &head.headers {
        // textproto let a space through; the server's ValidHeaderFieldName
        // check is what turns it into this error.
        if !is_header_name(name) {
            return Err(Reject::InvalidHeaderName);
        }
    }
    // serve()'s Expect rule: `100-continue` is handled here as a connection
    // lifetime decision (the service adds `Connection: close` and does not
    // drain, like net/http's expectContinueReader); any other non-empty
    // expectation is 417 before a handler runs and closes the connection.
    // `Header.get` (first value only) is what Go looks at.
    let expect = values(b"expect").first().copied().unwrap_or_default();
    if !has_token(expect, b"100-continue") && !expect.is_empty() {
        return Err(Reject::ExpectationFailed);
    }
    // shouldClose (shouldClose runs before readTransfer in readRequest). Go's
    // `wantsHttp10KeepAlive` looks only at the FIRST Connection value, while
    // `shouldClose` scans every value for "close"/"keep-alive"; a token is a
    // comma-separated element, not a whitespace-separated word.
    let connection_values = values(b"connection");
    let mut close = false;
    let mut first_keep_alive = false;
    for (index, value) in connection_values.iter().enumerate() {
        for token in value.split(|&byte| byte == b',') {
            let token = trim_ascii(token);
            if token.eq_ignore_ascii_case(b"close") {
                close = true;
            } else if index == 0 && token.eq_ignore_ascii_case(b"keep-alive") {
                first_keep_alive = true;
            }
        }
    }
    let keep_alive = if version == Version::Http1(0) {
        // HTTP/1.0 closes unless the first Connection value asked to keep it.
        !close && first_keep_alive
    } else if version == Version::Unsupported(0) {
        // shouldClose: major < 1 always closes.
        false
    } else {
        !close
    };

    // Everything net/http accepts. Work out what hyper can receive.
    let asterisk = head.target == b"*";
    let authority_form = head.method == b"CONNECT" && head.target.first() != Some(&b'/');
    let origin_form = head.target.first() == Some(&b'/');
    let mut verdict = Verdict::AsSent;
    let mut options_star = false;
    let wire_target;
    if asterisk && head.method == b"OPTIONS" {
        verdict = Verdict::OptionsStar;
        options_star = true;
        wire_target = b"/".to_vec();
    } else if authority_form {
        // CONNECT authority-form: Go parses the target as http://<target>, so
        // it has no path of its own. hyper refuses the form outright.
        let (path, query) = split_target(&head.target, true);
        verdict = Verdict::Target(Target {
            path: String::from_utf8(rewrite_target(path)).expect("rewrite_target is ASCII"),
            query: query.to_vec(),
        });
        wire_target = b"/".to_vec();
    } else if asterisk || !origin_form {
        // Asterisk-form and absolute-form: hyper's path component is not what
        // Go's `EscapedPath` holds (and hyper truncates/refuses these), so
        // reconstruct both parts from Go's parse.
        let (path, query) = split_target(&head.target, false);
        verdict = Verdict::Target(Target {
            path: String::from_utf8(rewrite_target(path)).expect("rewrite_target is ASCII"),
            query: query.to_vec(),
        });
        wire_target = b"/".to_vec();
    } else if head.target.iter().any(|&byte| needs_escape(byte))
        || head.target.len() > HYPER_TARGET_LIMIT
    {
        let (path, query) = split_target(&head.target, false);
        let escaped = rewrite_target(path);
        verdict = Verdict::Target(Target {
            path: String::from_utf8(escaped).expect("rewrite_target is ASCII"),
            query: query.to_vec(),
        });
        let full = rewrite_target(&head.target);
        wire_target = if full.len() <= HYPER_TARGET_LIMIT {
            full
        } else {
            b"/".to_vec()
        };
    } else {
        wire_target = head.target.clone();
    }

    let framing = if chunked && !ignore_transfer_encoding {
        Framing::Chunked
    } else {
        Framing::Length(length)
    };
    // net/http wraps the body only for `ProtoAtLeast(1,1) && ContentLength !=
    // 0`; chunked has ContentLength -1 and counts as a body.
    let expect_continue =
        has_token(expect, b"100-continue") && !matches!(framing, Framing::Length(0)) && http_11;
    Ok(Plan {
        verdict,
        target: wire_target,
        version: if version == Version::Http1(0) {
            b"HTTP/1.0"
        } else {
            b"HTTP/1.1"
        },
        framing,
        drop_transfer_encoding: ignore_transfer_encoding,
        drop_content_length: chunked && !ignore_transfer_encoding,
        options_star,
        expect_continue,
        force_close: h2_upgrade,
        keep_alive,
    })
}

fn build_head(head: &Head, plan: &Plan) -> Vec<u8> {
    let mut out = Vec::with_capacity(head.bytes + 16);
    out.extend_from_slice(&head.method);
    out.push(b' ');
    out.extend_from_slice(&plan.target);
    out.push(b' ');
    out.extend_from_slice(plan.version);
    out.extend_from_slice(b"\r\n");
    for (name, value) in &head.headers {
        if plan.drop_transfer_encoding && name.eq_ignore_ascii_case(b"transfer-encoding") {
            continue;
        }
        if plan.drop_content_length && name.eq_ignore_ascii_case(b"content-length") {
            continue;
        }
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(value);
        out.extend_from_slice(b"\r\n");
    }
    if plan.force_close {
        out.extend_from_slice(b"Connection: close\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out
}

/// The minimal request handed to hyper in place of one net/http refused. The
/// service answers from the verdict and hyper closes on the response.
const SYNTHETIC_REJECT: &[u8] = b"GET / HTTP/1.1\r\nHost: vod\r\nConnection: close\r\n\r\n";

/// The same stand-in for an HTTP/1.0 client. net/http's transport errors are
/// hardcoded to `HTTP/1.1`, but its `sendExpectationFailed` goes through
/// `writeStatusLine`, which mirrors the request's version (`HTTP/1.0` here).
const SYNTHETIC_REJECT_10: &[u8] = b"GET / HTTP/1.0\r\nHost: vod\r\nConnection: close\r\n\r\n";

/// Build the stand-in for `OPTIONS *`, keeping the client's connection
/// lifetime and body framing. net/http's `globalOptionsHandler` reads up to
/// 4 KiB of the body before answering, so the stand-in must carry the body for
/// the service to read (and `Expect: 100-continue` so hyper still sends the
/// interim response when the handler reads).
fn synthetic_options(plan: &Plan) -> Vec<u8> {
    let mut out = Vec::from(&b"GET / "[..]);
    out.extend_from_slice(plan.version);
    out.extend_from_slice(b"\r\nHost: vod\r\n");
    match plan.framing {
        Framing::Length(0) => {}
        Framing::Length(length) => {
            out.extend_from_slice(format!("Content-Length: {length}\r\n").as_bytes());
        }
        Framing::Chunked => out.extend_from_slice(b"Transfer-Encoding: chunked\r\n"),
    }
    if plan.expect_continue {
        out.extend_from_slice(b"Expect: 100-continue\r\n");
    }
    if !plan.keep_alive {
        out.extend_from_slice(b"Connection: close\r\n");
    } else if plan.version == b"HTTP/1.0" {
        out.extend_from_slice(b"Connection: keep-alive\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Buffering one request head.
    Head,
    /// `content_length` body bytes follow.
    Body(u64),
    /// A chunk-size line.
    ChunkSize,
    /// One chunk's data; followed by a CRLF.
    ChunkData(u64),
    /// The two bytes after a chunk's data, which must be exactly CRLF.
    ChunkEnd,
    /// Trailer lines, until net/http's terminator (`\r\n`, or the first
    /// `\r\n\r\n` inside [`GO_TRAILER_LIMIT`]).
    Trailers,
    /// The chunked framing failed the way `internal/chunked.go` fails it.
    /// net/http answers the request that is already in the handler and closes
    /// the connection; nothing after the body may be parsed as a request.
    Poisoned,
    /// A request was refused: swallow the rest of the connection.
    Rejecting,
}

/// A connection whose request heads are made hyper-safe and whose rejected
/// requests are answered by the service. Bodies stream through unchanged; the
/// state tracker only needs to know where the next head begins.
pub struct GoTargetStream<S> {
    inner: S,
    phase: Phase,
    verdicts: Verdicts,
    exact_headers: ExactHeaders,
    /// The request line being accumulated (also the current chunk-size line
    /// and, while [`Phase::ChunkEnd`], the two footer bytes).
    line: Vec<u8>,
    /// Trailer bytes since the terminating chunk's size line, until net/http's
    /// terminator (bounded by [`GO_TRAILER_LIMIT`]).
    trailer: Vec<u8>,
    /// How much of `\r\n\r\n` the end of [`GoTargetStream::trailer`] currently
    /// matches, for net/http's `seeUpcomingDoubleCRLF` guard. Kept as state so
    /// the guard is one byte of work per input byte; Go's own loop is linear
    /// for the same reason (`bytes.HasSuffix` compares four bytes).
    trailer_guard: u8,
    /// `internal/chunked.go`'s running non-data overhead for this body.
    chunk_excess: i64,
    head: Head,
    /// Bytes Go would discard before the next request line: only after a POST,
    /// and at most four CR/LF bytes (net/http's `numLeadingCRorLF` tolerance).
    skip_leading: usize,
    last_method: Vec<u8>,
    /// Rewritten bytes waiting to be handed to hyper.
    out: Vec<u8>,
    out_pos: usize,
    /// The last socket write error, so a response body released by hyper after
    /// a failed write can log Go's Warn line (Go `w.Write` returns the error
    /// synchronously; hyper writes after the service returns).
    write_error: Option<Arc<Mutex<Option<String>>>>,
}

impl<S> GoTargetStream<S> {
    pub fn new(inner: S, verdicts: Verdicts, exact_headers: ExactHeaders) -> GoTargetStream<S> {
        GoTargetStream {
            inner,
            phase: Phase::Head,
            verdicts,
            exact_headers,
            line: Vec::new(),
            trailer: Vec::new(),
            trailer_guard: 0,
            chunk_excess: 0,
            head: Head::default(),
            skip_leading: 0,
            last_method: Vec::new(),
            out: Vec::new(),
            out_pos: 0,
            write_error: None,
        }
    }

    /// Record this connection's socket write errors into `cell`, so the body
    /// that hyper releases after a failed write can report Go's Warn line.
    /// Every response clears the cell before it is written.
    pub fn record_write_errors(mut self, cell: Arc<Mutex<Option<String>>>) -> Self {
        self.write_error = Some(cell);
        self
    }

    fn emit(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }

    /// Drop the trailer buffer and its guard state together, so a later
    /// request cannot see a stale `\r\n\r\n` match.
    fn clear_trailer(&mut self) {
        self.trailer.clear();
        self.trailer_guard = 0;
    }

    fn start_request(&mut self) {
        self.phase = Phase::Head;
        self.line.clear();
        self.clear_trailer();
        self.chunk_excess = 0;
        self.head = Head::default();
        self.skip_leading = if self.last_method == b"POST" { 4 } else { 0 };
    }

    /// The chunked framing is one net/http refuses. The request in the handler
    /// is still answered: during `finishRequest`'s drain, or when the response
    /// header is written, net/http sees the read error, answers with
    /// `Connection: close` and stops reading the connection. Ending the read
    /// side here reproduces that exactly — hyper's body read fails, the service
    /// adds `Connection: close`, and the remaining bytes never reach hyper's
    /// request parser, so no verdict or exact-header entry can drift.
    fn poison(&mut self) {
        self.phase = Phase::Poisoned;
        self.line.clear();
        self.clear_trailer();
    }

    /// Answer one refused request and stop reading this connection.
    fn reject(&mut self, reject: Reject) {
        self.verdicts.push(Verdict::Reject(reject));
        // A 417 is written by the normal response path, so its status line
        // mirrors the request version; the transport errors are always 1.1.
        let synthetic = if reject == Reject::ExpectationFailed
            && self.head.version == Some(Version::Http1(0))
        {
            SYNTHETIC_REJECT_10
        } else {
            SYNTHETIC_REJECT
        };
        self.emit(synthetic);
        self.phase = Phase::Rejecting;
        self.line.clear();
    }

    /// The client closed its write side. net/http answers 400 when the head is
    /// incomplete (`io.ErrUnexpectedEOF` after a request line, or a malformed
    /// request line) and stays silent at a request boundary. A FIN inside a
    /// body or its framing is not a head: the read simply ends, and hyper's
    /// body error makes the service close like net/http's drain does. Returns
    /// true when a refusal was queued.
    fn end_of_input(&mut self) -> bool {
        if self.phase == Phase::Head && (self.head.started || !self.line.is_empty()) {
            self.reject(Reject::BadRequest);
            true
        } else {
            false
        }
    }

    fn complete_head(&mut self) {
        let head = std::mem::take(&mut self.head);
        let plan = match plan(&head) {
            Ok(plan) => plan,
            Err(reject) => {
                // Keep the parsed head so `reject` can mirror its version in a
                // 417's status line (`sendExpectationFailed` uses the normal
                // response path, unlike the transport errors).
                self.head = head;
                self.reject(reject);
                return;
            }
        };
        if plan.options_star {
            // net/http's globalOptionsHandler reads the OPTIONS body itself,
            // so the stand-in carries the same framing and the bytes are
            // forwarded; the service applies the 4 KiB handler bound.
            self.emit(&synthetic_options(&plan));
        } else {
            self.emit(&build_head(&head, &plan));
            // hyper trims trailing OWS from header values; keep Go's exact
            // folded bytes for the library request (the Authorizer sees them).
            self.exact_headers.push(head.headers);
        }
        self.verdicts.push(plan.verdict);
        self.last_method = head.method;
        self.phase = match plan.framing {
            Framing::Chunked => Phase::ChunkSize,
            Framing::Length(0) => {
                self.start_request();
                return;
            }
            Framing::Length(length) => Phase::Body(length),
        };
    }

    /// One complete line (with its terminator) was accumulated for the head.
    fn finish_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        let content = if line.ends_with(b"\r\n") {
            &line[..line.len() - 2]
        } else if line.ends_with(b"\n") {
            &line[..line.len() - 1]
        } else {
            &line[..]
        };
        if !self.head.started {
            if content.is_empty() {
                // net/http rejects leading empty lines; only the
                // POST tolerance in `byte` drops any.
                self.reject(Reject::BadRequest);
                return;
            }
            if !self.head.request_line(content) {
                self.reject(Reject::BadRequest);
                return;
            }
            self.head.started = true;
            self.head.bytes += line.len();
        } else if content.is_empty() {
            // The terminating empty line is part of Go's head budget.
            self.head.bytes += line.len();
            if self.head.bytes > GO_HEAD_LIMIT {
                self.reject(Reject::TooLarge);
            } else {
                self.complete_head();
            }
        } else {
            self.head.bytes += line.len();
            if let Err(reject) = self.head.header_line(content) {
                self.reject(reject);
                return;
            }
            if self.head.bytes > GO_HEAD_LIMIT {
                self.reject(Reject::TooLarge);
            }
        }
    }

    /// One complete chunk-size line (terminator included), read exactly as
    /// `internal/chunked.go`'s `readChunkLine` reads it, then re-emitted in
    /// canonical form.
    ///
    /// Reframing matters: hyper's chunked parser is not net/http's. It accepts
    /// `5 ;ext` (linear whitespace before an extension), a bare LF terminator,
    /// and a 17-digit size that still fits a `u64`; Go refuses all three. Left
    /// raw, the two parsers would disagree about where the body ends, which
    /// desynchronises hyper's requests from the verdict queue. The transport
    /// therefore owns the framing: it validates the client's line with Go's
    /// rules and hands hyper only `size\r\n`.
    fn finish_chunk_size(&mut self) {
        let line = std::mem::take(&mut self.line);
        // A chunked line must end in CRLF and carry no other CR: RFC 9112
        // errata 7633 (a bare LF is not a chunk terminator).
        let Some(content) = line.strip_suffix(b"\r\n") else {
            return self.poison();
        };
        if content.contains(&b'\r') || line.len() > GO_CHUNK_LINE_LIMIT {
            return self.poison();
        }
        // `trimTrailingWhitespace` runs before the extension is cut, so
        // `5 ;x` leaves "5 " for the hex parser and fails, as in Go.
        let trimmed = trim_ascii_end(content);
        let digits = trimmed
            .split(|&byte| byte == b';')
            .next()
            .unwrap_or_default();
        let Some(size) = parse_hex_chunk(digits) else {
            return self.poison();
        };
        // `chunkedReader.beginChunk`: 16 bytes of overhead per chunk plus
        // twice its data are free; the rest accumulates, and past 16 KiB the
        // sender is not streaming but padding.
        self.chunk_excess = self
            .chunk_excess
            .saturating_add(line.len() as i64)
            .saturating_sub(16)
            .saturating_sub(2i64.saturating_mul(i64::try_from(size).unwrap_or(i64::MAX)))
            .max(0);
        if self.chunk_excess > CHUNKED_EXCESS_LIMIT {
            return self.poison();
        }
        self.emit(format!("{size:x}\r\n").as_bytes());
        if size == 0 {
            self.clear_trailer();
            self.phase = Phase::Trailers;
        } else {
            self.phase = Phase::ChunkData(size);
        }
    }

    /// One byte of the trailer block, parsed with net/http's rules
    /// (`transfer.go`'s `readTrailer`).
    ///
    /// Two different boundaries are involved. `seeUpcomingDoubleCRLF` is only a
    /// DoS guard: a `\r\n\r\n` must end within the 4096-byte read buffer before
    /// Go parses anything (the match may belong to a pipelined request's head).
    /// The field block itself ends at the first *blank line*, which may be a
    /// bare LF, exactly as `textproto` reads it.
    fn trailer_byte(&mut self, byte: u8) {
        self.trailer.push(byte);
        if self.trailer.len() < 2 {
            return;
        }
        // `readTrailer` peeks two bytes first: CRLF is the empty trailer, and
        // exactly two bytes are consumed. (A following CRLF is therefore the
        // next request's empty line, which net/http answers 400 — or skips
        // after a POST, by the tolerance in `byte`.)
        if self.trailer.len() == 2 && self.trailer == b"\r\n" {
            return self.finish_trailer(2);
        }
        // The guard, before any parsing. It also bounds the buffer.
        if !advance_double_crlf(&mut self.trailer_guard, byte) {
            if self.trailer.len() >= GO_TRAILER_LIMIT {
                self.poison();
            }
            return;
        }
        // The guard's own match is a blank line, so the field block always ends
        // at or before it.
        match trailer_fields_end(&self.trailer) {
            Some(end) if valid_trailer_fields(&self.trailer[..end]) => {
                self.finish_trailer(end);
            }
            _ => self.poison(),
        }
    }

    /// The trailer was parsed and accepted; `consumed` bytes of
    /// [`GoTargetStream::trailer`] are its field lines and blank line.
    ///
    /// net/http merges the fields into `Request.Trailer`, which the library
    /// `Request` does not carry and hyper cannot represent as textproto accepts
    /// them (a space before the colon, an obs-fold), so the reframed block is
    /// the empty one. Framing is what has to agree: the chunked body ends here,
    /// and the bytes after it are the next request. Those bytes may already be
    /// buffered, because the guard looks past the trailer, so they are replayed
    /// through the state machine rather than dropped.
    fn finish_trailer(&mut self, consumed: usize) {
        let leftover = self.trailer.split_off(consumed);
        self.clear_trailer();
        self.emit(b"\r\n");
        self.start_request();
        for byte in leftover {
            self.byte(byte);
        }
    }

    /// Feed one input byte.
    fn byte(&mut self, byte: u8) {
        match self.phase {
            Phase::Rejecting | Phase::Poisoned => {}
            Phase::Body(remaining) => {
                self.emit(&[byte]);
                self.phase = if remaining > 1 {
                    Phase::Body(remaining - 1)
                } else {
                    self.start_request();
                    Phase::Head
                };
            }
            Phase::ChunkData(remaining) => {
                self.emit(&[byte]);
                self.phase = if remaining > 1 {
                    Phase::ChunkData(remaining - 1)
                } else {
                    Phase::ChunkEnd
                };
            }
            Phase::ChunkEnd => {
                // `chunkedReader.Read` reads two bytes with `io.ReadFull` and
                // requires "\r\n"; a bare LF is "malformed chunked encoding".
                self.line.push(byte);
                if self.line.len() == 2 {
                    let footer = std::mem::take(&mut self.line);
                    if footer == b"\r\n" {
                        self.emit(&footer);
                        self.phase = Phase::ChunkSize;
                    } else {
                        self.poison();
                    }
                }
            }
            Phase::Trailers => self.trailer_byte(byte),
            Phase::ChunkSize => {
                self.line.push(byte);
                if byte == b'\n' {
                    self.finish_chunk_size();
                } else if self.line.len() > GO_CHUNK_LINE_LIMIT {
                    // `bufio.Reader.ReadSlice` cannot see a longer line
                    // (`ErrLineTooLong`); stop buffering without a bound.
                    self.poison();
                }
            }
            Phase::Head => {
                if !self.head.started
                    && self.line.is_empty()
                    && self.skip_leading > 0
                    && (byte == b'\r' || byte == b'\n')
                {
                    // net/http's POST tolerance: discard up to four leading
                    // CR/LF bytes before the next request line.
                    self.skip_leading -= 1;
                    return;
                }
                self.line.push(byte);
                if byte == b'\n' {
                    self.finish_line();
                } else if self.head.bytes + self.line.len() > GO_HEAD_LIMIT {
                    // Too large even before the line ends: stop buffering.
                    self.reject(Reject::TooLarge);
                }
            }
        }
    }

    fn pending(&self) -> &[u8] {
        &self.out[self.out_pos..]
    }

    fn consume(&mut self, n: usize) {
        self.out_pos += n;
        if self.out_pos == self.out.len() {
            self.out.clear();
            self.out_pos = 0;
        } else if self.out_pos > 64 << 10 {
            self.out.drain(..self.out_pos);
            self.out_pos = 0;
        }
    }
}

/// Go's `parseHexUint` after `readChunkLine` trimmed the line and cut the
/// extension: one to sixteen hex digits, no sign and no `0x` prefix.
///
/// The 17-digit rule is Go's `if i == 16 { "http chunk length too large" }`;
/// `00000000000000005` is refused there and would otherwise be a valid 5.
fn parse_hex_chunk(digits: &[u8]) -> Option<u64> {
    if digits.is_empty() || digits.len() > 16 {
        return None;
    }
    let mut size = 0u64;
    for &byte in digits {
        let digit = (byte as char).to_digit(16)?;
        size = size * 16 + u64::from(digit);
    }
    Some(size)
}

/// Go's `trimTrailingWhitespace`: trailing SP and HTAB only.
fn trim_ascii_end(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|byte| !matches!(byte, b' ' | b'\t'))
        .map_or(0, |end| end + 1);
    &bytes[..end]
}

/// One byte of net/http's `seeUpcomingDoubleCRLF` guard, as KMP state.
///
/// Go peeks 4, 5, 6 … bytes and calls `bytes.HasSuffix(buf, "\r\n\r\n")` each
/// time; `HasSuffix` compares only the last four bytes, so the loop is linear
/// in the peeked length (it is *not* the quadratic rescan an earlier note in
/// `docs/rust-port-notes.md` claimed). This is the same scan without the
/// peeks: `matched` is how much of `\r\n\r\n` ends the buffer, one byte of work
/// per input byte. Returns true when the needle is complete — the caller then
/// parses the field block, whose own end may be an earlier bare-LF blank line.
///
/// The failure function for `"\r\n\r\n"` has borders at 3 (suffix `"\r"`) and
/// 1 (the buffer restarts on `"\r"`), which is why the fallbacks are not all 0.
fn advance_double_crlf(matched: &mut u8, byte: u8) -> bool {
    const NEEDLE: &[u8; 4] = b"\r\n\r\n";
    loop {
        let at = *matched as usize;
        if at == NEEDLE.len() {
            return true;
        }
        if byte == NEEDLE[at] {
            *matched += 1;
            return *matched as usize == NEEDLE.len();
        }
        *matched = match at {
            3 => 1,
            1 | 2 => 0,
            _ => return false,
        };
    }
}

/// The end of the trailer's field block: the first line with no content, its
/// terminator included, read the way `bufio.Reader.ReadLine` reads lines (a
/// bare LF ends one; one trailing CR belongs to the terminator).
///
/// This is not the same as the first `\r\n\r\n`: a bare-LF blank line ends the
/// field block earlier than any CRLF that the DoS guard may find later.
fn trailer_fields_end(buf: &[u8]) -> Option<usize> {
    let mut start = 0;
    while let Some(at) = buf[start..].iter().position(|&byte| byte == b'\n') {
        let line = &buf[start..start + at];
        let content = line.strip_suffix(b"\r").unwrap_or(line);
        if content.is_empty() {
            return Some(start + at + 1);
        }
        start += at + 1;
    }
    None
}

/// Does `textproto.ReadMIMEHeader` accept this trailer block?
///
/// The block is the field lines plus the terminating blank line. Go reads it
/// with `bufio.Reader.ReadLine` (a bare LF ends a line, one trailing CR is
/// dropped) and is more permissive than hyper's trailer parser in three ways
/// that matter: a bare-LF terminator, an obs-fold continuation, and a space
/// before the colon (`canonicalMIMEHeaderKey`, go.dev/issue/34540). Only the
/// block's first physical line cannot be a continuation, every field name must
/// be on one line, and both name and value bytes must pass net/http's checks.
fn valid_trailer_fields(block: &[u8]) -> bool {
    let mut started = false;
    let mut rest = block;
    while !rest.is_empty() {
        let (line, next) = match rest.iter().position(|&byte| byte == b'\n') {
            Some(at) => (&rest[..at], &rest[at + 1..]),
            // Every line in the block ends with LF; be strict if one does not.
            None => return false,
        };
        rest = next;
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            // The header terminator (the last line of the block).
            return true;
        }
        if matches!(line.first(), Some(b' ' | b'\t')) {
            // A folded continuation joins the previous field's value; with no
            // previous field this is "malformed MIME header initial line".
            if !started || !line.iter().all(|&byte| is_header_value_byte(byte)) {
                return false;
            }
            continue;
        }
        started = true;
        // `mustHaveFieldNameColon`: the field name is on one line.
        let Some(colon) = line.iter().position(|&byte| byte == b':') else {
            return false;
        };
        let name = &line[..colon];
        if name.is_empty() || !name.iter().all(|&byte| is_tchar(byte) || byte == b' ') {
            return false;
        }
        if !line[colon + 1..]
            .iter()
            .all(|&byte| is_header_value_byte(byte))
        {
            return false;
        }
    }
    false
}

impl<S: AsyncRead + Unpin> AsyncRead for GoTargetStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        loop {
            if !this.pending().is_empty() {
                let n = this.pending().len().min(buf.remaining());
                buf.put_slice(&this.pending()[..n]);
                this.consume(n);
                return Poll::Ready(Ok(()));
            }
            if this.phase == Phase::Rejecting || this.phase == Phase::Poisoned {
                // The refused request has been answered, or the body's framing
                // failed and net/http closes here: end the read side so hyper
                // closes the connection after writing the reply, and never
                // parses the remaining bytes as another request.
                return Poll::Ready(Ok(()));
            }
            let mut chunk = [0u8; 8192];
            let mut read = ReadBuf::new(&mut chunk);
            match Pin::new(&mut this.inner).poll_read(cx, &mut read) {
                Poll::Ready(Ok(())) => {
                    let n = read.filled().len();
                    if n == 0 {
                        // A FIN in the middle of a request head is Go's
                        // `io.ErrUnexpectedEOF` (or a malformed request line),
                        // answered with 400. A FIN at a request boundary is a
                        // silent close. Body bytes are not a head: hyper and
                        // the service's bounded drain decide what happens.
                        if this.end_of_input() {
                            continue;
                        }
                        return Poll::Ready(Ok(()));
                    }
                    let input = read.filled().to_vec();
                    for byte in input {
                        this.byte(byte);
                    }
                }
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for GoTargetStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.inner).poll_write(cx, buf);
        if let Poll::Ready(Err(error)) = &polled {
            if let Some(cell) = &this.write_error {
                *cell.lock().unwrap() = Some(format!("write: {error}"));
            }
        }
        polled
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go's `parseRequestLine` is `Cut(line, " ")` twice, so the target is
    /// everything between the first and second space. Mirrors the rewrite the
    /// stream applies: `None` when hyper accepts the target as sent.
    fn rewrite(line: &str) -> Option<String> {
        let first = line.find(' ')?;
        let rest = &line[first + 1..];
        let second = rest.find(' ')?;
        let target = &rest[..second];
        if !target.as_bytes().iter().any(|&byte| needs_escape(byte)) {
            return None;
        }
        Some(format!(
            "{}{}{}",
            &line[..=first],
            String::from_utf8(rewrite_target(target.as_bytes())).unwrap(),
            &rest[second..]
        ))
    }

    #[test]
    fn go_request_lines_without_special_bytes_are_untouched() {
        assert_eq!(rewrite("GET /hls/a.mp4/master.m3u8 HTTP/1.1"), None);
        assert_eq!(
            rewrite("GET /hls/a.mp4/master.m3u8?token=a+b%20c HTTP/1.1"),
            None
        );
        assert_eq!(rewrite("GET /hls/a%2Fb/master.m3u8 HTTP/1.1"), None);
        assert_eq!(rewrite("HEAD /dash/a.mp4/manifest.mpd HTTP/1.1"), None);
        // Go's request line is Cut(line, " ") twice: everything between the
        // first and second space is the target.
        assert_eq!(rewrite("GET /hls/a.mp4/master.m3u8 HTTP/1.0"), None);
        assert_eq!(rewrite("GET /hls/a.mp4/master.m3u8"), None);
        assert_eq!(rewrite("garbage"), None);
        assert_eq!(rewrite(""), None);
    }

    #[test]
    fn fragment_and_invalid_bytes_are_escaped_for_hyper() {
        // Go keeps the '#' in the path: the router must see it.
        assert_eq!(
            rewrite("GET /hls/avc_aac.mp4/master.m3u8#frag HTTP/1.1").unwrap(),
            "GET /hls/avc_aac.mp4/master.m3u8%23frag HTTP/1.1"
        );
        // Go splits at the first '?', so everything after it is the query and
        // a '#' there stays in RawQuery.
        assert_eq!(
            rewrite("GET /hls/a.mp4/master.m3u8?a=b#c HTTP/1.1").unwrap(),
            "GET /hls/a.mp4/master.m3u8?a=b%23c HTTP/1.1"
        );
        // ... and a '?' inside the fragment part is Go's query delimiter.
        assert_eq!(
            rewrite("GET /hls/a.mp4/master.m3u8#frag?x=1 HTTP/1.1").unwrap(),
            "GET /hls/a.mp4/master.m3u8%23frag?x=1 HTTP/1.1"
        );
        // Raw bytes Go accepts: quoted back by the router after decoding.
        assert_eq!(
            rewrite_target(b"/hls/caf\xff.mp4/master.m3u8"),
            b"/hls/caf%FF.mp4/master.m3u8".to_vec()
        );
        assert_eq!(
            rewrite("GET /hls/a.mp4/master.m3u8?x=\u{ff} HTTP/1.1").unwrap(),
            "GET /hls/a.mp4/master.m3u8?x=%C3%BF HTTP/1.1"
        );
        // Bytes hyper rejects but Go's router reports on. `\` is accepted by
        // Go's parser but not by hyper's path grammar.
        for (byte, escaped) in [
            ("<", "%3C"),
            (">", "%3E"),
            ("`", "%60"),
            ("\"", "%22"),
            ("\\", "%5C"),
        ] {
            assert_eq!(
                rewrite(&format!("GET /hls/a.mp4/master{byte}x.m3u8 HTTP/1.1")).unwrap(),
                format!("GET /hls/a.mp4/master{escaped}x.m3u8 HTTP/1.1")
            );
        }
        // Percent-escapes a client already sent are untouched.
        assert_eq!(rewrite("GET /hls/a.mp4/master%23x.m3u8 HTTP/1.1"), None);
    }

    #[test]
    fn escaped_round_trip_decodes_to_the_bytes_go_keeps() {
        // The engine percent-decodes the path, so what the router sees is the
        // original byte sequence.
        for raw in [
            &b"/hls/caf\xff.mp4/master.m3u8"[..],
            &b"/hls/a.mp4/master\x80\x81.m3u8"[..],
            &b"/hls/avc_aac.mp4/master.m3u8#frag"[..],
            &b"/hls/a.mp4/master<.m3u8"[..],
            &b"/hls/a\\b.mp4/master.m3u8"[..],
        ] {
            let escaped = rewrite_target(raw);
            assert!(
                escaped.iter().all(|&byte| byte.is_ascii() && byte != b'#'),
                "escaped target is not ASCII: {escaped:?}"
            );
            assert_eq!(
                vod::httpx::percent_decode(&String::from_utf8(escaped).unwrap()),
                raw
            );
        }
    }

    #[test]
    fn split_target_follows_url_parse_request_uri() {
        assert_eq!(
            split_target(b"/hls/a.mp4/master.m3u8", false),
            (&b"/hls/a.mp4/master.m3u8"[..], &b""[..])
        );
        assert_eq!(
            split_target(b"/hls/a.mp4/master.m3u8?x=1#f", false),
            (&b"/hls/a.mp4/master.m3u8"[..], &b"x=1#f"[..])
        );
        assert_eq!(split_target(b"*", false), (&b"*"[..], &b""[..]));
        // Absolute-form: the path follows the authority.
        assert_eq!(
            split_target(b"http://example.test/hls/a.mp4?q=1", false),
            (&b"/hls/a.mp4"[..], &b"q=1"[..])
        );
        assert_eq!(
            split_target(b"http://example.test", false),
            (&b""[..], &b""[..])
        );
        // Opaque absolute URI: Go's URL has no path.
        assert_eq!(split_target(b"mailto:a@b", false), (&b""[..], &b""[..]));
        // `scheme:/path` is NOT opaque: Go sets OmitHost and keeps the path
        // after the colon (`https://go.dev/issue/46059`).
        assert_eq!(
            split_target(b"scheme:/hls/a.mp4/master.m3u8?q=1", false),
            (&b"/hls/a.mp4/master.m3u8"[..], &b"q=1"[..])
        );
        assert_eq!(split_target(b"https:/x", false), (&b"/x"[..], &b""[..]));
        // A scheme with an empty remainder has no path.
        assert_eq!(split_target(b"scheme:", false), (&b""[..], &b""[..]));
        // `scheme://` is the authority form.
        assert_eq!(split_target(b"scheme://h/x", false), (&b"/x"[..], &b""[..]));
        // CONNECT authority-form.
        assert_eq!(
            split_target(b"example.test:443", true),
            (&b""[..], &b""[..])
        );
        // `//host/path` stays a path for a request target.
        assert_eq!(
            split_target(b"//host/path", false),
            (&b"//host/path"[..], &b""[..])
        );
    }

    struct Harness {
        stream: GoTargetStream<()>,
    }

    impl Harness {
        fn new() -> Harness {
            Harness {
                stream: GoTargetStream::new((), Verdicts::default(), ExactHeaders::default()),
            }
        }

        fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
            for &byte in bytes {
                self.stream.byte(byte);
            }
            std::mem::take(&mut self.stream.out)
        }

        fn verdicts(&self) -> Vec<Verdict> {
            let mut out = Vec::new();
            while let Some(verdict) = self.stream.verdicts.pop() {
                out.push(verdict);
            }
            out
        }

        /// The exact header lists queued for the served requests, in dispatch
        /// order (what the service turns into the library `Request`).
        fn exact_headers(&self) -> Vec<HeaderLines> {
            let mut out = Vec::new();
            while let Some(headers) = self.stream.exact_headers.pop() {
                out.push(headers);
            }
            out
        }

        /// Feed in one byte at a time; the state machine must not depend on
        /// read boundaries.
        fn feed_bytewise(&mut self, bytes: &[u8]) -> Vec<u8> {
            for &byte in bytes {
                self.stream.byte(byte);
            }
            std::mem::take(&mut self.stream.out)
        }
    }

    fn rejections(name: &str) -> (Vec<Reject>, Vec<u8>) {
        let mut harness = Harness::new();
        let out = harness.feed(name.as_bytes());
        let rejects = harness
            .verdicts()
            .into_iter()
            .filter_map(|verdict| match verdict {
                Verdict::Reject(reject) => Some(reject),
                _ => None,
            })
            .collect();
        (rejects, out)
    }

    #[test]
    fn leading_empty_lines_are_rejected_like_go() {
        for request in [
            &b"\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"[..],
            &b"\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"[..],
            &b"\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n"[..],
        ] {
            let (rejects, out) = rejections(std::str::from_utf8(request).unwrap());
            assert_eq!(rejects, vec![Reject::BadRequest], "{request:?}");
            assert_eq!(out, SYNTHETIC_REJECT);
        }
    }

    #[test]
    fn post_tolerance_discards_four_leading_crlf_bytes() {
        // net/http peeks four bytes after a POST and drops the leading CR/LF.
        let mut harness = Harness::new();
        let out = String::from_utf8(
            harness.feed(
                b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            ),
        )
        .unwrap();
        assert!(
            out.ends_with("GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n"),
            "{out}"
        );
        assert!(harness
            .verdicts()
            .iter()
            .all(|verdict| *verdict == Verdict::AsSent));

        // Five CR/LF bytes leave one empty line, which Go rejects.
        let mut harness = Harness::new();
        harness.feed(
            b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n\r\n\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
        );
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::AsSent, Verdict::Reject(Reject::BadRequest)]
        );

        // The tolerance is only for a POST; a GET rejects the empty line.
        let mut harness = Harness::new();
        harness.feed(
            b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
        );
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::AsSent, Verdict::Reject(Reject::BadRequest)]
        );
    }

    #[test]
    fn host_rules_match_go() {
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nConnection: close\r\n\r\n").0,
            vec![Reject::MissingHost]
        );
        // HTTP/1.0 does not need a Host.
        assert!(rejections("GET / HTTP/1.0\r\nConnection: close\r\n\r\n")
            .0
            .is_empty());
        // CONNECT does not need a Host.
        assert!(rejections("CONNECT example.test:443 HTTP/1.1\r\n\r\n")
            .0
            .is_empty());
        // An empty Host value is valid.
        assert!(rejections("GET / HTTP/1.1\r\nHost:\r\n\r\n").0.is_empty());
        // Multiple Host headers are a plain 400.
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n").0,
            vec![Reject::BadRequest]
        );
        // A space makes the Host value malformed.
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: a b\r\n\r\n").0,
            vec![Reject::MalformedHost]
        );
        // A space before the colon is not the Host header at all.
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost : a\r\n\r\n").0,
            vec![Reject::MissingHost]
        );
    }

    #[test]
    fn options_star_gets_a_synthetic_request_and_a_verdict() {
        let mut harness = Harness::new();
        let out = harness.feed(b"OPTIONS * HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(out, b"GET / HTTP/1.1\r\nHost: vod\r\n\r\n".to_vec());
        assert_eq!(harness.verdicts(), vec![Verdict::OptionsStar]);

        // HTTP/1.0 keeps net/http's close-by-default behaviour.
        let mut harness = Harness::new();
        let out = harness.feed(b"OPTIONS * HTTP/1.0\r\n\r\n");
        assert_eq!(
            out,
            b"GET / HTTP/1.0\r\nHost: vod\r\nConnection: close\r\n\r\n".to_vec()
        );
        assert_eq!(harness.verdicts(), vec![Verdict::OptionsStar]);

        // HTTP/1.0 with keep-alive keeps the socket.
        let mut harness = Harness::new();
        let out = harness.feed(b"OPTIONS * HTTP/1.0\r\nConnection: keep-alive\r\n\r\n");
        assert_eq!(
            out,
            b"GET / HTTP/1.0\r\nHost: vod\r\nConnection: keep-alive\r\n\r\n".to_vec()
        );

        // net/http's wantsHttp10KeepAlive reads the FIRST Connection value:
        // a later "keep-alive" does not keep the socket.
        let mut harness = Harness::new();
        let out = harness
            .feed(b"OPTIONS * HTTP/1.0\r\nConnection: foo\r\nConnection: keep-alive\r\n\r\n");
        assert_eq!(
            out,
            b"GET / HTTP/1.0\r\nHost: vod\r\nConnection: close\r\n\r\n".to_vec()
        );

        // The OPTIONS body is forwarded with its framing (the handler reads
        // it and applies net/http's 4 KiB bound); the next request is still
        // found after the terminating chunk.
        let mut harness = Harness::new();
        let out = harness.feed(
            b"OPTIONS * HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
        );
        let out = String::from_utf8(out).unwrap();
        assert_eq!(out, "GET / HTTP/1.1\r\nHost: vod\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::OptionsStar, Verdict::AsSent]
        );

        // A Content-Length body is forwarded too, with the same length.
        let mut harness = Harness::new();
        let out = harness.feed(
            b"OPTIONS * HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\nhelloGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
        );
        let out = String::from_utf8(out).unwrap();
        assert_eq!(out, "GET / HTTP/1.1\r\nHost: vod\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\nhelloGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::OptionsStar, Verdict::AsSent]
        );
    }

    #[test]
    fn long_and_unusual_targets_are_reconstructed_from_the_verdict() {
        let long = format!(
            "GET /hls/avc_aac.mp4/master.m3u8?x={} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            "q".repeat(70000)
        );
        let mut harness = Harness::new();
        let out = String::from_utf8(harness.feed(long.as_bytes())).unwrap();
        assert!(out.starts_with("GET / HTTP/1.1\r\nHost: x\r\n"), "{out}");
        let verdicts = harness.verdicts();
        assert_eq!(verdicts.len(), 1);
        match &verdicts[0] {
            Verdict::Target(target) => {
                assert_eq!(target.path, "/hls/avc_aac.mp4/master.m3u8");
                assert_eq!(target.query.len(), 70002);
                assert!(target.query.starts_with(b"x="));
            }
            verdict => panic!("unexpected verdict {verdict:?}"),
        }

        // Absolute-form is reconstructed from Go's URL, not hyper's path.
        let mut harness = Harness::new();
        harness
            .feed(b"GET http://example.test/hls/a.mp4/master.m3u8?q=1 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::Target(Target {
                path: "/hls/a.mp4/master.m3u8".into(),
                query: b"q=1".to_vec(),
            })]
        );

        // CONNECT authority-form has no path.
        let mut harness = Harness::new();
        harness.feed(b"CONNECT example.test:443 HTTP/1.1\r\n\r\n");
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::Target(Target {
                path: String::new(),
                query: Vec::new(),
            })]
        );

        // GET * carries Go's path `*`.
        let mut harness = Harness::new();
        harness.feed(b"GET * HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::Target(Target {
                path: "*".into(),
                query: Vec::new(),
            })]
        );
    }

    #[test]
    fn a_rewritten_query_keeps_its_raw_bytes() {
        // A raw '#' or 0xff in the query cannot be represented in hyper's Uri;
        // the verdict carries Go's RawQuery bytes instead.
        let mut harness = Harness::new();
        harness.feed(b"GET /hls/a.mp4/master.m3u8?a=b#c\xff HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::Target(Target {
                path: "/hls/a.mp4/master.m3u8".into(),
                query: b"a=b#c\xff".to_vec(),
            })]
        );
    }

    #[test]
    fn header_limits_and_counts_follow_go() {
        // >100 header lines (hyper's default) are accepted.
        let mut request = String::from("GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n");
        for index in 0..400 {
            request.push_str(&format!("X-Pad-{index}: v\r\n"));
        }
        request.push_str("Connection: close\r\n\r\n");
        assert!(rejections(&request).0.is_empty());

        // A head over net/http's 1 MiB + 4 KiB budget is 431.
        let mut request = String::from("GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nX-Pad: ");
        request.push_str(&"v".repeat(GO_HEAD_LIMIT));
        request.push_str("\r\n\r\n");
        assert_eq!(rejections(&request).0, vec![Reject::TooLarge]);
    }

    #[test]
    fn framing_rules_follow_go() {
        // CL + chunked: chunked wins and the Content-Length is dropped (RFC
        // 9112), so both servers accept the request on a kept-alive connection.
        let mut harness = Harness::new();
        let out = String::from_utf8(harness.feed(
            b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
        ))
        .unwrap();
        // hyper disables keep-alive when it sees both headers; the emitted head
        // must not carry the Content-Length.
        assert!(
            !out.to_ascii_lowercase().contains("content-length"),
            "{out}"
        );
        assert!(out.contains("Transfer-Encoding: chunked"), "{out}");
        let verdicts = harness.verdicts();
        assert_eq!(verdicts.len(), 2, "{verdicts:?}");
        assert!(verdicts.iter().all(|verdict| *verdict == Verdict::AsSent));

        // Differing duplicate Content-Length is a plain 400.
        assert_eq!(
            rejections(
                "GET / HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nContent-Length: 5\r\n\r\n"
            )
            .0,
            vec![Reject::BadRequest]
        );
        assert!(rejections(
            "GET / HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n"
        )
        .0
        .is_empty());
        // Invalid or negative Content-Length.
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nContent-Length: x\r\n\r\n").0,
            vec![Reject::BadRequest]
        );
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nContent-Length: -1\r\n\r\n").0,
            vec![Reject::BadRequest]
        );
        // Only exactly one `Transfer-Encoding: chunked` is understood.
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: gzip\r\n\r\n").0,
            vec![Reject::UnsupportedTransferEncoding]
        );
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked, gzip\r\n\r\n").0,
            vec![Reject::UnsupportedTransferEncoding]
        );
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n").0,
            vec![Reject::UnsupportedTransferEncoding]
        );
        assert!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding:  chunked \r\n\r\n")
                .0
                .is_empty()
        );
        // HTTP/1.0 ignores Transfer-Encoding (the header is dropped).
        let mut harness = Harness::new();
        let out = String::from_utf8(
            harness.feed(b"POST /hls/a.mp4/master.m3u8 HTTP/1.0\r\nTransfer-Encoding: chunked\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.0\r\n\r\n"),
        )
        .unwrap();
        assert!(!out.contains("Transfer-Encoding: chunked"), "{out}");
        assert_eq!(harness.verdicts().len(), 2);
    }

    #[test]
    fn versions_follow_go() {
        // HTTP/1.x is served; 1.0 keeps its version on the wire, anything
        // newer is transport as 1.1 (net/http writes 1.1 for all of them).
        let mut harness = Harness::new();
        let out = String::from_utf8(
            harness.feed(b"GET /hls/a.mp4/master.m3u8 HTTP/1.2\r\nHost: x\r\n\r\n"),
        )
        .unwrap();
        assert!(out.contains(" HTTP/1.1\r\n"), "{out}");
        assert_eq!(
            rejections("GET / HTTP/2.0\r\nHost: x\r\n\r\n").0,
            vec![Reject::HttpVersion]
        );
        assert_eq!(
            rejections("GET / HTTP/0.9\r\nHost: x\r\n\r\n").0,
            vec![Reject::HttpVersion]
        );
        // The h2c preface reaches the handler in net/http. With headers it is
        // an ordinary (if odd) request; with none at all it is
        // `isH2Upgrade`: no Host required, and the reply closes.
        assert!(rejections("PRI * HTTP/2.0\r\nHost: x\r\n\r\n").0.is_empty());
        let mut harness = Harness::new();
        let out = String::from_utf8(harness.feed(b"PRI * HTTP/2.0\r\n\r\n")).unwrap();
        assert!(out.starts_with("PRI / HTTP/1.1\r\n"), "{out}");
        assert!(out.contains("Connection: close\r\n"), "{out}");
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::Target(Target {
                path: "*".into(),
                query: Vec::new(),
            })]
        );
        // A header makes it not an upgrade, so the Host rule applies.
        assert_eq!(
            rejections("PRI * HTTP/2.0\r\nX-Odd: y\r\n\r\n").0,
            vec![Reject::MissingHost]
        );
    }

    #[test]
    fn header_syntax_errors_match_go() {
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nX-Bad\r\n\r\n").0,
            vec![Reject::BadRequest]
        );
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nX Y: v\r\n\r\n").0,
            vec![Reject::InvalidHeaderName]
        );
        // textproto folds a continuation into the previous value.
        let mut harness = Harness::new();
        let out = String::from_utf8(
            harness.feed(b"GET / HTTP/1.1\r\nHost: x\r\nX-Fold: a\r\n b\r\n\r\n"),
        )
        .unwrap();
        assert!(out.contains("X-Fold: a b\r\n"), "{out}");
        // A continuation line before any header is a malformed first line.
        assert_eq!(
            rejections("GET / HTTP/1.1\r\n b\r\n\r\n").0,
            vec![Reject::BadRequest]
        );
        // An invalid target byte is refused before hyper sees the head.
        assert_eq!(
            rejections("GET /a\x01b HTTP/1.1\r\nHost: x\r\n\r\n").0,
            vec![Reject::BadRequest]
        );
        // A bad percent escape in the path is Go's plain 400.
        assert_eq!(
            rejections("GET /hls/%zz/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n").0,
            vec![Reject::BadRequest]
        );
        // ... but a bad escape in the query is left for the Authorizer.
        assert!(
            rejections("GET /hls/a.mp4/master.m3u8?x=%zz HTTP/1.1\r\nHost: x\r\n\r\n")
                .0
                .is_empty()
        );
    }

    #[test]
    fn absolute_form_authority_follows_go() {
        let accepted = [
            "GET http://example.test/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET http://example.test:80/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET http://user:pw@example.test/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET http://user@@example.test/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET http://[::1]:80/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            "CONNECT example.test:443 HTTP/1.1\r\n\r\n",
        ];
        for request in accepted {
            assert_eq!(rejections(request).0, Vec::<Reject>::new(), "{request}");
        }
        let refused = [
            // http/https allow only the first colon to introduce a port; other
            // schemes use the last one, which still has to be a port.
            "GET http://a:b:c/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET foo://a:b:c/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET http://example.test:bad/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            // Bracket structure and userinfo escapes.
            "GET http://[::1/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET http://exa[mple/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET http://user%zz@example.test/hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            // CONNECT is parsed as an http authority too.
            "CONNECT example.test:bad HTTP/1.1\r\n\r\n",
        ];
        for request in refused {
            assert_eq!(rejections(request).0, vec![Reject::BadRequest], "{request}");
        }
    }

    #[test]
    fn pipelined_verdicts_stay_in_request_order() {
        let mut harness = Harness::new();
        harness.feed(
            b"GET /hls/a.mp4/master.m3u8#one HTTP/1.1\r\nHost: x\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\nGET /hls/avc_aac.mp4/master.m3u8?q=\xff HTTP/1.1\r\nHost: x\r\n\r\n",
        );
        assert_eq!(
            harness.verdicts(),
            vec![
                Verdict::Target(Target {
                    path: "/hls/a.mp4/master.m3u8%23one".into(),
                    query: Vec::new(),
                }),
                Verdict::AsSent,
                Verdict::Target(Target {
                    path: "/hls/avc_aac.mp4/master.m3u8".into(),
                    query: b"q=\xff".to_vec(),
                }),
            ]
        );
    }

    #[test]
    fn bodies_are_counted_not_rewritten() {
        // A Content-Length body that looks like a request line, and a newline
        // inside the body, must pass through untouched.
        let body = b"GET /hls/x.mp4/master#frag HTTP/1.1\r\n\r\n";
        let mut input = "POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\n"
            .as_bytes()
            .to_vec();
        input.extend_from_slice(
            format!("Host: x\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes(),
        );
        input.extend_from_slice(body);
        input.extend_from_slice(b"GET /hls/a.mp4/master#y HTTP/1.1\r\nHost: x\r\n\r\n");
        let mut harness = Harness::new();
        let out = harness.feed(&input);
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.contains("GET /hls/x.mp4/master#frag HTTP/1.1\r\n\r\n"),
            "{out}"
        );
        assert!(
            out.ends_with("GET /hls/a.mp4/master%23y HTTP/1.1\r\nHost: x\r\n\r\n"),
            "{out}"
        );
        assert_eq!(harness.verdicts().len(), 2);
    }

    #[test]
    fn chunked_bodies_are_skipped_to_the_next_request_line() {
        let mut harness = Harness::new();
        let out = harness.feed(
            b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n\
              7\r\nGET /x#\r\n0\r\n\r\nGET /hls/a.mp4/master#z HTTP/1.1\r\nHost: x\r\n\r\n",
        );
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.ends_with("GET /hls/a.mp4/master%23z HTTP/1.1\r\nHost: x\r\n\r\n"),
            "{out}"
        );
        assert!(out.contains("7\r\nGET /x#\r\n0\r\n\r\n"), "{out}");
        assert_eq!(harness.verdicts().len(), 2);
    }

    #[test]
    fn reject_stops_the_connection_with_a_synthetic_request() {
        let mut harness = Harness::new();
        let out = harness.feed(
            b"GET / HTTP/1.1\r\nConnection: close\r\n\r\nGET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
        );
        assert_eq!(out, SYNTHETIC_REJECT);
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::Reject(Reject::MissingHost)]
        );
        assert_eq!(harness.stream.phase, Phase::Rejecting);
    }

    #[test]
    fn a_truncated_head_is_go_400_and_a_clean_boundary_is_silent() {
        // Go's readRequest turns a partial head into io.ErrUnexpectedEOF (a
        // plain 400) and a partial request line into "malformed HTTP request".
        for partial in [
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x"[..],
            &b"GET /hls/a.mp4/master.m3u8"[..],
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\n"[..],
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nX-Fold: a\r\n b"[..],
        ] {
            let mut harness = Harness::new();
            harness.feed(partial);
            assert!(harness.stream.end_of_input(), "{partial:?}");
            assert_eq!(harness.stream.out, SYNTHETIC_REJECT, "{partial:?}");
            assert_eq!(
                harness.verdicts(),
                vec![Verdict::Reject(Reject::BadRequest)],
                "{partial:?}"
            );
        }

        // Nothing buffered (or only the POST tolerance's CR/LF) is a clean
        // close: net/http's isCommonNetReadError(io.EOF) stays silent.
        let mut harness = Harness::new();
        harness.feed(b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(!harness.stream.end_of_input());
        assert_eq!(harness.verdicts(), vec![Verdict::AsSent]);

        let mut harness = Harness::new();
        assert!(!harness.stream.end_of_input());
        assert!(harness.verdicts().is_empty());
    }

    #[test]
    fn expectation_rules_follow_go() {
        // Any non-100-continue expectation is net/http's 417: before the
        // handler, Connection: close, no body.
        for request in [
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: bogus\r\n\r\n"[..],
            // Header.get reads the first value only.
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: bogus\r\nExpect: 100-continue\r\n\r\n"[..],
        ] {
            let (rejects, out) = rejections(std::str::from_utf8(request).unwrap());
            assert_eq!(rejects, vec![Reject::ExpectationFailed], "{request:?}");
            assert_eq!(out, SYNTHETIC_REJECT, "{request:?}");
        }
        // HTTP/1.0: the 417 goes through net/http's normal response path, so
        // its status line is 1.0 (the transport errors stay 1.1).
        let (rejects, out) =
            rejections("GET /hls/a.mp4/master.m3u8 HTTP/1.0\r\nExpect: bogus\r\n\r\n");
        assert_eq!(rejects, vec![Reject::ExpectationFailed]);
        assert_eq!(out, SYNTHETIC_REJECT_10);
        assert_eq!(Reject::ExpectationFailed.status(), 417);
        assert_eq!(Reject::ExpectationFailed.body(), b"");
        assert_eq!(Reject::ExpectationFailed.content_type(), None);
        // Go's status line: `sendExpectationFailed` goes through the response
        // writer, so the phrase is the plain StatusText.
        assert_eq!(Reject::ExpectationFailed.reason(), b"Expectation Failed");

        // 100-continue is a token match, and it is not a rejection: hyper and
        // the service decide the connection lifetime.
        for request in [
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: 100-continue\r\n\r\n"[..],
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: 100-Continue\r\n\r\n"[..],
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: foo, 100-continue\r\n\r\n"[..],
            &b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nExpect: 100-continue\r\nExpect: bogus\r\n\r\n"[..],
        ] {
            assert_eq!(rejections(std::str::from_utf8(request).unwrap()).0, Vec::<Reject>::new(), "{request:?}");
        }
        assert!(has_token(b"100-continue", b"100-continue"));
        assert!(has_token(b"x,\t100-CONTINUE ,y", b"100-continue"));
        assert!(!has_token(b"x100-continue", b"100-continue"));
        assert!(!has_token(b"100-continuex", b"100-continue"));
        assert!(!has_token(b"", b"100-continue"));

        // `Expect:` with only whitespace folds to an empty value, which Go's
        // `Header.get("Expect") != ""` check ignores; a continuation gives it
        // content and the 417 comes back.
        assert!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nExpect: \r\n \r\n\r\n")
                .0
                .is_empty()
        );
        assert_eq!(
            rejections("GET / HTTP/1.1\r\nHost: x\r\nExpect: \r\n b\r\n\r\n").0,
            vec![Reject::ExpectationFailed]
        );
    }

    #[test]
    fn reject_reason_phrases_are_net_http_status_lines() {
        // net/http's early error path writes `HTTP/1.1 <code> <phrase>`; a
        // `statusError` puts its detail in the phrase (the body repeats it).
        for (reject, reason) in [
            (Reject::BadRequest, &b"Bad Request"[..]),
            (
                Reject::MissingHost,
                &b"Bad Request: missing required Host header"[..],
            ),
            (
                Reject::MalformedHost,
                &b"Bad Request: malformed Host header"[..],
            ),
            (
                Reject::InvalidHeaderName,
                &b"Bad Request: invalid header name"[..],
            ),
            (
                Reject::HttpVersion,
                &b"HTTP Version Not Supported: unsupported protocol version"[..],
            ),
            (Reject::TooLarge, &b"Request Header Fields Too Large"[..]),
            (Reject::UnsupportedTransferEncoding, &b"Not Implemented"[..]),
            (Reject::ExpectationFailed, &b"Expectation Failed"[..]),
        ] {
            assert_eq!(reject.reason(), reason, "{reject:?}");
        }
        // The unsupported-encoding answer keeps Go's body while its phrase is
        // the plain StatusText.
        assert_eq!(
            Reject::UnsupportedTransferEncoding.body(),
            b"Unsupported transfer encoding"
        );
    }

    #[test]
    fn read_transfer_errors_precede_the_version_check() {
        // Go's readRequest runs readTransfer (TE, then fixLength) before
        // serve()'s 505, so a bad Content-Length wins for HTTP/2.0.
        for request in [
            &b"GET / HTTP/2.0\r\nHost: x\r\nContent-Length: x\r\n\r\n"[..],
            &b"GET / HTTP/2.0\r\nHost: x\r\nContent-Length: 0\r\nContent-Length: 5\r\n\r\n"[..],
            &b"GET / HTTP/0.9\r\nHost: x\r\nContent-Length: -1\r\n\r\n"[..],
            // Missing Host is checked after readTransfer too.
            &b"GET / HTTP/1.1\r\nContent-Length: x\r\n\r\n"[..],
        ] {
            assert_eq!(
                rejections(std::str::from_utf8(request).unwrap()).0,
                vec![Reject::BadRequest],
                "{request:?}"
            );
        }
        // A Transfer-Encoding error still comes first (net/http's 501).
        assert_eq!(
            rejections("GET / HTTP/2.0\r\nHost: x\r\nTransfer-Encoding: gzip\r\n\r\n").0,
            vec![Reject::UnsupportedTransferEncoding]
        );
        // A valid framing leaves 505.
        assert_eq!(
            rejections("GET / HTTP/2.0\r\nHost: x\r\nContent-Length: 0\r\n\r\n").0,
            vec![Reject::HttpVersion]
        );
        // A bad Host value is checked after the version, as in serve().
        assert_eq!(
            rejections("GET / HTTP/2.0\r\nHost: a b\r\n\r\n").0,
            vec![Reject::HttpVersion]
        );
    }

    #[test]
    fn obs_fold_keeps_go_trailing_whitespace() {
        // Go's fold is trim(first line) + " " + trim(continuation), and it
        // never re-trims the accumulated value, so each empty continuation
        // leaves one more trailing space.
        let cases: &[(&[u8], &[u8])] = &[
            (b"X-Test: a   \r\n\tb \t\r\n", b"X-Test: a b\r\n"),
            (b"X-Test: a   \r\n \r\n \r\n", b"X-Test: a  \r\n"),
            (b"X-Test: a   \r\n \r\n b \r\n", b"X-Test: a  b\r\n"),
            (b"X-Test: a \r\n b \t\r\n c\r\n", b"X-Test: a b c\r\n"),
            // An empty first value: the separator space is leading whitespace
            // and `TrimLeft` removes it (Go's folded value has no leading
            // space, and empty continuations disappear while it is empty).
            (b"X-Test:\r\n b\r\n", b"X-Test: b\r\n"),
            (b"X-Test:\r\n \r\n b\r\n", b"X-Test: b\r\n"),
            (b"X-Test: \r\n \r\n", b"X-Test: \r\n"),
            (b"X-Test: a\r\n \r\n \r\n b\r\n", b"X-Test: a   b\r\n"),
            (b"X-Test:\r\n\t\r\n  c  \r\n", b"X-Test: c\r\n"),
        ];
        for (headers, want) in cases {
            let mut input = b"GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n".to_vec();
            input.extend_from_slice(headers);
            input.extend_from_slice(b"\r\n");
            let mut harness = Harness::new();
            let out = String::from_utf8(harness.feed(&input)).unwrap();
            let want = String::from_utf8(want.to_vec()).unwrap();
            assert!(out.contains(&want), "{out:?} lacks {want:?}");
        }
    }

    #[test]
    fn folded_special_headers_use_the_folded_value() {
        // A continuation can change Host, framing or Expect; net/http's MIME
        // parser hands the server the folded value, so the transport must
        // derive its checks after folding, not from the first physical line.
        let cases: &[(&[u8], Reject)] = &[
            (
                b"GET / HTTP/1.1\r\nHost: exa\r\n mple\r\n\r\n",
                Reject::MalformedHost,
            ),
            (
                // The fold leaves a trailing space, and net/http validates the
                // value untrimmed.
                b"GET / HTTP/1.1\r\nHost: x\r\n \r\n\r\n",
                Reject::MalformedHost,
            ),
            (
                b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\n 0\r\n\r\n",
                Reject::BadRequest,
            ),
            (
                b"POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunk\r\n ed\r\n\r\n",
                Reject::UnsupportedTransferEncoding,
            ),
            (
                b"GET / HTTP/1.1\r\nHost: x\r\nExpect: bogus\r\n x\r\n\r\n",
                Reject::ExpectationFailed,
            ),
        ];
        for (request, want) in cases {
            assert_eq!(
                rejections(std::str::from_utf8(request).unwrap()).0,
                vec![*want],
                "{request:?}"
            );
        }
        // A folded Transfer-Encoding cannot read exactly "chunked" (the fold
        // inserts a space), so it is 501, as in Go; the case above pins that.
    }

    #[test]
    fn byte_split_and_pipelined_verdicts_stay_aligned() {
        // Feed one byte at a time: the state machine must not depend on read
        // boundaries, and every request keeps its own verdict.
        let mut harness = Harness::new();
        let input = b"GET /hls/a.mp4/master#one HTTP/1.1\r\nHost: x\r\n\r\n\
                      GET scheme:/hls/a.mp4/master.m3u8?q=\xff HTTP/1.1\r\nHost: x\r\n\r\n\
                      GET /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n";
        for &byte in input {
            harness.stream.byte(byte);
        }
        assert_eq!(
            harness.verdicts(),
            vec![
                Verdict::Target(Target {
                    path: "/hls/a.mp4/master%23one".into(),
                    query: Vec::new(),
                }),
                Verdict::Target(Target {
                    path: "/hls/a.mp4/master.m3u8".into(),
                    query: b"q=\xff".to_vec(),
                }),
                Verdict::AsSent,
            ]
        );
    }

    // -----------------------------------------------------------------
    // Chunked trailer framing (transport review: D1-D4).
    //
    // net/http parses trailers with `textproto`, which accepts a bare-LF line,
    // an obs-fold continuation and a space before the colon; hyper's trailer
    // parser refuses all three, and hyper's chunked decoder does not stop at a
    // bare-LF blank line at all: it swallows the next request's head as trailer
    // data. Forwarding the client's trailer bytes raw therefore let hyper and
    // the verdict queue disagree about where the body ends, so the *next*
    // request was answered with the verdict and headers of the one after it.
    // The transport now owns the framing: it validates the trailer with Go's
    // rules and hands hyper the empty trailer block.
    // -----------------------------------------------------------------

    /// A chunked POST with a body, then `trailer` bytes, then the requests.
    fn chunked_post(trailer: &[u8], after: &[u8]) -> Vec<u8> {
        let mut payload = b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\
                            Authorization: Bearer one\r\nTransfer-Encoding: chunked\r\n\r\n\
                            5\r\nhello\r\n0\r\n"
            .to_vec();
        payload.extend_from_slice(trailer);
        payload.extend_from_slice(after);
        payload
    }

    /// Two pipelined requests with distinct paths and credentials: the second
    /// has a `#` in its target (so it needs a `Verdict::Target`), the third a
    /// different Authorization value (so a shifted `ExactHeaders` entry shows).
    const AFTER_TRAILER: &[u8] = b"GET /hls/b.mp4/master#two HTTP/1.1\r\nHost: x\r\n\
                                    Authorization: Bearer two\r\n\r\n\
                                    GET /hls/c.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\
                                    Authorization: Bearer three\r\n\r\n";

    fn assert_after_trailer(harness: &Harness, phase: Phase) {
        assert_eq!(harness.stream.phase, phase);
        assert_eq!(
            harness.verdicts(),
            vec![
                Verdict::AsSent,
                Verdict::Target(Target {
                    path: "/hls/b.mp4/master%23two".into(),
                    query: Vec::new(),
                }),
                Verdict::AsSent,
            ]
        );
        let headers = harness.exact_headers();
        assert_eq!(headers.len(), 3);
        let authorization = |entry: &HeaderLines| {
            entry
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(b"authorization"))
                .map(|(_, value)| value.clone())
        };
        assert_eq!(authorization(&headers[0]), Some(b"Bearer one".to_vec()));
        assert_eq!(authorization(&headers[1]), Some(b"Bearer two".to_vec()));
        assert_eq!(authorization(&headers[2]), Some(b"Bearer three".to_vec()));
    }

    #[test]
    fn d1_bare_lf_trailers_resync_at_the_next_request() {
        // D1: a bare-LF field line and a bare-LF blank terminator. Go accepts
        // both (textproto's bufio.ReadLine), so the two pipelined requests
        // after the body must be served with their own verdicts and headers.
        let mut harness = Harness::new();
        let input = chunked_post(b"X-T: v\n\n", AFTER_TRAILER);
        let out = String::from_utf8(harness.feed(&input)).unwrap();
        // hyper sees the canonical empty trailer block, then the next head.
        assert!(
            out.starts_with(
                "POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer one\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\nGET /hls/b.mp4/master%23two HTTP/1.1\r\n"
            ),
            "{out}"
        );
        assert_after_trailer(&harness, Phase::Head);

        // An empty trailer spelled with a bare LF only.
        let mut harness = Harness::new();
        harness.feed(&chunked_post(b"\n", AFTER_TRAILER));
        assert_after_trailer(&harness, Phase::Head);

        // Two bare-LF field lines, the first of them with the same name twice.
        let mut harness = Harness::new();
        harness.feed(&chunked_post(b"X-T: v\nX-T: w\nX-U: z\n\n", AFTER_TRAILER));
        assert_after_trailer(&harness, Phase::Head);

        // Go's fast path: `Peek(2)` sees CRLF, consumes exactly two bytes, and
        // the *third* CRLF is the next request's empty line. net/http answers
        // that empty line 400 — or, after a POST, drops it (RFC 7230's
        // tolerance, four leading CR/LF bytes). The POST here is chunked, and
        // the tolerance still applies, so the requests are served.
        let mut harness = Harness::new();
        harness.feed(&chunked_post(b"\r\n\r\n", AFTER_TRAILER));
        let verdicts = harness.verdicts();
        assert_eq!(verdicts.len(), 3, "{verdicts:?}");
    }

    #[test]
    fn d2_obs_fold_trailer_is_accepted() {
        // D2: textproto joins the continuation with one space. hyper's trailer
        // parser calls the second line an invalid header name, so the folded
        // trailer must never reach it.
        let mut harness = Harness::new();
        let out = harness.feed(&chunked_post(b"X-T: a\r\n b\r\n\r\n", AFTER_TRAILER));
        assert!(!out.windows(3).any(|w| w == b" b "), "{out:?}");
        assert_after_trailer(&harness, Phase::Head);

        // A continuation on the first line has no field to join: Go's
        // "malformed MIME header initial line".
        let mut harness = Harness::new();
        harness.feed(&chunked_post(b" b\r\n\r\n", AFTER_TRAILER));
        assert_eq!(harness.stream.phase, Phase::Poisoned);
        assert_eq!(harness.verdicts(), vec![Verdict::AsSent]);

        // A first line with no colon cannot be folded into a name either.
        let mut harness = Harness::new();
        harness.feed(&chunked_post(b"X-T\r\n : v\r\n\r\n", AFTER_TRAILER));
        assert_eq!(harness.stream.phase, Phase::Poisoned);
    }

    #[test]
    fn d3_space_before_colon_in_trailer_name_is_accepted() {
        // D3: `canonicalMIMEHeaderKey` tolerates a space before the colon (go
        // issue 34540) and keeps the name uncanonicalised. hyper refuses the
        // name, so the transport absorbs it.
        for trailer in [
            &b"X-T : v\r\n\r\n"[..],
            &b"X-T\t: v\r\n\r\n"[..], // tab is not tolerated: 400
        ] {
            let mut harness = Harness::new();
            harness.feed(&chunked_post(trailer, AFTER_TRAILER));
            if trailer[3] == b' ' {
                assert_after_trailer(&harness, Phase::Head);
            } else {
                assert_eq!(harness.stream.phase, Phase::Poisoned);
            }
        }

        // An empty name is not a field; a value may contain a colon.
        for (trailer, accepted) in [
            (&b": v\r\n\r\n"[..], false),
            (&b"X: a: b\r\n\r\n"[..], true),
            (&b"X-T: v\x7f\r\n\r\n"[..], false), // DEL is not a value byte
            (&b"X-T: v\xff\r\n\r\n"[..], true),  // obs-text is
            (&b"X\x01T: v\r\n\r\n"[..], false),
            (&b"X-Tv\r\n\r\n"[..], false), // no colon
        ] {
            let mut harness = Harness::new();
            harness.feed(&chunked_post(trailer, AFTER_TRAILER));
            let want = if accepted {
                Phase::Head
            } else {
                Phase::Poisoned
            };
            assert_eq!(harness.stream.phase, want, "{trailer:?}");
        }
    }

    /// A trailer block of exactly `size` bytes: `X-Big: vvv...` then CRLF CRLF.
    fn sized_trailer(size: usize) -> Vec<u8> {
        let mut payload = b"X-Big: ".to_vec();
        payload.extend(std::iter::repeat_n(b'v', size - payload.len() - 4));
        payload.extend_from_slice(b"\r\n\r\n");
        payload
    }

    #[test]
    fn d4_trailer_terminal_must_end_within_4096_bytes() {
        // D4: `seeUpcomingDoubleCRLF` peeks inside net/http's 4096-byte
        // bufio.Reader, so a `\r\n\r\n` ending at 4096 is accepted and one at
        // 4097 is "suspiciously long trailer after chunked body": the request
        // is answered with `Connection: close` and the next one is not served.
        for (size, accepted) in [(4090, true), (4096, true), (4097, false), (8192, false)] {
            let mut harness = Harness::new();
            harness.feed(&chunked_post(&sized_trailer(size), AFTER_TRAILER));
            if accepted {
                assert_after_trailer(&harness, Phase::Head);
            } else {
                // The first request was already dispatched; nothing after it.
                assert_eq!(harness.stream.phase, Phase::Poisoned, "trailer {size}");
                assert_eq!(harness.verdicts(), vec![Verdict::AsSent], "trailer {size}");
            }
        }

        // The limit counts the whole block, so many small fields over the
        // bound are refused just like one long field.
        let mut many = Vec::new();
        for index in 0..500 {
            many.extend_from_slice(format!("X-{index}: v\r\n").as_bytes());
        }
        many.extend_from_slice(b"\r\n");
        let mut harness = Harness::new();
        harness.feed(&chunked_post(&many, AFTER_TRAILER));
        assert!(many.len() > GO_TRAILER_LIMIT);
        assert_eq!(harness.stream.phase, Phase::Poisoned);
    }

    #[test]
    fn trailer_guard_may_look_past_the_field_block() {
        // The guard only requires *a* `\r\n\r\n` ahead: a bare-LF blank line
        // ends the fields, and the CRLFCRLF that satisfies the guard belongs to
        // the next request's head. Those bytes are buffered before the trailer
        // is parsed, so they are replayed into the head, not dropped.
        let mut harness = Harness::new();
        harness.feed(&chunked_post(b"X-T: v\n\n", AFTER_TRAILER));
        assert_after_trailer(&harness, Phase::Head);

        // With no `\r\n\r\n` anywhere before the 4096-byte bound (a bare-LF
        // trailer followed by nothing), Go errors and closes; so does the port
        // (the read side ends and hyper's body read fails).
        let mut harness = Harness::new();
        harness.feed(&chunked_post(b"X-T: v\n\n", b""));
        assert_eq!(harness.stream.phase, Phase::Trailers);
        assert!(!harness.stream.end_of_input());
        // The request is answered; the missing terminator is hyper's body
        // error, which the service turns into `Connection: close`.
        assert_eq!(harness.verdicts(), vec![Verdict::AsSent]);
        assert_eq!(harness.exact_headers().len(), 1);
    }

    /// net/http's `seeUpcomingDoubleCRLF` is a linear scan: it peeks 4, 5,
    /// 6 … bytes and `bytes.HasSuffix` compares only the last four. The port
    /// keeps that as KMP state (one byte of work per input byte) instead of
    /// rescanning the whole prefix per byte. This pins the state machine
    /// against a full scan, including the overlapping-prefix cases where the
    /// failure fallback is not zero.
    #[test]
    fn double_crlf_guard_matches_a_full_scan() {
        fn naive(bytes: &[u8]) -> Option<usize> {
            bytes
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .map(|at| at + 4)
        }
        let mut cases: Vec<Vec<u8>> = [
            &b""[..],
            b"\r",
            b"\n",
            b"\r\n",
            b"\r\n\r",
            b"\r\n\r\n",
            b"\r\n\r\n\r\n",
            b"\r\r\n\r\n",
            b"\r\n\r\r\n\r\n",
            b"\n\r\n\r\n",
            b"\r\r\r\n\r\n",
            b"\r\n\r\nX",
        ]
        .iter()
        .map(|case| case.to_vec())
        .collect();
        // A deterministic pseudo-random blend of the four interesting bytes,
        // at lengths either side of the reader's buffer.
        let mut state = 0x243f_6a88_85a3_08d3u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u8
        };
        for length in [1usize, 2, 3, 4, 5, 7, 8, 15, 64, 511, 4095, 4096, 8192] {
            for _ in 0..8 {
                cases.push(
                    (0..length)
                        .map(|_| match next() % 4 {
                            0 => b'\r',
                            1 => b'\n',
                            2 => b'a',
                            _ => b'x',
                        })
                        .collect(),
                );
            }
        }
        for bytes in cases {
            let mut matched = 0u8;
            let mut found = None;
            for (index, &byte) in bytes.iter().enumerate() {
                if advance_double_crlf(&mut matched, byte) {
                    found = Some(index + 1);
                    break;
                }
            }
            assert_eq!(found, naive(&bytes), "{bytes:?}");
            // A match is terminal, as in Go (the guard returns as soon as the
            // suffix matches; the stream never feeds it another byte).
            if let Some(end) = found {
                for &byte in &bytes[end..] {
                    assert!(advance_double_crlf(&mut matched, byte), "{bytes:?}");
                }
            }
        }
    }

    /// The guard is linear: a quadratic rescan per byte (the previous
    /// implementation) would compare n²/2 bytes — 8×10¹² for this input, hours
    /// — while one KMP step per byte is milliseconds. The ceiling is 1000× the
    /// linear cost even at an absurd 1 µs per byte, so it only fails a change
    /// that reintroduced the rescan.
    #[test]
    fn double_crlf_guard_is_linear() {
        const LENGTH: usize = 1 << 20;
        let start = std::time::Instant::now();
        let mut matched = 0u8;
        let mut hits = 0usize;
        for index in 0..LENGTH {
            // `"\r\n\r"` repeated: the byte after state 3 is `\r`, so the
            // three-step fallback runs every third byte and the needle never
            // completes. That is the guard's worst case per byte.
            let byte = match index % 3 {
                0 => b'\r',
                1 => b'\n',
                _ => b'\r',
            };
            if advance_double_crlf(&mut matched, byte) {
                hits += 1;
            }
        }
        assert_eq!(hits, 0, "\\r\\n\\r repeated never completes the needle");
        let elapsed = start.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "{LENGTH} guard steps took {elapsed:?}; the scan is not linear"
        );
    }

    /// `transfer.go`'s `fixTrailer`, at the request level: a chunked request
    /// whose `Trailer` header names a reserved key is a plain 400 from
    /// `readTransfer` — after `fixLength`, before `serve`'s version and `Host`
    /// checks. Every row here was recorded from net/http 1.26 (see the
    /// raw-socket matrix in `main.rs` for the same rows end to end).
    #[test]
    fn reserved_trailer_keys_are_refused_like_fix_trailer() {
        let chunked = |extra: &str| {
            format!(
                "POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\
                 Transfer-Encoding: chunked\r\n{extra}\r\n\r\n0\r\n\r\n"
            )
        };
        for extra in [
            "Trailer: Content-Length\r\n",
            "Trailer: content-length\r\n",
            "Trailer: TRAILER\r\n",
            "Trailer: Transfer-Encoding\r\n",
            "Trailer: X-Ok, Content-Length\r\n",
            "Trailer: Content-Length, X-Ok\r\n",
            // An obs-fold makes it one value: "X-Ok, Content-Length".
            "Trailer: X-Ok,\r\n Content-Length\r\n",
            // Two Trailer headers: the bad element need not be in the first.
            "Trailer: X-Ok\r\nTrailer: Trailer\r\n",
        ] {
            let mut harness = Harness::new();
            harness.feed(chunked(extra).as_bytes());
            assert_eq!(
                harness.verdicts(),
                vec![Verdict::Reject(Reject::BadRequest)],
                "{extra:?}"
            );
        }

        // Not reserved, empty, whitespace-only, a trailing comma and a longer
        // name are served: only the three tokens are refused.
        for extra in [
            "Trailer: X-Ok\r\n",
            "Trailer:\r\n",
            "Trailer:  \t \r\n",
            "Trailer: X-Ok,\r\n",
            "Trailer: Content-LengthX\r\n",
        ] {
            let mut harness = Harness::new();
            harness.feed(chunked(extra).as_bytes());
            assert_eq!(harness.verdicts(), vec![Verdict::AsSent], "{extra:?}");
        }

        // readTransfer runs before serve()'s version check, so a bad key on an
        // unsupported version is readTransfer's 400, not 505 …
        let mut harness = Harness::new();
        harness.feed(
            b"POST /hls/a.mp4/master.m3u8 HTTP/2.0\r\nHost: x\r\n\
              Transfer-Encoding: chunked\r\nTrailer: Content-Length\r\n\r\n"
                .as_ref(),
        );
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::Reject(Reject::BadRequest)],
            "a bad trailer key is not 505"
        );

        // … and before the Host requirement, so a bad key on an HTTP/1.1
        // request with no Host is the bare 400, not "missing required Host
        // header" (Go's body differs, so the order is visible on the wire).
        let mut harness = Harness::new();
        harness.feed(
            b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\n\
              Transfer-Encoding: chunked\r\nTrailer: Content-Length\r\n\r\n"
                .as_ref(),
        );
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::Reject(Reject::BadRequest)],
            "a bad trailer key wins over a missing Host"
        );

        // HTTP/0.9 fails protoAtLeast(1,1), so Transfer-Encoding is ignored:
        // the message is not chunked, fixTrailer does not act, and the version
        // check answers 505 (recorded: net/http 505).
        let mut harness = Harness::new();
        harness.feed(
            b"POST /hls/a.mp4/master.m3u8 HTTP/0.9\r\nHost: x\r\n\
              Transfer-Encoding: chunked\r\nTrailer: Trailer\r\n\r\n"
                .as_ref(),
        );
        assert_eq!(
            harness.verdicts(),
            vec![Verdict::Reject(Reject::HttpVersion)],
            "an ignored Transfer-Encoding means no trailer check"
        );

        // HTTP/1.0 ignores the header too, and keeps it in the handler's map
        // (net/http's fixTrailer returns before deleting it).
        let mut harness = Harness::new();
        harness.feed(
            b"POST /hls/a.mp4/master.m3u8 HTTP/1.0\r\nHost: x\r\n\
              Transfer-Encoding: chunked\r\nTrailer: Content-Length\r\n\r\n"
                .as_ref(),
        );
        assert_eq!(harness.verdicts(), vec![Verdict::AsSent]);
        assert_eq!(
            harness.exact_headers().first().and_then(|headers| headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(b"trailer"))
                .map(|(_, value)| value.clone())),
            Some(b"Content-Length".to_vec()),
            "the Trailer header reaches the handler when the message is not chunked"
        );
    }

    #[test]
    fn chunk_size_lines_are_validated_and_reframed() {
        // Go's `readChunkLine`: CRLF, no other CR, at most 4096 bytes with the
        // terminator, trailing OWS trimmed, extension cut at ';' *before* the
        // hex parse, one to sixteen digits. hyper accepts several shapes Go
        // refuses (`5 ;x`, a 17-digit size, a bare LF), and the transport must
        // not let the two disagree about where the body ends.
        let head = b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n";

        // Accepted shapes are emitted in canonical form (upper-case hex is
        // lower-cased, the extension text is dropped).
        for (line, canonical, data) in [
            (&b"5\r\n"[..], &b"5\r\n"[..], &b"hello"[..]),
            (&b"5;x\r\n"[..], &b"5\r\n"[..], &b"hello"[..]),
            (&b"5;ext=1;more\r\n"[..], &b"5\r\n"[..], &b"hello"[..]),
            (&b"5   \r\n"[..], &b"5\r\n"[..], &b"hello"[..]),
            (&b"005\r\n"[..], &b"5\r\n"[..], &b"hello"[..]),
            (&b"A\r\n"[..], &b"a\r\n"[..], &b"0123456789"[..]),
            (&b"a;chunk=1\r\n"[..], &b"a\r\n"[..], &b"0123456789"[..]),
        ] {
            let mut harness = Harness::new();
            let mut input = head.to_vec();
            input.extend_from_slice(line);
            input.extend_from_slice(data);
            input.extend_from_slice(b"\r\n0\r\n\r\n");
            let out = harness.feed(&input);
            let want = [head.as_slice(), canonical, data, b"\r\n0\r\n\r\n"].concat();
            assert_eq!(out, want, "{line:?}");
            assert_eq!(harness.stream.phase, Phase::Head, "{line:?}");
        }

        // Refused shapes become net/http's body error: the handler's answer
        // closes the connection.
        for line in [
            &b"5 ;x\r\n"[..],              // OWS before the extension: "5 " is not hex
            &b"5\t;x\r\n"[..],             // the same with a tab
            &b"5\n"[..],                   // bare LF: errata 7633
            &b" 5\r\n"[..],                // leading space
            &b"+5\r\n"[..],                // sign
            &b"0x5\r\n"[..],               // prefix
            &b"\r\n"[..],                  // empty
            &b"00000000000000005\r\n"[..], // 17 digits: Go's "too large"
        ] {
            let mut harness = Harness::new();
            let mut input = head.to_vec();
            input.extend_from_slice(line);
            input.extend_from_slice(
                b"hello\r\n0\r\n\r\nGET /hls/b.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            );
            harness.feed(&input);
            assert_eq!(harness.stream.phase, Phase::Poisoned, "{line:?}");
            // Nothing after the failed body may be queued as a request.
            assert_eq!(harness.verdicts(), vec![Verdict::AsSent], "{line:?}");
        }

        // The line budget is net/http's bufio buffer: 4096 bytes with the
        // terminator is fine for the extension, 4097 is ErrLineTooLong.
        for (size, accepted) in [(4096usize, true), (4097, false)] {
            let mut line = b"5;".to_vec();
            line.extend(std::iter::repeat_n(b'x', size - line.len() - 2));
            line.extend_from_slice(b"\r\n");
            assert_eq!(line.len(), size);
            let mut harness = Harness::new();
            let mut input = head.to_vec();
            input.extend_from_slice(&line);
            input.extend_from_slice(b"hello\r\n0\r\n\r\n");
            harness.feed(&input);
            let want = if accepted {
                Phase::Head
            } else {
                Phase::Poisoned
            };
            assert_eq!(harness.stream.phase, want, "{size}");
        }

        // `0 ;x` is refused while `0;x` is the terminating chunk: the same
        // trailing-whitespace-then-cut order.
        for (line, accepted) in [(&b"0;x\r\n"[..], true), (&b"0 ;x\r\n"[..], false)] {
            let mut harness = Harness::new();
            let mut input = head.to_vec();
            input.extend_from_slice(b"5\r\nhello\r\n");
            input.extend_from_slice(line);
            input.extend_from_slice(b"\r\n");
            harness.feed(&input);
            let want = if accepted {
                Phase::Head
            } else {
                Phase::Poisoned
            };
            assert_eq!(harness.stream.phase, want, "{line:?}");
        }
    }

    #[test]
    fn chunk_footer_must_be_crlf_and_overhead_is_bounded() {
        // Go reads exactly two bytes after a chunk and requires "\r\n"; a bare
        // LF is "malformed chunked encoding" (hyper agrees, but only after the
        // transport has already mis-framed the rest of the body).
        let head = b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n";
        for footer in [&b"\n"[..], &b"\rX"[..], &b"\r"[..]] {
            let mut harness = Harness::new();
            let mut input = head.to_vec();
            input.extend_from_slice(b"5\r\nhello");
            input.extend_from_slice(footer);
            input.extend_from_slice(
                b"0\r\n\r\nGET /hls/b.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            );
            harness.feed(&input);
            assert_eq!(harness.stream.phase, Phase::Poisoned, "{footer:?}");
        }

        // `chunkedReader.excess`: 16 bytes of overhead per chunk plus twice
        // the data are free; past 16 KiB of padding the body is refused.
        let chunk = b"1;eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\r\nX\r\n";
        for (count, accepted) in [(60usize, true), (300, false)] {
            let mut harness = Harness::new();
            let mut input = head.to_vec();
            for _ in 0..count {
                input.extend_from_slice(chunk);
            }
            input.extend_from_slice(
                b"0\r\n\r\nGET /hls/b.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\n\r\n",
            );
            harness.feed(&input);
            let want = if accepted {
                Phase::Head
            } else {
                Phase::Poisoned
            };
            assert_eq!(harness.stream.phase, want, "{count} chunks");
        }
    }

    #[test]
    fn chunked_framing_is_split_independent() {
        // Every boundary: a whole-input feed, one byte at a time, and a split
        // before each byte must all produce the same canonical bytes, verdicts
        // and exact-header queue.
        let cases: Vec<Vec<u8>> = vec![
            chunked_post(b"X-T: v\r\n\r\n", AFTER_TRAILER),
            chunked_post(b"X-T: v\n\n", AFTER_TRAILER),
            chunked_post(b"X-T: a\r\n b\r\n\r\n", AFTER_TRAILER),
            chunked_post(b"X-T : v\r\n\r\n", AFTER_TRAILER),
            chunked_post(&sized_trailer(GO_TRAILER_LIMIT), AFTER_TRAILER),
            chunked_post(&sized_trailer(GO_TRAILER_LIMIT + 1), AFTER_TRAILER),
            {
                let mut input = b"POST /hls/a.mp4/master.m3u8 HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
                input.extend_from_slice(b"5;x\r\nhello\r\n0;y\r\n\r\n");
                input.extend_from_slice(AFTER_TRAILER);
                input
            },
        ];
        for input in cases {
            let mut whole = Harness::new();
            let want_out = whole.feed(&input);
            let want_verdicts = whole.verdicts();
            let want_headers = whole.exact_headers();
            let want_phase = whole.stream.phase;

            let mut bytewise = Harness::new();
            assert_eq!(bytewise.feed_bytewise(&input), want_out);
            assert_eq!(bytewise.verdicts(), want_verdicts);
            assert_eq!(bytewise.exact_headers(), want_headers);
            assert_eq!(bytewise.stream.phase, want_phase);

            // Every boundary for a small input; a fixed set of boundaries
            // (both ends, the quarters and the 4096-byte trailer edge) for a
            // large one, so the test stays linear in the fixture size.
            let splits: Vec<usize> = if input.len() <= 256 {
                (1..input.len()).collect()
            } else {
                let len = input.len();
                let mut points: Vec<usize> = [1, 2, 3, 4, 5, 8, 16, 32, 64]
                    .into_iter()
                    .chain([len / 4, len / 2, 3 * len / 4])
                    .chain([GO_TRAILER_LIMIT - 1, GO_TRAILER_LIMIT, GO_TRAILER_LIMIT + 1])
                    .chain([len - 5, len - 4, len - 3, len - 2, len - 1])
                    .filter(|&split| split > 0 && split < len)
                    .collect();
                points.sort_unstable();
                points.dedup();
                points
            };
            for split in splits {
                let mut harness = Harness::new();
                let mut out = harness.feed(&input[..split]);
                out.extend(harness.feed(&input[split..]));
                assert_eq!(out, want_out, "split at {split}");
                assert_eq!(harness.verdicts(), want_verdicts, "split at {split}");
                assert_eq!(harness.exact_headers(), want_headers, "split at {split}");
                assert_eq!(harness.stream.phase, want_phase, "split at {split}");
            }
        }
    }
}
