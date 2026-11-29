//! HTTP response policy and dispatch for the local media engine.
use super::{Engine, InitMode, Kind};
use crate::{context::Context, error::Result, source::Id};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub struct Request {
    pub method: String,
    /// The request target's path as sent, still percent-encoded (Go's
    /// `r.URL.EscapedPath()`); the route grammar is parsed from it. An
    /// Authorizer sees the decoded bytes instead (`AuthorizerRequest::path`).
    pub path: String,
    /// The raw query bytes without the `?` (Go's `r.URL.RawQuery`). The
    /// router ignores it; an Authorizer reads it (`AuthorizerRequest::query`).
    pub query: Vec<u8>,
    /// Go's `r.Header`: lower-case names, byte-string values in wire order,
    /// and `get` returning the first value (`Header.Get`).
    pub headers: super::Headers,
    /// Go's `r.Context()`: the request's own lifetime, not the work it starts.
    ///
    /// A transport fills this with a cancelable child
    /// ([`Context::with_cancel`](crate::context::Context::with_cancel)) and
    /// cancels it when the client goes away — net/http cancels `r.Context()`
    /// from the connection's background read (`connReader.backgroundRead` →
    /// `handleReadError` → `cancelCtx`) while the handler runs, and again when
    /// `ServeHTTP` returns. The engine observes it in exactly Go's two places:
    /// the transcode waiter ([`Engine::serve`]) and the "did the request's own
    /// context cause this error" test after dispatch. A cold metadata parse is
    /// **not** aborted (Go detaches the source open and the parse from the
    /// request with `context.WithoutCancel`), so a cancelled request still
    /// finishes a parse it had already started and its lease is released when
    /// the request path returns.
    ///
    /// [`Context::with_cancel`]: crate::context::Context::with_cancel
    pub context: Context,
}
impl Request {
    /// Go's `r.Header.Get`: the first value as bytes, empty when absent.
    fn header(&self, name: &str) -> &[u8] {
        self.headers.get(name).unwrap_or_default()
    }

    /// The first value as text, None when absent or not UTF-8 (Go's parsers
    /// fail on bytes they cannot interpret).
    fn header_str(&self, name: &str) -> Option<&str> {
        self.headers.get_str(name)
    }

    /// Go's `r.Context()`.
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// Install the per-request context a transport cancels on a disconnect;
    /// the builder form of the public field.
    pub fn with_context(mut self, context: Context) -> Request {
        self.context = context;
        self
    }
}
#[derive(Default, Debug)]
pub struct Response {
    pub status: u16,
    /// Go's handler header map (`w.Header()`) before net/http's implicit wire
    /// framing: success responses carry the `Content-Length` `writeResponse`
    /// sets (and the 416 page the one it sets), but an `http.Error` page has
    /// none — Go's `http.Error` deletes `Content-Length`, and net/http's
    /// `chunkWriter` adds it back only when the page fits its 2048-byte
    /// pre-chunk buffer. A transport must apply that rule (see
    /// `crates/vod-cli/src/main.rs`); copying these headers verbatim is not
    /// enough. `Date` is likewise the transport's (net/http sets it unless the
    /// handler did).
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    /// The typed error behind a status >= 400 (Go's RequestEvent.Err).
    pub status_error: Option<crate::error::Error>,
    /// Media time the response covers, for the request hook: a segment or
    /// fragment fills it when its body is built, every other kind leaves it
    /// zero. Go carries the same pair on its `response` struct, so a failed
    /// dispatch reports no window at all (see `handle_request`).
    pub start_ms: u64,
    pub end_ms: u64,
    /// Go's `failBody`: a payload read failed after `writeResponse` had set
    /// the success headers. The failure answers the error page, but Go
    /// discards `http.Error`'s write result and returns `0, err`, so the
    /// request hook reports **0** bytes for this page where a dispatch error
    /// reports `len(err.Error())+1`. Nothing else in the engine sets it.
    pub fail_body: bool,
    /// Go's `emit(0, 0, nil, err)` followed by a return from `ServeHTTP`
    /// without `writeResponse`: the request's own context ended it before any
    /// response was written (the client went away while a transcode segment
    /// was being produced, plan §8, or a handler error *is* the context's
    /// error). No header was chosen and no body was built; the hook sees one
    /// event with status 0, zero bytes, no media window and the context's
    /// error, and no request line is written.
    ///
    /// `status` stays 200 because that is what net/http puts on the wire for a
    /// handler that returns without writing (`finishRequest` writes
    /// `StatusOK` with an empty body), and an embedder that writes the
    /// response as it stands reproduces Go's bytes. A transport that knows the
    /// socket is gone may instead skip the write; both are faithful, and a
    /// half-closed client is the case where the answer is observable.
    pub cancelled: bool,
}
fn error_response(error: &crate::error::Error) -> Response {
    // Go's http.Error writes err.Error() plus a newline; the bytes are what
    // Go would write, including a raw non-UTF-8 path in an *os.PathError.
    let mut body = error.message_bytes().to_vec();
    body.push(b'\n');
    let mut response = Response {
        status: super::status_code(error),
        body,
        status_error: Some(error.clone()),
        ..Default::default()
    };
    response
        .headers
        .insert("content-type".into(), "text/plain; charset=utf-8".into());
    response
        .headers
        .insert("x-content-type-options".into(), "nosniff".into());
    // http.Error deletes Content-Length before writing the page; net/http's
    // chunkWriter decides the wire framing (Content-Length for a page that
    // fits its 2048-byte buffer, chunked above it, close-delimited on
    // HTTP/1.0). Setting it here was a transport-only divergence for pages
    // over 2048 bytes.
    let retry = super::retry_after(error);
    if retry > 0 {
        response
            .headers
            .insert("retry-after".into(), retry.to_string());
    }
    response
}
/// Go's `failBody` (`internal/httpx/server/server.go:535`): the payload read
/// inside `writeResponse` failed *after* the success headers were set. The
/// answer is the read error's own page, with the headers `writeResponse` had
/// already placed that `http.Error` does not overwrite kept (the CORS header),
/// and the ETag of the body that was not sent withdrawn. The event reports 0
/// bytes (`failBody` returns `0, err`, discarding `http.Error`'s write result)
/// so [`Response::fail_body`] carries that distinction.
fn fail_body_response(mut response: Response, error: &crate::error::Error) -> Response {
    // `writeResponse` sets these only after a successful read, so a body that
    // failed never has them on the wire; http.Error owns the rest.
    response.headers.remove("etag");
    response.headers.remove("accept-ranges");
    response.headers.remove("content-range");
    let mut page = error_response(error);
    // The CORS header was set before the read and http.Error leaves it alone,
    // so Go's page carries it. Everything else the error page owns.
    if let Some(cors) = response.headers.remove("access-control-allow-origin") {
        page.headers
            .insert("access-control-allow-origin".into(), cors);
    }
    page.fail_body = true;
    page
}
/// The answer net/http writes when a request target's path has a malformed
/// percent escape: the request is refused before any handler runs, with a
/// fixed short body, `Connection: close` and no `X-Content-Type-Options`
/// (unlike `http.Error`). The dev binary's front end refuses the target before
/// hyper sees the head (`crates/vod-cli/src/transport.rs`), so this is the
/// answer for a `Handler` embedded behind a server that passes such targets
/// through (hyper does).
fn bad_request_target() -> Response {
    let mut response = Response {
        status: 400,
        body: b"400 Bad Request".to_vec(),
        ..Default::default()
    };
    response
        .headers
        .insert("content-type".into(), "text/plain; charset=utf-8".into());
    response.headers.insert("connection".into(), "close".into());
    response
}
/// The answer of a request its own context ended: Go's `emit(0, 0, nil, err)`
/// followed by a return from `ServeHTTP` before `writeResponse`, so no header
/// was chosen and no body was built. net/http's `finishRequest` then writes
/// `200` with an empty body for the handler that wrote nothing, which is why
/// [`Response::status`] stays 200 while [`Response::cancelled`] carries the
/// observation: the hook reports status 0, no bytes, no window and this error,
/// and the request line is suppressed (Go's `logRequest` returns on status 0).
fn cancelled_response(error: &crate::error::Error) -> Response {
    Response {
        status: 200,
        cancelled: true,
        status_error: Some(error.clone()),
        ..Default::default()
    }
}
fn etag_matches(header: &str, etag: &str) -> bool {
    let header = header.trim();
    header == "*"
        || header
            .split(',')
            .any(|member| member.trim().strip_prefix("W/").unwrap_or(member.trim()) == etag)
}
// None means ignore; Err means unsatisfiable.
fn single_range(header: &str, len: usize) -> Option<std::result::Result<(usize, usize), ()>> {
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
        let n: isize = last.parse().ok()?;
        if n <= 0 {
            return None;
        }
        return Some(Ok((len - (n as usize).min(len), len - 1)));
    }
    let start: isize = first.parse().ok()?;
    if start < 0 {
        return None;
    }
    let start = start as usize;
    if start >= len {
        return Some(Err(()));
    }
    if last.is_empty() {
        return Some(Ok((start, len - 1)));
    }
    let end: isize = match last.parse() {
        Ok(n) => n,
        Err(_) => return Some(Err(())),
    };
    if end < start as isize {
        return Some(Err(()));
    }
    Some(Ok((start, (end as usize).min(len - 1))))
}
const RANGE_ERROR: &[u8] = b"<html>\r\n<head><title>416 Requested Range Not Satisfiable</title></head>\r\n<body><center><h1>416 Requested Range Not Satisfiable</h1>cannot satisfy the requested byte range</center></body>\r\n</html>\r\n";
fn success(request: &Request, body: Vec<u8>, content_type: &str) -> Response {
    success_from_reader(request, body.len(), content_type, |start, len| {
        Ok(body[start..start + len].to_vec())
    })
    .unwrap()
}
fn success_from_reader<F>(
    request: &Request,
    size: usize,
    content_type: &str,
    mut read: F,
) -> Result<Response>
where
    F: FnMut(usize, usize) -> Result<Vec<u8>>,
{
    let etag = format!("\"-1-{size:x}\"");
    let mut response = Response {
        status: 200,
        ..Default::default()
    };
    response
        .headers
        .insert("access-control-allow-origin".into(), "*".into());
    response.headers.insert("etag".into(), etag.clone());
    if let Some(inm) = request.header_str("if-none-match") {
        if !inm.is_empty() && etag_matches(inm, &etag) {
            response.status = 304;
            return Ok(response);
        }
    }
    response
        .headers
        .insert("content-type".into(), content_type.into());
    let mut span = (0, size);
    if request.method == "GET"
        && !request.header("range").is_empty()
        && (request.header("if-range").is_empty()
            || request
                .header_str("if-range")
                .is_some_and(|ir| etag_matches(ir, &etag)))
    {
        let range = request
            .header_str("range")
            .and_then(|r| single_range(r, size));
        match range {
            Some(Err(())) => {
                response.status = 416;
                response.body = RANGE_ERROR.to_vec();
                // Go's writeResponse returns RangeNotSatisfiable() with the
                // 416, and the request hook and line report that typed error
                // even though the page was written. It is not an error page
                // (http.Error never wrote it), so the status is 416 and the
                // body is the whole range page.
                response.status_error = Some(super::range_not_satisfiable());
                response.headers.remove("etag");
                response
                    .headers
                    .insert("content-type".into(), "text/html".into());
                response
                    .headers
                    .insert("content-range".into(), format!("bytes */{size}"));
            }
            Some(Ok((start, end))) => {
                response.status = 206;
                span = (start, end - start + 1);
                response.headers.insert(
                    "content-range".into(),
                    format!("bytes {start}-{end}/{size}"),
                );
            }
            None => {}
        }
    }
    if response.status == 200 {
        response
            .headers
            .insert("accept-ranges".into(), "bytes".into());
    }
    let length = if response.status == 416 {
        response.body.len()
    } else {
        span.1
    };
    if request.method == "GET" && response.status != 416 {
        match read(span.0, span.1) {
            Ok(body) => response.body = body,
            // Go reads the body inside writeResponse, after the success
            // headers are set: a failed read answers through failBody, not
            // through the dispatch error path.
            Err(error) => return Ok(fail_body_response(response, &error)),
        }
    }
    response
        .headers
        .insert("content-length".into(), length.to_string());
    Ok(response)
}

impl Engine {
    fn attachment_response(
        &self,
        ctx: &Context,
        request: &Request,
        route: &super::Route,
    ) -> Result<Response> {
        let id = Id::new(route.id.as_slice());
        // Go's ServeHTTP loads the asset with `r.Context()`: the lease is the
        // request's, and the source open/parse stays detached from it.
        let lease = self.load_asset_id(ctx, &id)?;
        let file = lease.file();
        if lease.asset().format != crate::media::FormatId::MKV {
            return Err(super::not_found(format!(
                "no attachments in {}",
                crate::gofmt::quote_bytes(id.as_bytes())
            )));
        }
        let extra = crate::mkv::read_extra(file.size(), |offset, buf| {
            let (n, _) = file.read_at(buf, offset);
            n == buf.len()
        });
        let attachment = extra
            .attachments
            .get(route.attachment_index)
            .ok_or_else(|| {
                super::not_found(format!(
                    "attachment {} of {}",
                    route.attachment_index,
                    crate::gofmt::quote_bytes(id.as_bytes())
                ))
            })?;
        super::check_attachment_size(attachment.size_bytes)?;
        let mime = String::from_utf8_lossy(attachment.mime_type.as_bytes());
        let mime = super::attachment_mime(&mime);
        success_from_reader(
            request,
            attachment.size_bytes as usize,
            mime,
            |start, len| {
                let bytes = self
                    .counters
                    .read_at(
                        file,
                        (attachment.offset + start as i64) as u64,
                        len as u64,
                        true,
                        crate::media::READ_FLAG_ALLOW_EMPTY_READ,
                    )
                    .map_err(|err| {
                        if err.is(&crate::source::ERR_CHANGED) {
                            self.cache.invalidate(&id);
                            super::unavailable(format!(
                                "source changed while reading {}",
                                crate::gofmt::quote_bytes(id.as_bytes())
                            ))
                        } else {
                            err
                        }
                    })?;
                if bytes.len() != len {
                    return Err(super::not_found(format!(
                        "attachment of {} is truncated",
                        crate::gofmt::quote_bytes(id.as_bytes())
                    )));
                }
                Ok(bytes)
            },
        )
    }
    fn dispatch_request(
        &self,
        ctx: &Context,
        path: &str,
    ) -> Result<(Vec<u8>, &'static str, (u64, u64))> {
        let route = super::parse_route(path)?;
        let transcode_token = route
            .tokens
            .as_ref()
            .is_some_and(|t| t.transcode.is_some() || t.audio_transcode.is_some());
        // Go has one gate for both kinds (`route.Transcode != nil ||
        // route.AudioTranscode != nil`) with one message, so a `-qa` request on
        // an engine without transcoding answers exactly like a `-q` one.
        if transcode_token && self.transcode.is_none() {
            return Err(super::unsupported_transcode("transcoding is not enabled"));
        }
        let id = Id::new(route.id.as_slice());
        let lease = self.load_asset_id(ctx, &id)?;
        let asset = lease.asset();
        // The media window is reported with the body, from the same loaded
        // asset: a second load after the fact could see a different file and
        // would report a window for a request that failed.
        let mut window = (0, 0);
        // A Cues-loaded Matroska asset reads its timeline constants before a
        // request that needs its key-frame grid or its frames.
        if let Some(lazy) = &asset.mkv_lazy {
            let needs = match route.kind {
                Kind::HlsTs | Kind::HlsFmp4 | Kind::DashFragment | Kind::DashWebmFragment => true,
                Kind::HlsIndex => {
                    route.proto == super::Proto::HlsFmp4
                        || super::serve_tracks(
                            &route,
                            asset.format,
                            &asset.tracks,
                            &asset.subtitle_offer(),
                        )
                        .is_ok_and(|t| super::hls_segments_aligned(&route, &t))
                }
                _ => false,
            } || self.subtitle_needs_timeline(&route, asset);
            if needs {
                lazy.timeline(&self.counters, lease.file(), self.ignore_edit_list)?;
            }
            // The whole WebVTT document (DASH) waits for the embedded
            // subtitle build. Segments come from the windows read
            // (`segment_blocks`), and manifests and playlists from metadata.
            if route.kind == Kind::DashVtt {
                self.lazy_subtitles(&lease)?;
            }
        }
        let body = match route.kind {
            Kind::HlsMaster => Ok((
                self.hls_master_body(&route, asset)?,
                crate::hls::CONTENT_TYPE_M3U8,
            )),
            Kind::HlsIndex => Ok((
                self.hls_index_body(&route, asset)?,
                crate::hls::CONTENT_TYPE_M3U8,
            )),
            Kind::HlsIframes => Ok((
                self.iframe_body(&route, asset)?,
                crate::hls::CONTENT_TYPE_M3U8,
            )),
            Kind::HlsInit => self.init_body(InitMode::Hls, &route, asset),
            Kind::DashInit => self.init_body(InitMode::Dash, &route, asset),
            Kind::HlsFmp4 | Kind::DashFragment => {
                window = self.segment_window(&route, asset);
                self.fragment_body(&route, &lease)
            }
            Kind::HlsTs => {
                // The window follows the resolved container, not the muxer:
                // a .ts URL on the hlsfmp4 location reports the aligned grid
                // while the body itself is muxed on the nominal one, exactly
                // like Go's withWindow + TSBody pairing.
                window = self.segment_window(&route, asset);
                self.ts_body(&route, &lease)
            }
            Kind::DashManifest => Ok((
                self.dash_manifest_body(&route, asset)?,
                "application/dash+xml",
            )),
            Kind::DashWebmInit => self.webm_init_body(&route, asset),
            Kind::DashWebmFragment => {
                window = self.segment_window(&route, asset);
                self.webm_fragment_body(&route, &lease)
            }
            Kind::HlsVtt => self.subtitle_segment_body(&route, &lease),
            Kind::HlsAss => self.ass_segment_body(&route, &lease),
            Kind::SubtitleAssHead => self.ass_head_body(&route, asset),
            Kind::DashVtt => self.subtitle_file_body(&route, asset),
            Kind::SubtitleAss => self.raw_subtitle_body(&route, &lease, false),
            Kind::SubtitlePgs => self.raw_subtitle_body(&route, &lease, true),
            Kind::HlsEncryptionKey => Err(super::bad_request("unidentified request")),
            Kind::DashTtml => {
                super::serve_tracks(&route, asset.format, &asset.tracks, &asset.subtitle_offer())?;
                Err(super::not_found("subtitles are not implemented yet (T9)"))
            }
            _ => Err(super::not_implemented("request is not implemented yet")),
        };
        body.map(|(body, content_type)| (body, content_type, window))
    }
    pub fn handle_request(self: &std::sync::Arc<Self>, request: &Request) -> Response {
        let (response, completion) = self.serve(request);
        // The caller takes the whole response, so this is Go's `(status,
        // len(body), nil)`: the line (and the hook, when the route parsed)
        // fires once, now. A transport that writes the body itself calls
        // `serve` and completes when the write is done.
        if let Some(completion) = completion {
            completion.complete();
        }
        response
    }
    /// Serve one request and return the response plus the completion step that
    /// fires `OnRequest` and the request line.
    ///
    /// Nothing is reported yet: Go's hook and line run after `writeResponse`,
    /// so the caller writes the response body and then calls
    /// [`super::RequestCompletion::complete`] (or [`complete_with`] for a
    /// partial/failed write or a client that went away). `None` means net/http
    /// answered before the route parser (a CORS preflight, a non-GET/HEAD
    /// method, a malformed target), which Go reports with neither a hook event
    /// nor a line. A route that does not parse gets a completion for its line
    /// but no hook event, as in Go; its event and line report **0** bytes while
    /// [`super::RequestCompletion::intended_bytes`] carries the error page's
    /// wire length for the transport's framing.
    ///
    /// [`Engine::handle_request`] is this plus an immediate `complete`.
    ///
    /// [`complete_with`]: super::RequestCompletion::complete_with
    pub fn serve(
        self: &std::sync::Arc<Self>,
        request: &Request,
    ) -> (Response, Option<super::RequestCompletion>) {
        // The request's reads stop when the request is cancelled (see
        // `source::with_read_context`).
        crate::source::with_read_context(&request.context, || self.serve_request(request))
    }
    fn serve_request(
        self: &std::sync::Arc<Self>,
        request: &Request,
    ) -> (Response, Option<super::RequestCompletion>) {
        let started = std::time::Instant::now();
        // net/http validates the request target before ServeHTTP: a malformed
        // percent escape in the path is a transport-level 400, not a route
        // error, and no hook event is emitted because no item was parsed.
        if super::invalid_percent_escape(&request.path) {
            return (bad_request_target(), None);
        }
        if request.method == "OPTIONS"
            && !request.header("origin").is_empty()
            && !request.header("access-control-request-method").is_empty()
        {
            let mut response = Response {
                status: 204,
                ..Default::default()
            };
            for (name, value) in [
                ("access-control-allow-origin", "*"),
                ("access-control-allow-methods", "GET, HEAD, OPTIONS"),
                ("access-control-max-age", "86400"),
                ("vary", "Access-Control-Request-Headers"),
            ] {
                response.headers.insert(name.into(), value.into());
            }
            let headers = String::from_utf8_lossy(request.header("access-control-request-headers"));
            response.headers.insert(
                "access-control-allow-headers".into(),
                if headers.is_empty() {
                    "Range, If-None-Match, If-Range, Authorization".to_string()
                } else {
                    headers.into_owned()
                },
            );
            return (response, None);
        }
        if request.method != "GET" && request.method != "HEAD" {
            return (
                error_response(&super::bad_request("method not allowed")).with_status(405),
                None,
            );
        }
        let route = match super::parse_route(&request.path) {
            Ok(route) => route,
            // No item ID was parsed, so there is nothing to report: a hook
            // event with an empty ID would be noise, not an observation.
            // The request line still goes out, with the error's status.
            Err(error) => {
                let mut response = error_response(&error);
                // Go's parse-failure branch writes the `http.Error` page and
                // then calls `logRequest` directly with an event whose `Bytes`
                // it never fills in (`server.go:157-168`, no `emit` call), so
                // the hook and the line report **0** bytes — for GET too. The
                // wire still carries the page: net/http frames the buffered
                // page, including a HEAD's `Content-Length`, so the completion
                // keeps the wire length separately and clears a HEAD body (an
                // embedder must never see one).
                let wire_bytes = response.body.len() as i64;
                if request.method == "HEAD" {
                    response.body.clear();
                }
                let event = super::RequestEvent {
                    status: response.status,
                    bytes: 0,
                    duration: started.elapsed(),
                    err: Some(error),
                    ..Default::default()
                };
                // Go writes the line for a route that never parsed but does
                // NOT fire OnRequest: an event with an empty ID would be
                // noise, not an observation of an item (server.go:157-168).
                // The completion still owns the one line.
                return (
                    response,
                    Some(super::RequestCompletion::new(
                        event,
                        wire_bytes,
                        request.method.clone(),
                        started,
                        None,
                        self.logger().clone(),
                    )),
                );
            }
        };
        let id = Id::new(route.id.as_slice());
        let kind = super::request_kind(route.kind).to_string();
        let segment = if kind == "segment" {
            route
                .tokens
                .as_ref()
                .map_or(0, |t| i64::from(t.segment_index) + 1)
        } else {
            0
        };
        let has_range = !request.header("range").is_empty();
        let mut response = if let Some(authorizer) = self.authorizer.clone() {
            let auth_request = super::AuthorizerRequest {
                method: request.method.clone(),
                path: super::percent_decode(&request.path),
                query: request.query.clone(),
                headers: request.headers.clone(),
            };
            match authorizer(&auth_request, &id) {
                Ok(()) => self.dispatch_parsed(request, &route),
                Err(error) => deny_response(&error),
            }
        } else {
            self.dispatch_parsed(request, &route)
        };
        // Go's ServeHTTP: a handler error *caused by the request's own
        // context* is not a server error. The client went away, so nothing is
        // written: the event carries status 0 and the context's error, and the
        // request line is suppressed. The transcode waiter returns the
        // context's error; a remux parse never does, because Go detaches the
        // source open and the parse from the request (`context.WithoutCancel`
        // in openSource), so a cancelled request still finishes a parse it had
        // already started.
        let context_error = request.context.err();
        if let Some(context_error) = context_error {
            if response
                .status_error
                .as_ref()
                .is_some_and(|err| err.is(&context_error))
            {
                response = cancelled_response(&context_error);
            }
        }
        // Go's error path reports the byte count of the page it built
        // (`len(err.Error())+1`), even for HEAD, while a success HEAD reports
        // 0 because no body is written. Keep the intended length across the
        // HEAD body suppression for the error case. A failBody page is the
        // exception: Go discards http.Error's write result there and reports
        // 0 bytes with the read error.
        let intended = response.body.len() as i64;
        if request.method == "HEAD" {
            response.body.clear();
        }
        let bytes = if response.cancelled || response.fail_body {
            0
        } else if response.status_error.is_some() {
            intended
        } else {
            response.body.len() as i64
        };
        let (start_ms, end_ms) = if response.cancelled {
            // Go's `emit(0, 0, nil, err)` passes no response at all.
            (0, 0)
        } else {
            (response.start_ms, response.end_ms)
        };
        let event = super::RequestEvent {
            id,
            kind,
            segment,
            status: if response.cancelled {
                0
            } else {
                response.status
            },
            bytes,
            range: has_range,
            start_ms,
            end_ms,
            duration: started.elapsed(),
            err: response.status_error.clone(),
        };
        (
            response,
            Some(self.completion(event, intended, request, started)),
        )
    }
    /// The completion step for one route-parsed request: it carries the event
    /// as Go's `emit` builds it and fires the hook and the line when the
    /// transport reports its write result. `wire_bytes` is the response body's
    /// length on the wire, which the HEAD suppression in `serve` leaves out of
    /// the response but not out of the framing.
    fn completion(
        self: &std::sync::Arc<Self>,
        event: super::RequestEvent,
        wire_bytes: i64,
        request: &Request,
        started: std::time::Instant,
    ) -> super::RequestCompletion {
        super::RequestCompletion::new(
            event,
            wire_bytes,
            request.method.clone(),
            started,
            self.on_request.clone(),
            self.logger().clone(),
        )
    }
    fn dispatch_parsed(
        self: &std::sync::Arc<Self>,
        request: &Request,
        route: &super::Route,
    ) -> Response {
        if route
            .tokens
            .as_ref()
            .is_some_and(|t| t.transcode.is_some() || t.audio_transcode.is_some())
            && matches!(
                route.kind,
                Kind::HlsMaster | Kind::HlsIndex | Kind::HlsTs | Kind::HlsFmp4 | Kind::HlsInit
            )
        {
            return self.handle_transcode_route(request, route);
        }
        if route.kind == Kind::Attachment {
            return match self.attachment_response(request.context(), request, route) {
                Ok(response) => response,
                Err(error) => error_response(&error),
            };
        }
        match self.dispatch_request(request.context(), &request.path) {
            Ok((body, content_type, (start_ms, end_ms))) => {
                let mut response = success(request, body, content_type);
                response.start_ms = start_ms;
                response.end_ms = end_ms;
                response
            }
            Err(error) => error_response(&error),
        }
    }
}

/// log_request_line emits Go's one structured line per request through the
/// embedder's logger. A request the client cancelled (status 0) wrote no
/// response and gets no line. The attributes carry no URL, token, query,
/// storage identifier or request body. `write_error` is Go's `werr`: a body
/// write that failed after a success status moves the line to Warn and its
/// text becomes the `err` attribute (a status error still wins, as in Go,
/// where `ev.Err` is the handler error for 4xx/5xx).
pub fn log_request_line(
    logger: &crate::transcode::log::Logger,
    method: &str,
    event: &super::RequestEvent,
    write_error: Option<&str>,
) {
    use crate::transcode::log::{attr, attr_bytes, attr_duration, attr_int};
    if event.status == 0 {
        return;
    }
    let mut attrs = format!(
        "{} {} {} {} {} {}",
        attr("method", method),
        attr_bytes("id", event.id.as_bytes()),
        attr("kind", &event.kind),
        attr_int("status", i64::from(event.status)),
        attr_int("bytes", event.bytes),
        attr_duration("duration", event.duration)
    );
    if event.segment > 0 {
        attrs.push_str(&format!(" {}", attr_int("segment", event.segment)));
    }
    if event.range {
        attrs.push_str(" range=true");
    }
    if let Some(error) = &event.err {
        attrs.push(' ');
        attrs.push_str(&attr("err", error.message()));
    } else if let Some(error) = write_error {
        attrs.push(' ');
        attrs.push_str(&attr("err", error));
    }
    match request_level(event.status, write_error.is_some()) {
        "ERROR" => logger.error("vod: request", &attrs),
        "INFO" => logger.info("vod: request", &attrs),
        "WARN" => logger.warn("vod: request", &attrs),
        _ => logger.debug("vod: request", &attrs),
    }
}

/// requestLevel maps a finished request to its log level: 2xx and 304 are
/// Debug, 4xx Info, 5xx Error, and a body write that failed after a success
/// status is Warn so an embedder can keep the first without the last.
pub(crate) fn request_level(status: u16, write_error: bool) -> &'static str {
    if status >= 500 {
        "ERROR"
    } else if status >= 400 {
        "INFO"
    } else if write_error {
        "WARN"
    } else {
        "DEBUG"
    }
}

/// deny answers an Authorizer refusal with a short status text and no
/// WWW-Authenticate (the media server owns the challenge). The Authorizer's
/// message is deliberately not echoed: it may describe storage or credentials.
fn deny_response(error: &crate::error::Error) -> Response {
    use crate::source;
    use crate::verr;
    let code = if error.is(&verr::ERR_UNAUTHORIZED) {
        401
    } else if error.is(&verr::ERR_FORBIDDEN) {
        403
    } else if error.is(&source::ERR_NOT_FOUND) {
        404
    } else {
        500
    };
    let text = status_text(code);
    let status_error = super::retryable(code, 0, text);
    let mut response = error_response(&status_error);
    response.status_error = Some(error.clone());
    response
}

/// Go's `http.StatusText` for the codes this engine emits; the transport uses
/// it as the HTTP/1 reason phrase so hyper's table cannot rename a status
/// (`416` is "Requested Range Not Satisfiable" in Go, "Range Not Satisfiable"
/// in hyper). `""` means Go has no text for the code.
pub fn status_text(code: u16) -> &'static str {
    match code {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        416 => "Requested Range Not Satisfiable",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "",
    }
}
impl Engine {
    fn handle_transcode_route(
        self: &std::sync::Arc<Self>,
        request: &Request,
        route: &super::Route,
    ) -> Response {
        if self.transcode.is_none() {
            // Go's ServeHTTP answers this before any engine work, with
            // UnsupportedTranscode (404 wrapping ErrUnsupportedFormat).
            return error_response(&super::unsupported_transcode("transcoding is not enabled"));
        }
        let id = Id::new(route.id.as_slice());
        // Go's ServeHTTP: the lease belongs to the request, and the transcode
        // opener detaches its own open from it below.
        let lease = match self.load_asset_id(request.context(), &id) {
            Ok(lease) => lease,
            Err(err) => return error_response(&err),
        };
        let asset = lease.asset();
        let audio = route
            .tokens
            .as_ref()
            .is_some_and(|t| t.audio_transcode.is_some());
        match route.kind {
            Kind::HlsMaster => {
                let body = if audio {
                    self.audio_master_body(route, asset)
                } else {
                    self.transcode_master_body(route, asset)
                };
                match body {
                    Ok(body) => success(request, body, crate::hls::CONTENT_TYPE_M3U8),
                    Err(err) => error_response(&err),
                }
            }
            Kind::HlsIndex => {
                let body = if audio {
                    self.audio_index_body(route, asset)
                } else {
                    self.transcode_index_body(route, asset)
                };
                match body {
                    Ok(body) => success(request, body, crate::hls::CONTENT_TYPE_M3U8),
                    Err(err) => error_response(&err),
                }
            }
            Kind::HlsTs | Kind::HlsFmp4 => {
                match self.transcode_segment_body(request.context(), route, asset, false) {
                    Ok((body, ct, (start_ms, end_ms))) => {
                        let mut response = generated_response(request, body, ct);
                        response.start_ms = start_ms;
                        response.end_ms = end_ms;
                        response
                    }
                    Err(err) => error_response(&err),
                }
            }
            Kind::HlsInit => {
                match self.transcode_segment_body(request.context(), route, asset, true) {
                    Ok((body, ct, _)) => generated_response(request, body, ct),
                    Err(err) => error_response(&err),
                }
            }
            _ => error_response(&super::not_found(
                "transcoding is not supported for this request",
            )),
        }
    }
}

/// generated_response serves generated bytes the way http.ServeContent does:
/// HEAD, Range, Content-Length and CORS, but no validator because the bytes are
/// not reproducible across runs.
fn generated_response(request: &Request, body: Vec<u8>, content_type: &str) -> Response {
    let size = body.len();
    let mut response = Response {
        status: 200,
        ..Default::default()
    };
    response
        .headers
        .insert("access-control-allow-origin".into(), "*".into());
    response
        .headers
        .insert("content-type".into(), content_type.into());
    let mut span = (0, size);
    if request.method == "GET" && !request.header("range").is_empty() {
        let range = request
            .header_str("range")
            .and_then(|r| single_range(r, size));
        match range {
            Some(Err(())) => {
                response.status = 416;
                response.body = RANGE_ERROR.to_vec();
                response.status_error = Some(super::range_not_satisfiable());
                response.headers.remove("etag");
                response
                    .headers
                    .insert("content-type".into(), "text/html".into());
                response
                    .headers
                    .insert("content-range".into(), format!("bytes */{size}"));
                response
                    .headers
                    .insert("content-length".into(), response.body.len().to_string());
                return response;
            }
            Some(Ok((start, end))) => {
                response.status = 206;
                span = (start, end - start + 1);
                response.headers.insert(
                    "content-range".into(),
                    format!("bytes {start}-{end}/{size}"),
                );
            }
            None => {}
        }
    }
    if request.method == "GET" && response.status != 416 {
        response.body = body[span.0..span.0 + span.1].to_vec();
    }
    response
        .headers
        .insert("accept-ranges".into(), "bytes".into());
    response
        .headers
        .insert("content-length".into(), span.1.to_string());
    response
}

impl Response {
    fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    #[test]
    fn attachment_reads_only_the_selected_payload() {
        let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
            return;
        };
        let engine = std::sync::Arc::new(
            Engine::new(
                Arc::new(crate::source::DirSource::new(
                    corpus.to_string_lossy().into_owned(),
                )),
                4000,
            )
            .unwrap(),
        );
        let mut request = Request {
            method: "HEAD".into(),
            path: "/hls/avc_aac_meta.mkv/attachment-0".into(),
            ..Default::default()
        };
        let response = engine.handle_request(&request);
        assert_eq!(response.status, 200);
        engine.counters.reset();
        assert_eq!(engine.handle_request(&request).status, 200);
        assert_eq!(engine.counters.read_bytes().1, 0);
        request.method = "GET".into();
        request.headers.insert("range", "bytes=1-12");
        let response = engine.handle_request(&request);
        assert_eq!((response.status, response.body.len()), (206, 12));
        assert_eq!(engine.counters.read_bytes().1, 12);
        request.headers.insert("if-none-match", "*");
        assert_eq!(engine.handle_request(&request).status, 304);
        assert_eq!(engine.counters.read_bytes().1, 12);
    }
    #[test]
    fn failed_body_read_answers_go_fail_body() {
        // Go's writeResponse sets the success headers, then reads the payload.
        // A read that fails there answers failBody: the read error's page with
        // the CORS header that was already set kept, the ETag withdrawn, and no
        // header the successful path would have added later. The event reports
        // 0 bytes because http.Error's write result is discarded.
        let request = Request {
            method: "GET".into(),
            ..Default::default()
        };
        let error = crate::httpx::not_found("attachment of \"a.mkv\" is truncated");
        let response = success_from_reader(&request, 225, "image/jpeg", |_, _| Err(error.clone()))
            .expect("failBody answers a response, not a dispatch error");
        assert_eq!(response.status, 404);
        assert_eq!(
            response.body, b"attachment of \"a.mkv\" is truncated\n",
            "the error page is http.Error's body"
        );
        assert!(response.fail_body, "Go reports 0 bytes for this page");
        assert_eq!(
            response.status_error.as_ref().map(|error| error.message()),
            Some("attachment of \"a.mkv\" is truncated")
        );
        assert_eq!(
            response
                .headers
                .get("access-control-allow-origin")
                .map(String::as_str),
            Some("*"),
            "the CORS header was set before the read and survives http.Error"
        );
        assert_eq!(
            response.headers.get("content-type").map(String::as_str),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(
            response
                .headers
                .get("x-content-type-options")
                .map(String::as_str),
            Some("nosniff")
        );
        assert_eq!(
            response.headers.get("content-length"),
            None,
            "http.Error deletes Content-Length; net/http's framing adds it back"
        );
        for absent in ["etag", "accept-ranges", "content-range"] {
            assert!(
                !response.headers.contains_key(absent),
                "a failed body read never reaches the header that {absent} belongs to"
            );
        }

        // The 206 path reads the range before Content-Range is set, so it keeps
        // only the CORS header too.
        let mut ranged = Request {
            method: "GET".into(),
            ..Default::default()
        };
        ranged.headers.insert("range", b"bytes=1-12".to_vec());
        let response = success_from_reader(&ranged, 225, "image/jpeg", |_, _| {
            Err(crate::httpx::not_found(
                "attachment of \"a.mkv\" is truncated",
            ))
        })
        .expect("failBody answers a response");
        assert_eq!((response.status, response.fail_body), (404, true));
        assert_eq!(
            response
                .headers
                .get("access-control-allow-origin")
                .map(String::as_str),
            Some("*")
        );
        assert!(!response.headers.contains_key("content-range"));

        // A body the server never sends (HEAD) is not read, so it still answers
        // the 200 head Go writes.
        let head = Request {
            method: "HEAD".into(),
            ..Default::default()
        };
        let response = success_from_reader(&head, 225, "image/jpeg", |_, _| {
            panic!("HEAD does not read the attachment payload")
        })
        .unwrap();
        assert_eq!((response.status, response.fail_body), (200, false));
        assert!(response.body.is_empty());
        assert_eq!(response.headers.get("content-length"), Some(&"225".into()));
        assert!(response.headers.contains_key("etag"));
    }

    #[test]
    fn response_policy_matches_go_server() {
        use std::io::{Read, Write};
        use std::sync::Arc;
        let Some(address) = std::env::var("VOD_TEST_GO_SERVER").ok() else {
            return;
        };
        let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
        let engine = std::sync::Arc::new(
            Engine::new(
                Arc::new(crate::source::DirSource::new(
                    corpus.to_string_lossy().into_owned(),
                )),
                4000,
            )
            .unwrap(),
        );
        let paths = [
            "/hls/avc_aac.mp4/master.m3u8",
            "/hls/avc_aac.mp4/seg-1-v1-a1.ts",
            "/dash/avc_aac_subs.mkv/sub-s1.vtt",
            "/hls/missing/master.m3u8",
            "/hls/avc_aac_meta.mkv/attachment-0",
            "/hls/avc_aac_meta.mkv/attachment-99",
        ];
        for path in paths {
            for (method, header) in [
                ("GET", None),
                ("HEAD", None),
                ("GET", Some(("range", "bytes=1-12"))),
                ("GET", Some(("range", "bytes=999999999-"))),
                ("GET", Some(("if-none-match", "*"))),
            ] {
                let mut request = Request {
                    method: method.into(),
                    path: path.into(),
                    ..Default::default()
                };
                if let Some((name, value)) = header {
                    request.headers.insert(name, value);
                }
                let actual = engine.handle_request(&request);
                let mut stream = std::net::TcpStream::connect(&address).unwrap();
                write!(stream, "{method} {path} HTTP/1.0\r\nHost: localhost\r\n").unwrap();
                if let Some((name, value)) = header {
                    write!(stream, "{name}: {value}\r\n").unwrap();
                }
                write!(stream, "\r\n").unwrap();
                let mut response = Vec::new();
                stream.read_to_end(&mut response).unwrap();
                let end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let text = std::str::from_utf8(&response[..end]).unwrap();
                let status: u16 = text
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .parse()
                    .unwrap();
                assert_eq!(actual.status, status, "{method} {path} {header:?}");
                assert_eq!(actual.body, response[end..], "{method} {path} {header:?}");
                let expected: BTreeMap<_, _> = text
                    .lines()
                    .skip(1)
                    .filter_map(|line| line.split_once(':'))
                    .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
                    .collect();
                for name in [
                    "content-type",
                    "content-length",
                    "etag",
                    "accept-ranges",
                    "content-range",
                    "access-control-allow-origin",
                ] {
                    // `http.Error` deletes Content-Length; net/http's
                    // chunkWriter adds it back for a page that fits its
                    // 2048-byte buffer, and the transport owns that framing.
                    // The DTO must not carry one; Go's wire value is the page
                    // it built (close-delimited above the buffer, and for a
                    // HEAD request the transport derives the length from the
                    // event).
                    if name == "content-length"
                        && actual.status_error.is_some()
                        && actual.status != 416
                        && !actual.headers.contains_key(name)
                    {
                        if method == "GET" {
                            let wire = expected
                                .get(name)
                                .map(|value| value.parse::<usize>().unwrap());
                            let buffered = actual.body.len() <= 2048;
                            assert_eq!(
                                wire,
                                buffered.then_some(actual.body.len()),
                                "{method} {path} {header:?}: {name}"
                            );
                        }
                        continue;
                    }
                    assert_eq!(
                        actual.headers.get(name),
                        expected.get(name),
                        "{method} {path} {header:?}: {name}"
                    );
                }
            }
        }
    }
    #[test]
    fn unparseable_route_reports_zero_event_bytes_and_its_page_on_the_wire() {
        // Go's ServeHTTP answers a route `ParseRoute` rejects with an
        // `http.Error` page, then calls `logRequest` directly with a
        // `RequestEvent` whose ID, kind and **Bytes** it never fills in
        // (`server.go:157-168`) — there is no `emit` call on this path. So the
        // line reports `bytes=0` for GET and HEAD, while net/http still frames
        // the page: the completion's wire length gives HEAD its
        // `Content-Length` (the page fits `bufferBeforeChunkingSize`) and the
        // DTO carries no HEAD body.
        let mut plain = Engine::new(
            Arc::new(crate::source::DirSource::new("/nonexistent".to_string())),
            4000,
        )
        .unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        plain.set_logger(crate::transcode::log::Logger::new({
            let lines = lines.clone();
            Arc::new(move |level: &str, line: &str| {
                lines
                    .lock()
                    .unwrap()
                    .push((level.to_string(), line.to_string()));
            })
        }));
        let hooks = Arc::new(Mutex::new(Vec::new()));
        plain.set_on_request({
            let hooks = hooks.clone();
            Arc::new(move |event: &crate::httpx::RequestEvent| {
                hooks.lock().unwrap().push(event.clone());
            })
        });
        let engine = Arc::new(plain);

        let get = Request {
            method: "GET".into(),
            path: "/nope".into(),
            ..Default::default()
        };
        let (response, completion) = engine.serve(&get);
        let status = response.status;
        assert!((400..500).contains(&status), "path /nope: {status}");
        let page = response.body.clone();
        assert!(!page.is_empty(), "the error page has bytes");
        let completion = completion.expect("a route line is written even when it never parsed");
        assert_eq!(
            completion.intended_bytes(),
            page.len() as i64,
            "the transport frames the page Go buffered"
        );
        completion.complete();

        let head = Request {
            method: "HEAD".into(),
            path: "/nope".into(),
            ..Default::default()
        };
        let (response, completion) = engine.serve(&head);
        let completion = completion.expect("a route line is written even when it never parsed");
        assert_eq!(response.status, status);
        assert!(
            response.body.is_empty(),
            "a HEAD response hands an embedder no body: {:?}",
            String::from_utf8_lossy(&response.body)
        );
        assert!(
            !response.headers.contains_key("content-length"),
            "http.Error deletes it; the transport frames the page it buffered"
        );
        assert_eq!(
            completion.intended_bytes(),
            page.len() as i64,
            "the HEAD wire length is the page net/http buffered"
        );
        completion.complete();
        // A route that never parsed writes its line but fires no hook event:
        // there is no item to observe.
        assert!(hooks.lock().unwrap().is_empty(), "no hook for an empty ID");
        let lines = lines.lock().unwrap();
        assert_eq!(
            lines.len(),
            2,
            "one line per request (GET and HEAD): {lines:?}"
        );
        assert!(
            lines[1].1.contains(&format!("status={status}")),
            "the HEAD line reports the status: {:?}",
            lines[1]
        );
        for (index, line) in lines.iter().enumerate() {
            assert!(
                line.1.contains("bytes=0"),
                "Go's parse-failure event leaves Bytes at 0 (line {index}): {:?}",
                line.1
            );
        }
    }

    #[test]
    fn malformed_percent_escape_matches_go_transport_400() {
        let engine = std::sync::Arc::new(
            Engine::new(
                Arc::new(crate::source::DirSource::new("/nonexistent".to_string())),
                4000,
            )
            .unwrap(),
        );
        // net/http refuses the target before ServeHTTP: even a method that
        // would be a 405, and a preflight, get this answer, and no hook fires.
        for (method, path) in [
            ("GET", "/hls/%zz/master.m3u8"),
            ("POST", "/hls/%zz/master.m3u8"),
            ("OPTIONS", "/hls/a%2/master.m3u8"),
        ] {
            let response = engine.handle_request(&Request {
                method: method.into(),
                path: path.into(),
                ..Default::default()
            });
            assert_eq!(response.status, 400, "{method} {path}");
            assert_eq!(response.body, b"400 Bad Request", "{method} {path}");
            assert_eq!(
                response.headers.get("content-type").map(String::as_str),
                Some("text/plain; charset=utf-8")
            );
            assert_eq!(
                response.headers.get("connection").map(String::as_str),
                Some("close")
            );
            assert!(response.status_error.is_none());
        }
        // A valid escape in the same place still reaches the router.
        let response = engine.handle_request(&Request {
            method: "GET".into(),
            path: "/hls/%ff/master.m3u8".into(),
            ..Default::default()
        });
        assert_eq!(response.status, 404);
    }

    #[test]
    fn error_bodies_write_the_raw_message_bytes() {
        // Go's http.Error writes err.Error() and a newline. A *os.PathError
        // for a name that is not valid UTF-8 carries the raw path bytes.
        let error =
            crate::error::Error::new_bytes(b"read /tmp/a\xffb: input/output error".to_vec());
        let response = error_response(&error);
        assert_eq!(response.status, 500);
        assert_eq!(response.body, b"read /tmp/a\xffb: input/output error\n");
        // Go's http.Error deletes Content-Length; the transport frames it.
        assert!(!response.headers.contains_key("content-length"));
        assert!(response.status_error.is_some());
        // message() stays the lossy text view used by logs and Display.
        assert_eq!(error.message(), "read /tmp/a\u{fffd}b: input/output error");
    }

    #[test]
    fn range_and_conditional_response_policy() {
        let mut req = Request {
            method: "GET".into(),
            ..Default::default()
        };
        req.headers.insert("range", "bytes=2-4");
        let r = success(&req, b"abcdef".to_vec(), "text/plain");
        assert_eq!((r.status, r.body.as_slice()), (206, b"cde".as_slice()));
        assert_eq!(r.headers["content-range"], "bytes 2-4/6");
        req.headers.insert("if-none-match", "W/\"-1-6\"");
        assert_eq!(success(&req, b"abcdef".to_vec(), "text/plain").status, 304);
        req.headers.remove("if-none-match");
        req.headers.insert("range", "bytes=6-");
        let r = success(&req, b"abcdef".to_vec(), "text/plain");
        assert_eq!((r.status, r.body.len()), (416, 197));
        req.method = "HEAD".into();
        let r = success(&req, b"abcdef".to_vec(), "text/plain");
        assert_eq!(
            (r.status, r.body.len(), r.headers["content-length"].as_str()),
            (200, 0, "6")
        );
    }
}
