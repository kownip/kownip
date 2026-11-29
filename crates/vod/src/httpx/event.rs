//! Request and load events: what the engine and the HTTP front end report to
//! an embedding caller (Go's `httpx.RequestEvent` and `httpx.LoadEvent`).
//!
//! Events never carry a URL, a token or a storage identifier.
use crate::error::Error;
use crate::source::Id;
use crate::transcode::log::Logger;
use std::time::Duration;

sentinel!(
    /// ERR_COMPLETION_DROPPED is the error of a request whose
    /// [`RequestCompletion`] was dropped without a write result. The event is
    /// reported as status 0 (no response on the wire), like a cancelled Go
    /// request, and writes no request line.
    pub ERR_COMPLETION_DROPPED, "vod: request completion dropped before a write result"
);

/// RequestEvent describes one served request. `kind` uses the Go names
/// ("master", "index", "iframes", "manifest", "init", "segment", "fragment",
/// "subtitle", "subtitle_ass", "subtitle_pgs", "attachment").
#[derive(Clone, Debug, Default)]
pub struct RequestEvent {
    /// The exact request ID bytes (a non-UTF-8 name is a real ID on Unix).
    pub id: Id,
    pub kind: String,
    /// 1-based segment number for kind "segment", else 0.
    pub segment: i64,
    pub status: u16,
    pub bytes: i64,
    pub range: bool,
    /// Media time covered by a segment/fragment response, else 0.
    pub start_ms: u64,
    pub end_ms: u64,
    pub duration: Duration,
    pub err: Option<Error>,
}

/// LoadEvent describes one metadata load. It fires only on a memory miss,
/// never per request.
#[derive(Clone, Debug, Default)]
pub struct LoadEvent {
    /// The exact request ID bytes.
    pub id: Id,
    pub version: String,
    /// "index" (database hit) or "parse" (read from the file).
    pub source: String,
    /// Set for a Source "parse" of an MKV with an index store: whether the save
    /// succeeded.
    pub index_saved: bool,
    pub read_at_calls: u64,
    pub bytes_read: i64,
    pub duration: Duration,
    pub err: Option<Error>,
}

/// AuthorizerRequest is what an Authorizer sees: Go passes `*http.Request`, and
/// this carries the same method, path, query and headers without the HTTP
/// types.
#[derive(Clone, Debug, Default)]
pub struct AuthorizerRequest {
    pub method: String,
    /// The PERCENT-DECODED request path bytes, i.e. Go's `r.URL.Path`: the
    /// route grammar is parsed from the escaped path, but an Authorizer in Go
    /// inspects the decoded one, and a non-UTF-8 name reaches it as raw bytes
    /// (which `String` cannot carry).
    pub path: Vec<u8>,
    /// The raw query bytes without the `?`, i.e. Go's `r.URL.RawQuery`. Use
    /// [`AuthorizerRequest::query_values`] for Go's `r.URL.Query()`, or
    /// [`AuthorizerRequest::query_get`] for one value.
    pub query: Vec<u8>,
    /// Go's `r.Header`: lower-case names, byte-string values in wire order.
    /// `get` is `Header.Get` (first value); a non-UTF-8 value stays bytes
    /// rather than being dropped.
    pub headers: super::Headers,
}

impl AuthorizerRequest {
    /// The decoded path as text for callers that only compare UTF-8 paths.
    pub fn path_str(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.path)
    }

    /// The raw query as text for callers that only compare UTF-8 queries.
    pub fn query_str(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.query)
    }

    /// Go's `r.URL.Query()`: `url.ParseQuery` over the raw query, with its
    /// exact shape. Keys and values are byte strings (Go strings can hold
    /// invalid UTF-8), a repeated key keeps every value in order, a pair with
    /// a malformed escape or a `;` is dropped, `+` decodes to a space, and a
    /// missing `=` means an empty value.
    pub fn query_values(&self) -> std::collections::BTreeMap<Vec<u8>, Vec<Vec<u8>>> {
        super::parse_query(&self.query)
    }

    /// Go's `r.URL.Query().Get(name)`: the first value of the first pair for
    /// `name`, byte-exact, or None when no pair survives parsing.
    pub fn query_get(&self, name: &str) -> Option<Vec<u8>> {
        self.query_values()
            .get(name.as_bytes())
            .and_then(|values| values.first().cloned())
    }
}

/// The request kind name the Go server reports for a route kind.
pub fn request_kind(kind: super::Kind) -> &'static str {
    use super::Kind;
    match kind {
        Kind::HlsMaster => "master",
        Kind::HlsIndex => "index",
        Kind::HlsIframes => "iframes",
        Kind::DashManifest => "manifest",
        Kind::HlsInit | Kind::DashInit | Kind::DashWebmInit => "init",
        Kind::HlsTs => "segment",
        Kind::HlsFmp4 => "segment",
        Kind::DashFragment | Kind::DashWebmFragment => "fragment",
        Kind::HlsVtt | Kind::DashVtt | Kind::DashTtml => "subtitle",
        Kind::HlsAss => "subtitle_ass_segment",
        Kind::SubtitleAss => "subtitle_ass",
        Kind::SubtitleAssHead => "subtitle_ass_head",
        Kind::SubtitlePgs => "subtitle_pgs",
        Kind::Attachment => "attachment",
        Kind::HlsEncryptionKey => "",
    }
}

/// How one response write finished: Go's `ResponseWriter.Write` result, which
/// is what the request hook and the request line report.
///
/// Go's `writeResponse` reports `(status, n, err)` after the response was
/// written, so the hook's `bytes` is what the transport accepted and its `err`
/// is the write error for a successful status. A transport that writes the
/// response itself tells the engine through this type instead of the engine
/// guessing.
#[derive(Clone, Debug)]
pub enum WriteOutcome {
    /// The whole response reached the client; `bytes` is the body byte count
    /// the transport wrote (0 for HEAD, 304, 204 and an empty body).
    Written { bytes: i64 },
    /// The transport wrote `bytes` body bytes and then failed: Go's `n, err`
    /// from `ResponseWriter.Write`. `bytes` may be 0 when the transport cannot
    /// report a count (hyper does not, so the binary reports 0).
    Failed { bytes: i64, error: Error },
    /// Nothing reached the client: Go's cancelled request, whose event has
    /// status 0, no bytes, no media window and no request line. Use it when the
    /// client went away before the response could be written at all.
    Cancelled { error: Error },
}

impl WriteOutcome {
    /// The whole response was written, `bytes` body bytes of it.
    pub fn written(bytes: i64) -> WriteOutcome {
        WriteOutcome::Written { bytes }
    }

    /// `bytes` body bytes were written, then the write failed.
    pub fn failed(bytes: i64, error: Error) -> WriteOutcome {
        WriteOutcome::Failed { bytes, error }
    }

    /// The client was gone before any byte of the response was written.
    pub fn cancelled(error: Error) -> WriteOutcome {
        WriteOutcome::Cancelled { error }
    }
}

/// The one remaining step of a served request: report what the transport did,
/// and the engine fires `OnRequest` and writes the request line exactly once
/// (Go's `ServeHTTP` does both after `writeResponse`).
///
/// [`super::Engine::serve`] returns one for every request the engine answers
/// after net/http's method checks — including a route that never parsed, whose
/// completion writes the line without firing the hook. The response body is
/// already built, so the caller writes it and then calls
/// [`RequestCompletion::complete`] (whole body) or
/// [`RequestCompletion::complete_with`] (partial write, failed write,
/// cancellation). Dropping it without completing reports an unwritten request
/// (status 0, [`ERR_COMPLETION_DROPPED`], no request line) so a hook still
/// sees exactly one event per served request and no success is invented; an
/// event that already carries a handler error keeps its event fields and line,
/// because Go's error path does not observe the write either.
///
/// Go's own error path never reports a write result, because `http.Error`'s is
/// discarded and `WriteHeader` returns nothing: an event that carries a
/// handler error therefore keeps its status, event byte count and error
/// whatever the outcome says. HEAD, 304 and 204 write no body for the same
/// reason, so their `bytes` stays 0 and a failed head write is not reported.
///
/// The event's byte count and the wire length are not always the same number:
/// a route that never parsed reports **0** bytes on the hook and the line
/// (Go's `logRequest` is called with a `RequestEvent` it never fills in,
/// `server.go:157-168`), while net/http still frames and sends the error page.
/// [`RequestCompletion::intended_bytes`] is the wire length, so the transport
/// can frame the page (including a HEAD's `Content-Length`) without inventing
/// a byte count the hook never saw.
///
/// The value is `Send` so it can live in the transport's body or future; it is
/// not `Clone`, because exactly one completion exists per served request. The
/// hook and the line run synchronously on the thread that completes (or drops)
/// it, which is a transport I/O task when the write result comes from there.
#[must_use = "complete the request so OnRequest and the request line fire exactly once"]
pub struct RequestCompletion {
    pending: Option<PendingRequest>,
}

struct PendingRequest {
    event: RequestEvent,
    /// The response body's length on the wire, independent of the event's byte
    /// count: a route that never parsed reports 0 event bytes but still writes
    /// (or, for HEAD, frames) its error page.
    wire_bytes: i64,
    method: String,
    started: std::time::Instant,
    hook: Option<super::RequestHook>,
    logger: Logger,
}

impl RequestCompletion {
    pub(crate) fn new(
        event: RequestEvent,
        wire_bytes: i64,
        method: String,
        started: std::time::Instant,
        hook: Option<super::RequestHook>,
        logger: Logger,
    ) -> RequestCompletion {
        RequestCompletion {
            pending: Some(PendingRequest {
                event,
                wire_bytes,
                method,
                started,
                hook,
                logger,
            }),
        }
    }

    /// Report that the whole response was written: the body bytes the engine
    /// built (0 for HEAD/304/204, which write none). This is Go's
    /// `(status, n, nil)` result.
    pub fn complete(mut self) {
        let bytes = self
            .pending
            .as_ref()
            .map_or(0, |pending| pending.event.bytes);
        self.finish(WriteOutcome::Written { bytes });
    }

    /// The response body's length on the wire: Go's `RequestEvent.Bytes` for a
    /// parsed route, and the error page's length for a route that never parsed
    /// — including a HEAD, whose body is suppressed but whose `Content-Length`
    /// net/http computes from the page it buffered. That is *not* always the
    /// hook's byte count: a parse failure reports 0 there, exactly as Go's
    /// `logRequest` does (`server.go:157-168`). 0 means no body.
    pub fn intended_bytes(&self) -> i64 {
        self.pending
            .as_ref()
            .map_or(0, |pending| pending.wire_bytes)
    }

    /// Report the transport's result, for a partial or failed write or a
    /// client that went away.
    pub fn complete_with(mut self, outcome: WriteOutcome) {
        self.finish(outcome);
    }

    fn finish(&mut self, outcome: WriteOutcome) {
        if let Some(pending) = self.pending.take() {
            pending.emit(outcome);
        }
    }
}

impl Drop for RequestCompletion {
    fn drop(&mut self) {
        self.finish(WriteOutcome::Cancelled {
            error: ERR_COMPLETION_DROPPED.clone(),
        });
    }
}

impl PendingRequest {
    fn emit(self, outcome: WriteOutcome) {
        let mut event = self.event;
        let mut write_error = None;
        // Go only observes a write result for a body it wrote itself. An error
        // page's `http.Error` result is discarded and a bodiless response's
        // `WriteHeader` reports nothing, so those events keep the status,
        // intended bytes and typed error they were built with.
        if event.err.is_none() && event.bytes > 0 {
            match outcome {
                WriteOutcome::Written { bytes } => event.bytes = bytes,
                WriteOutcome::Failed { bytes, error } => {
                    event.bytes = bytes;
                    let text = error.message().to_string();
                    write_error = Some(text);
                    event.err = Some(error);
                }
                WriteOutcome::Cancelled { error } => {
                    // Go's only status-0 event is the pre-response
                    // cancellation, where it emits with no response at all
                    // (`emit(0, 0, nil, err)`): no bytes, no media window and
                    // no request line.
                    event.status = 0;
                    event.bytes = 0;
                    event.start_ms = 0;
                    event.end_ms = 0;
                    event.err = Some(error);
                }
            }
        }
        event.duration = self.started.elapsed();
        if let Some(hook) = &self.hook {
            hook(&event);
        }
        super::log_request_line(&self.logger, &self.method, &event, write_error.as_deref());
    }
}
