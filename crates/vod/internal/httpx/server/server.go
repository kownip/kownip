// Package server is the HTTP front end over the httpx engine.
//
// It lives in a child package (rather than in httpx itself) for one reason:
// internal/hls imports internal/httpx (its request-descriptor table), so the
// parent package cannot import the HLS manifest builders without an import
// cycle. Everything here is still T8-owned (internal/httpx/**) and cmd/vod
// stays logic-free.
//
// Handler mapping (CONTEXT.md §3 Stage 0: descriptor -> handler):
//
//	HLS index/master -> internal/hls builders; DASH MPD -> internal/dash;
//	fMP4 init + media fragments -> the engine's local builders (v1; T4's
//	internal/mp4 writer API takes over when its bodies land).
//
// WebVTT/TTML/WebM outputs are recognised by the router but only partly
// servable in v1: no subtitle tracks exist in the served assets
// (validate_streams rejects them first), WebM fragments get 501 (WebM writer
// is W7), the iframes playlist gets 404 (it needs the TS-muxer simulation
// sizes from W11). MPEG-TS segments mux in internal/mpegts (M4/W11).
package server

import (
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/vod/internal/dash"
	"github.com/kownip/vod/internal/hls"
	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/segment"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/subtitles"
	"github.com/kownip/vod/internal/transcode/session"
	"github.com/kownip/vod/internal/verr"
)

// Config is the optional server policy. The zero value keeps server.New's
// behaviour (no authorization; the root package wires its own Options here).
type Config struct {
	// Authorize runs on every request the handler serves, after the route has
	// been parsed (so the item ID is known) and before the engine opens the
	// source, so a denial never leaks whether an item exists. The error
	// mapping is in authorizeStatus. Nil allows every request.
	Authorize func(r *http.Request, id string) error

	// OnRequest is called after the response has been fully written, once per
	// request whose route parsed (including authorizer denials). It carries no
	// URL or token. Nil disables it.
	OnRequest func(httpx.RequestEvent)

	// Transcode runs -q requests (B6). Nil disables transcoding: a route that
	// carries a transcode spec is then a 404 wrapping ErrUnsupportedFormat
	// (plan §7.7). The authorizer still runs first, so a denial never starts a
	// run.
	Transcode *session.Manager
}

// Server is the HTTP front end over an httpx Engine.
type Server struct {
	engine *httpx.Engine
	logger *slog.Logger
	config Config
}

// New wires an Engine to HTTP handling with the zero Config.
func New(engine *httpx.Engine, logger *slog.Logger) *Server {
	return NewWithConfig(engine, logger, Config{})
}

// NewWithConfig wires an Engine to HTTP handling with a policy Config.
func NewWithConfig(engine *httpx.Engine, logger *slog.Logger, cfg Config) *Server {
	if logger == nil {
		logger = slog.Default()
	}
	return &Server{engine: engine, logger: logger, config: cfg}
}

// authorizeStatus maps an Authorizer error to its HTTP status. The media
// server owns the authentication challenge (WWW-Authenticate), so a denial
// here is a plain short-text answer.
func authorizeStatus(err error) int {
	switch {
	case errors.Is(err, verr.ErrUnauthorized):
		return http.StatusUnauthorized
	case errors.Is(err, verr.ErrForbidden):
		return http.StatusForbidden
	case errors.Is(err, source.ErrNotFound):
		return http.StatusNotFound
	default:
		return http.StatusInternalServerError
	}
}

const contentTypeMPD = "application/dash+xml"

// response is a fully rendered body with its content type. Bodies are
// assembled in memory so Content-Length is exact (analytic sizing); HEAD,
// Range (206 + Content-Range) and conditional requests are served by
// writeResponse below, which ports the reference's header contract exactly.
type response struct {
	body        []byte
	contentType string
	// startMS/endMS is the media time covered by a segment/fragment body,
	// reported to the request hook. Zero for every other kind.
	startMS, endMS uint64
	// payload, when set, is an attachment: its bytes are not held in body but
	// read range by range as writeResponse sends them.
	payload *httpx.AttachmentPayload
}

// length is the body length in bytes: the payload's size for an attachment.
func (resp *response) length() int {
	if resp.payload != nil {
		return int(resp.payload.Size)
	}
	return len(resp.body)
}

// bytes returns the body bytes [off, off+n), read from the source for an
// attachment and sliced from body otherwise.
func (resp *response) bytes(off, n int) ([]byte, error) {
	if resp.payload != nil {
		return resp.payload.ReadRange(int64(off), int64(n))
	}
	return resp.body[off : off+n], nil
}

// Mux assembles the route table. It deliberately does NOT use http.ServeMux:
// ServeMux cleans request paths and 307-redirects any path containing
// dot-segments, but the reference answers 404 to traversal attempts (H3 case
// "traversal"), so the escaped path must reach the router, which 404s it via
// splitPath. The handler serves paths WITHOUT a prefix (stage 2b); callers
// mount it wherever they like.
func (s *Server) Mux() http.Handler {
	return http.HandlerFunc(s.ServeHTTP)
}

// ServeHTTP routes one request: method check, grammar, asset, filter,
// rescale, dispatch. HEAD is honoured via ServeContent (headers only, no
// body). Only GET and HEAD are served (405 otherwise, mirroring nginx's
// default for a GET-only location).
func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	started := time.Now()
	if isCORSPreflight(r) {
		s.answerPreflight(w, r)
		return
	}
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	route, err := httpx.ParseRoute(r.URL.EscapedPath())
	if err != nil {
		// No item ID was parsed, so there is nothing to report: a hook event
		// with an empty ID would be noise, not an observation of an item.
		// The request line still goes out, with the status the error maps to.
		code := s.writeError(w, r, err)
		s.logRequest(httpx.RequestEvent{
			Status:   code,
			Duration: time.Since(started),
			Err:      err,
		}, r)
		return
	}
	kind := requestKind(route.Kind)
	segment := 0
	if kind == "segment" {
		segment = int(route.SegmentIndex) + 1
	}
	hasRange := r.Header.Get("Range") != ""
	emit := func(status int, written int64, resp *response, err error) {
		ev := httpx.RequestEvent{
			ID:       route.ID,
			Kind:     kind,
			Segment:  segment,
			Status:   status,
			Bytes:    written,
			Range:    hasRange,
			Duration: time.Since(started),
			Err:      err,
		}
		if resp != nil {
			ev.StartMS, ev.EndMS = resp.startMS, resp.endMS
		}
		s.emitRequest(ev)
		s.logRequest(ev, r)
	}

	if s.config.Authorize != nil {
		if aerr := s.config.Authorize(r, route.ID); aerr != nil {
			code := s.deny(w, r, aerr)
			emit(code, int64(len(http.StatusText(code))+1), nil, aerr)
			return
		}
	}
	// Transcoding disabled: a -q route is not servable at all. The check runs
	// after the authorizer (which must answer a denial before any engine work)
	// and before the source is opened.
	if (route.Transcode != nil || route.AudioTranscode != nil) && s.config.Transcode == nil {
		err := httpx.UnsupportedTranscode("transcoding is not enabled")
		code := s.writeError(w, r, err)
		emit(code, int64(len(err.Error())+1), nil, err)
		return
	}
	asset, err := s.engine.LoadAsset(r.Context(), route.ID)
	if err != nil {
		code := s.writeError(w, r, err)
		emit(code, int64(len(err.Error())+1), nil, err)
		return
	}
	// A transcoded segment is produced by ffmpeg and streamed as it becomes
	// available, so it does not go through the in-memory response contract; the
	// init is a small complete body but shares the Manager's cache and its
	// error mapping, so it has its own streaming handler too (B6c).
	if route.Transcode != nil || route.AudioTranscode != nil {
		switch route.Kind {
		case httpx.KindHLSTS, httpx.KindHLSFMP4:
			s.handleTranscodeSegment(w, r, route, asset, emit)
			return
		case httpx.KindHLSInit:
			s.handleTranscodeInit(w, r, route, asset, emit)
			return
		}
	}
	resp, err := s.handle(route, asset)
	if err != nil {
		// The player cancelling a segment request (a seek, a closed tab) is
		// not a server error: nothing is written and the event carries the
		// context error (plan §8).
		if cerr := r.Context().Err(); cerr != nil && errors.Is(err, cerr) {
			emit(0, 0, nil, err)
			return
		}
		code := s.writeError(w, r, err)
		emit(code, int64(len(err.Error())+1), nil, err)
		return
	}
	status, written, werr := s.writeResponse(w, r, resp)
	emit(status, written, resp, werr)
}

// writeError answers an engine or handler failure and returns its status. The
// request line is emitted by the caller with the same error, so nothing is
// logged here.
func (s *Server) writeError(w http.ResponseWriter, r *http.Request, err error) int {
	code := httpx.StatusCode(err)
	if ra, ok := err.(interface{ RetryAfter() int }); ok && ra.RetryAfter() > 0 {
		w.Header().Set("Retry-After", strconv.Itoa(ra.RetryAfter()))
	}
	http.Error(w, err.Error(), code)
	return code
}

// deny answers an Authorizer refusal with a short status text and no
// WWW-Authenticate (the media server owns the challenge). The Authorizer's
// message is deliberately not echoed: it may describe storage or credentials.
func (s *Server) deny(w http.ResponseWriter, r *http.Request, err error) int {
	code := authorizeStatus(err)
	http.Error(w, http.StatusText(code), code)
	return code
}

// emitRequest delivers one request event. It runs after the response was
// written and outside every engine lock.
func (s *Server) emitRequest(ev httpx.RequestEvent) {
	if s.config.OnRequest != nil {
		s.config.OnRequest(ev)
	}
}

// requestLevel maps a finished request to its log level: 2xx and 304 are
// Debug, 4xx Info, 5xx Error, and a body write that failed after a success
// status is Warn so an embedder can keep the first without the last.
func requestLevel(status int, writeErr error) slog.Level {
	switch {
	case status >= http.StatusInternalServerError:
		return slog.LevelError
	case status >= http.StatusBadRequest:
		return slog.LevelInfo
	case writeErr != nil:
		return slog.LevelWarn
	default:
		return slog.LevelDebug
	}
}

// logRequest emits the one structured line per request. A request the client
// cancelled (status 0) wrote no response and gets no line. The attributes
// carry no URL, token or storage identifier.
func (s *Server) logRequest(ev httpx.RequestEvent, r *http.Request) {
	if ev.Status == 0 {
		return
	}
	attrs := []slog.Attr{
		slog.String("method", r.Method),
		slog.String("id", ev.ID),
		slog.String("kind", ev.Kind),
		slog.Int("status", ev.Status),
		slog.Int64("bytes", ev.Bytes),
		slog.Duration("duration", ev.Duration),
	}
	if ev.Segment > 0 {
		attrs = append(attrs, slog.Int("segment", ev.Segment))
	}
	if ev.Range {
		attrs = append(attrs, slog.Bool("range", true))
	}
	if ev.Err != nil {
		attrs = append(attrs, slog.String("err", ev.Err.Error()))
	}
	s.logger.LogAttrs(r.Context(), requestLevel(ev.Status, ev.Err), "vod: request", attrs...)
}

// requestKind names the artifact a route serves, for the request hook. The
// names are the public vocabulary (docs/api.md §5); an encryption-key request
// has no artifact kind and reports "".
func requestKind(k httpx.Kind) string {
	switch k {
	case httpx.KindHLSMaster:
		return "master"
	case httpx.KindHLSIndex:
		return "index"
	case httpx.KindHLSIframes:
		return "iframes"
	case httpx.KindHLSTS, httpx.KindHLSFMP4:
		return "segment"
	case httpx.KindHLSInit, httpx.KindDASHInit, httpx.KindDASHWebMInit:
		return "init"
	case httpx.KindDASHManifest:
		return "manifest"
	case httpx.KindDASHFragment, httpx.KindDASHWebMFragment:
		return "fragment"
	case httpx.KindHLSVTT, httpx.KindDASHVTT, httpx.KindDASHTTML:
		return "subtitle"
	case httpx.KindAttachment:
		return "attachment"
	case httpx.KindSubtitleASS:
		return "subtitle_ass"
	case httpx.KindSubtitlePGS:
		return "subtitle_pgs"
	}
	return ""
}

// vodETag ports the ETag the reference emits via ngx_http_set_etag
// (ngx_http_vod_module.c:1153): nginx's static-file form "%xT-%xO"
// (hex mtime, hex length, quoted) with the mtime unset — a VOD response maps
// no file, so last_modified_time stays -1 and every ETag reads "-1-<hexlen>"
// (measured: a 695-byte body carries "-1-2b7", 0x2b7 == 695). Deterministic
// across restarts (length-derived), hence compared exactly by the suite.
func vodETag(bodyLen int) string {
	return fmt.Sprintf("\"-1-%x\"", bodyLen)
}

// etagMatches reports whether an If-None-Match / If-Range value matches the
// current ETag: "*" matches everything, otherwise any comma-separated
// member comparing equal (strong comparison; weak W/ members compare by
// opaque tag — enough for the suite's exact-replay and bogus cases).
func etagMatches(header, etag string) bool {
	header = strings.TrimSpace(header)
	if header == "*" {
		return true
	}
	for _, m := range strings.Split(header, ",") {
		m = strings.TrimSpace(m)
		m = strings.TrimPrefix(m, "W/")
		if m == etag {
			return true
		}
	}
	return false
}

// singleRange parses one Range header of the forms the suite exercises:
// "bytes=<first>-<last>", "bytes=<first>-", "bytes=-<suffix>". It returns the
// [start, end] byte span (inclusive). ok=false means "ignore the header and
// serve 200" (unknown unit, multi-range, syntactic garbage — a server MAY
// ignore Range, RFC 7233 §3.1; multi-range multipart carries a random
// boundary the suite deliberately does not pin). unsatisfiable=true means
// 416 with Content-Range "bytes */<len>".
func singleRange(header string, length int) (start, end int, ok, unsatisfiable bool) {
	if length == 0 {
		return 0, 0, false, true
	}
	unit, spec, found := strings.Cut(header, "=")
	if !found || strings.TrimSpace(unit) != "bytes" {
		return 0, 0, false, false
	}
	spec = strings.TrimSpace(spec)
	if strings.Contains(spec, ",") {
		return 0, 0, false, false // multi-range: unassertable, serve 200
	}
	first, last, found := strings.Cut(spec, "-")
	first, last = strings.TrimSpace(first), strings.TrimSpace(last)
	if !found {
		return 0, 0, false, false
	}
	// Suffix form: "bytes=-N" serves the last N bytes (clamped to all).
	if first == "" {
		n, err := strconv.Atoi(last)
		if err != nil || n <= 0 {
			return 0, 0, false, false
		}
		if n > length {
			n = length
		}
		return length - n, length - 1, true, false
	}
	s, err := strconv.Atoi(first)
	if err != nil || s < 0 {
		return 0, 0, false, false
	}
	if s >= length {
		return 0, 0, false, true
	}
	if last == "" {
		return s, length - 1, true, false
	}
	e, err := strconv.Atoi(last)
	if err != nil || e < s {
		// "bytes=5-3": unsatisfiable (matches Go ServeContent's 416).
		return 0, 0, false, true
	}
	if e >= length {
		e = length - 1
	}
	return s, e, true, false
}

// rangeNotSatisfiableBody is the 416 error page. Its bytes are ours (the
// suite compares status + Content-Range, not the page — policy "headers"),
// but the suite DOES pin the Content-Length header value (197, nginx's page
// length), so this page is exactly 197 bytes of text/html with an exact
// Content-Length, like the reference's nginx error page. The length coupling
// is pinned by TestRangeNotSatisfiableBodyLen so it cannot drift silently.
func rangeNotSatisfiableBody() []byte {
	return []byte("<html>\r\n<head><title>416 Requested Range Not Satisfiable</title></head>\r\n" +
		"<body><center><h1>416 Requested Range Not Satisfiable</h1>cannot satisfy the requested byte range</center></body>\r\n</html>\r\n")
}

// writeResponse ports the reference's response-header contract
// (ngx_http_vod_send_header, ngx_http_vod_module.c:1090-1174, plus nginx
// core's range/conditional filter behaviour as pinned by tests/http_semantics
// goldens):
//
//   - 200: Content-Type, Content-Length, Accept-Ranges "bytes", ETag,
//     CORS "*". No Last-Modified / Cache-Control / Expires — ever (the
//     reference sends none, so If-Modified-Since is ignored).
//   - HEAD: the GET headers, no body.
//   - If-None-Match hit: 304 with ETag + CORS only, empty body.
//   - Single Range: 206 with Content-Range, the FULL-object ETag, CORS,
//     and NO Accept-Ranges (nginx sends it on 200 only). The bytes are the
//     live slice of the object (the suite re-verifies this per case).
//   - Range + stale If-Range: 200 full (Range ignored).
//   - Unsatisfiable Range: 416 with Content-Range "bytes */<len>".
//
// It reports the status written, the body bytes actually written (0 for a 304
// and for HEAD) and a typed error for a 416, for the request hook.
func (s *Server) writeResponse(w http.ResponseWriter, r *http.Request, resp *response) (status int, written int64, err error) {
	size := resp.length()
	etag := vodETag(size)
	h := w.Header()
	h.Set("Content-Type", resp.contentType)
	h.Set("Access-Control-Allow-Origin", "*")
	h.Set("ETag", etag)

	// If-None-Match precedes Range (a match is 304 even with a Range).
	if inm := r.Header.Get("If-None-Match"); inm != "" && etagMatches(inm, etag) {
		h.Del("Content-Type")
		w.WriteHeader(http.StatusNotModified)
		return http.StatusNotModified, 0, nil
	}

	if r.Method == http.MethodGet {
		if rng := r.Header.Get("Range"); rng != "" {
			// If-Range gates the Range: a match (or its absence) honours
			// it, a stale validator serves 200 full (H3 ifrange_miss).
			// We never emit Last-Modified, so a date If-Range never
			// matches — exactly like the reference, which has no
			// time-based conditional support at all.
			if ir := r.Header.Get("If-Range"); ir == "" || etagMatches(ir, etag) {
				start, end, ok, unsat := singleRange(rng, size)
				switch {
				case unsat:
					ebody := rangeNotSatisfiableBody()
					h.Set("Content-Type", "text/html")
					h.Del("ETag")
					h.Set("Content-Range", fmt.Sprintf("bytes */%d", size))
					h.Set("Content-Length", strconv.Itoa(len(ebody)))
					w.WriteHeader(http.StatusRequestedRangeNotSatisfiable)
					_, _ = w.Write(ebody)
					return http.StatusRequestedRangeNotSatisfiable, int64(len(ebody)), httpx.RangeNotSatisfiable()
				case ok:
					part, err := resp.bytes(start, end+1-start)
					if err != nil {
						return s.failBody(w, r, err)
					}
					h.Del("Accept-Ranges")
					h.Set("Content-Range", fmt.Sprintf("bytes %d-%d/%d", start, end, size))
					h.Set("Content-Length", strconv.Itoa(end-start+1))
					w.WriteHeader(http.StatusPartialContent)
					n, err := w.Write(part)
					return http.StatusPartialContent, int64(n), err
				}
			}
		}
	}

	// 200 (Range absent, ignored, or gated off; HEAD included). The body is read
	// before the status is written, so a failed attachment read still answers.
	var body []byte
	if r.Method == http.MethodGet {
		if body, err = resp.bytes(0, size); err != nil {
			return s.failBody(w, r, err)
		}
	}
	h.Set("Accept-Ranges", "bytes")
	h.Set("Content-Length", strconv.Itoa(size))
	w.WriteHeader(http.StatusOK)
	if r.Method == http.MethodGet {
		n, err := w.Write(body)
		return http.StatusOK, int64(n), err
	}
	return http.StatusOK, 0, nil
}

// failBody answers a body read that failed before any header was written: the
// status is the read error's own, and the ETag of the body that was not sent is
// withdrawn. writeError sets the rest of the error page.
func (s *Server) failBody(w http.ResponseWriter, r *http.Request, err error) (int, int64, error) {
	w.Header().Del("ETag")
	return s.writeError(w, r, err), 0, err
}

// relativeBase is the only base URL the server passes to the manifest
// builders: every artifact of an item lives in the same directory as the
// manifest that references it, so manifests carry bare file names
// (stage 6 part A). The mount path, origin, id and leading slash never appear.
const relativeBase = ""

func (s *Server) handle(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	// A -q route is built by the transcode handlers below. A media segment
	// (.ts or .m4s) and an init segment never reach here (ServeHTTP streams
	// them directly); a .vtt segment keeps the subtitle builder.
	if route.Transcode != nil {
		switch route.Kind {
		case httpx.KindHLSMaster:
			return s.handleTranscodeMaster(route, asset)
		case httpx.KindHLSIndex:
			return s.handleTranscodeIndex(route, asset)
		}
	}
	if route.AudioTranscode != nil {
		switch route.Kind {
		case httpx.KindHLSMaster:
			return s.handleAudioTranscodeMaster(route, asset)
		case httpx.KindHLSIndex:
			return s.handleAudioTranscodeIndex(route, asset)
		}
	}
	switch route.Kind {
	case httpx.KindHLSTS:
		// Segment selection is by filename extension, not by location:
		// .ts muxes MPEG-TS on both HLS locations (measured: identical
		// bytes under /local/hls/ and /local/hlsfmp4/). A subtitle asset
		// still filters first, so .ts on a .vtt answers 404 (VOD_NO_STREAMS
		// on a segment), exactly like the reference.
		body, contentType, err := s.engine.TSBody(route, asset)
		if err != nil {
			return nil, err
		}
		return s.withWindow(route, asset, &response{body: body, contentType: contentType}), nil
	case httpx.KindHLSEncKey:
		// No encryption is configured, so the key route never matches —
		// the reference reports "unidentified request" (400) here.
		return nil, httpx.BadRequest("unidentified request")
	case httpx.KindHLSIframes:
		return s.handleIframe(route, asset)
	case httpx.KindHLSMaster:
		return s.handleHLSMaster(route, asset)
	case httpx.KindHLSIndex:
		return s.handleHLSIndex(route, asset)
	case httpx.KindHLSInit:
		return s.handleHLSInit(route, asset)
	case httpx.KindHLSFMP4:
		return s.handleHLSSegment(route, asset)
	case httpx.KindDASHManifest:
		return s.handleDASHManifest(route, asset)
	case httpx.KindDASHInit:
		return s.handleDASHInit(route, asset)
	case httpx.KindDASHFragment:
		return s.handleDASHFragment(route, asset)
	case httpx.KindDASHWebMInit:
		// W7 owns the bodies (internal/httpx/webm.go); this dispatch is frozen so
		// that W7 and the subtitle workstream do not contend over this file.
		return s.handleDASHWebMInit(route, asset)
	case httpx.KindDASHWebMFragment:
		return s.handleDASHWebMFragment(route, asset)
	case httpx.KindHLSVTT:
		body, contentType, err := s.engine.SubtitleSegmentBody(route, asset)
		if err != nil {
			return nil, err
		}
		// A transcoded stream's cues sit 10 s later on the ffmpeg timeline, so
		// its WebVTT rendition maps them with MPEGTS:900000 (plan D4). Remux
		// bodies are untouched.
		if route.Transcode != nil {
			body = subtitles.WithMPEGTSOffset(body, subtitles.BaseOffsetTicks)
		}
		return &response{body: body, contentType: contentType}, nil
	case httpx.KindDASHVTT:
		body, contentType, err := s.engine.SubtitleFileBody(route, asset)
		if err != nil {
			return nil, err
		}
		return &response{body: body, contentType: contentType}, nil
	case httpx.KindAttachment:
		return s.handleAttachment(route, asset)
	case httpx.KindSubtitleASS:
		body, contentType, err := s.engine.SubtitleASSBody(route, asset)
		if err != nil {
			return nil, err
		}
		return &response{body: body, contentType: contentType}, nil
	case httpx.KindSubtitlePGS:
		body, contentType, err := s.engine.SubtitlePGSBody(route, asset)
		if err != nil {
			return nil, err
		}
		return &response{body: body, contentType: contentType}, nil
	case httpx.KindDASHTTML:
		// No subtitle tracks exist in the served assets; track validation
		// rejects these first (404 for segments, 400 for manifests).
		if _, err := s.engine.ServeTracks(route, asset); err != nil {
			return nil, err
		}
		return nil, httpx.NotFound("subtitles are not implemented yet (T9)")
	}
	return nil, httpx.NotFound("unhandled request")
}

// hlsTracks adapts rescaled media tracks to the hls builder view. Matroska
// carries a real per-track default flag; ISO BMFF has none, so only MKV tells
// the master to follow the container instead of its first-group fallback.
func hlsTracks(asset *httpx.Asset, tracks []media.Track) []*hls.Track {
	containerDefaults := asset != nil && asset.Format == media.FormatIDMKV
	out := make([]*hls.Track, len(tracks))
	for i := range tracks {
		t := hls.TrackFromMediaInfo(&tracks[i].MediaInfo, tracks[i].Index, tracks[i].MediaInfo.CodecName, containerDefaults)
		t.Forced = tracks[i].Forced
		if v := tracks[i].MediaInfo.Video; v != nil && asset != nil {
			// The demuxers leave Video.TransferChr empty, so the master's
			// VIDEO-RANGE needs the source's real HDR signalling.
			t.TransferChr = sourceTransferChr(asset, &tracks[i])
			t.IsDovi = isDoviVideo(v)
		}
		// Embedded text subtitles (Matroska, task B1b; MP4 mov_text, task
		// B1c) are addressed with -t<N>; a side-file .vtt asset keeps its
		// un-tokened URLs.
		t.EmbeddedSubtitle = embeddedSubtitleAsset(asset) &&
			tracks[i].MediaInfo.MediaType == media.MediaTypeSubtitle
		out[i] = &t
	}
	return out
}

// embeddedSubtitleAsset reports whether the asset can carry embedded text
// subtitle renditions: Matroska and ISO BMFF do, a WebVTT side file does not.
func embeddedSubtitleAsset(asset *httpx.Asset) bool {
	return asset != nil && (asset.Format == media.FormatIDMKV || asset.Format == media.FormatIDMP4)
}

// subtitleToken is the DASH track spec of an embedded subtitle track: "t<N>"
// for a Matroska or MP4 subtitle, empty for a side file (whose URL stays
// un-tokened).
func subtitleToken(asset *httpx.Asset, t media.Track) string {
	if !embeddedSubtitleAsset(asset) || t.MediaInfo.MediaType != media.MediaTypeSubtitle {
		return ""
	}
	return "t" + strconv.FormatUint(uint64(t.Index+1), 10)
}

// avTracks filters a served track set down to its audio and video tracks: the
// set that defines the media timeline (and the MPD duration).
func avTracks(tracks []media.Track) []media.Track {
	out := make([]media.Track, 0, len(tracks))
	for i := range tracks {
		switch tracks[i].MediaInfo.MediaType {
		case media.MediaTypeVideo, media.MediaTypeAudio:
			out = append(out, tracks[i])
		}
	}
	return out
}

// hlsContainer selects the HLS container for manifests on this route: the
// fMP4 location forces fMP4 (vod_hls_container_format fmp4 in nginx.conf);
// the TS location selects AUTO, i.e. per-set by first filtered track
// (HEVC video, or sample-AES-CENC, forces fMP4, else MPEG-TS). Port of
// ngx_http_vod_hls_get_container_format
// (reference/nginx-vod-module/ngx_http_vod_hls.c:78-97) with the location's
// configured format; encryption is always none on this server.
func hlsContainer(route *httpx.Route, asset *httpx.Asset, tracks []media.Track) hls.ContainerFormat {
	if route.Proto == httpx.ProtoHLSFMP4 {
		return hls.ContainerFMP4
	}
	return hls.SelectContainerForTracks(hls.ContainerAuto, hlsTracks(asset, tracks), hls.EncNone)
}

func (s *Server) handleHLSMaster(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	tracks, err := s.engine.ServeTracks(route, asset)
	if err != nil {
		return nil, err
	}
	// A subtitle-only asset has no variant to offer: the reference answers
	// 400 here (measured on master.m3u8 over subs_en.vtt). The master
	// builder would fail with "no audio/video tracks"; raising 400
	// directly keeps the status class explicit at the call site.
	hasAV := false
	for i := range tracks {
		if tracks[i].MediaInfo.MediaType == media.MediaTypeVideo ||
			tracks[i].MediaInfo.MediaType == media.MediaTypeAudio {
			hasAV = true
			break
		}
	}
	if !hasAV {
		return nil, httpx.BadRequest("no matching streams were found")
	}
	conf := hls.DefaultConfig()
	base := relativeBase
	ht := hlsTracks(asset, tracks)
	container := hlsContainer(route, asset, tracks)
	if container != hls.ContainerFMP4 {
		// The I-frame gate may open (TS container): fill the key-frame
		// bitrates the reference computes in its master-request parse
		// (PARSE_FLAG_KEY_FRAME_BITRATE). AVC only, matching the builder's
		// row gate; MKV and stss-less MP4 yield 0 (no variant).
		for i := range ht {
			if ht[i].MediaType == media.MediaTypeVideo && ht[i].CodecID == media.CodecAVC {
				ht[i].KeyFrameBitrate = httpx.VideoKeyFrameBitrate(asset, tracks[i])
			}
		}
	}
	// Container follows the location: /local/hls/ selects AUTO (MPEG-TS for
	// AVC/audio, fMP4 for HEVC — the iframe gate opens for TS sets),
	// /local/hlsfmp4/ forces fMP4. Port of
	// ngx_http_vod_hls_get_container_format with conf->container_format from
	// the location (ngx_http_vod_hls.c:78-97; nginx.conf container_format).
	body, err := hls.BuildMasterPlaylist(&hls.MasterParams{
		Conf:              conf,
		BaseURL:           base,
		Tracks:            ht,
		Container:         container,
		MediaTypeVOD:      true,
		ClipCount:         1,
		HasMultiSequences: false,
		DefaultAudio:      route.DefaultAudio,
		DefaultSubtitle:   route.DefaultSubtitle,
	})
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: hls.ContentTypeM3U8}, nil
}

// handleIframe serves the HLS iframe playlist. Port of
// ngx_http_vod_hls_handle_iframe_playlist
// (reference/nginx-vod-module/ngx_http_vod_hls.c:504-571): encryption and
// audio filtering cannot occur on this server (no key configured,
// single-clip assets), so the live gates are the container refusal (fMP4,
// including the forced container on the hlsfmp4 location — VOD_BAD_REQUEST)
// and the simulation itself. Codecs outside the TS mask (VP9/Opus) never
// reach the gate: ServeTracks already refuses them with 400, exactly like
// the reference's validate_streams on a REQUEST_CLASS_OTHER request.
func (s *Server) handleIframe(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	if route.Proto == httpx.ProtoHLSFMP4 {
		return nil, httpx.BadRequest("iframes playlist not supported with fmp4 container")
	}
	tracks, points, target, err := s.engine.IframePlaylist(route, asset)
	if err != nil {
		return nil, err
	}
	if hlsContainer(route, asset, tracks) == hls.ContainerFMP4 {
		return nil, httpx.BadRequest("iframes playlist not supported with fmp4 container")
	}
	conf := hls.DefaultConfig()
	entries := make([]hls.IframeEntry, len(points))
	for i, p := range points {
		entries[i] = hls.IframeEntry{
			SegmentIndex: p.SegmentIndex,
			DurationMs:   p.DurationMs,
			Offset:       p.Offset,
			Size:         p.Size,
		}
	}
	body, err := hls.BuildIframePlaylist(&hls.IframeParams{
		Conf:           conf,
		TargetDuration: target,
		Tracks:         hlsTracks(asset, tracks),
		Entries:        entries,
	})
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: hls.ContentTypeM3U8}, nil
}

// subtitleOnly reports whether the served set consists only of subtitle
// tracks (task B1b): an embedded `index-t2.m3u8` rendition. A side-file WebVTT
// asset reaches handleHLSIndex through the asset.Subtitle branch instead.
func subtitleOnly(tracks []media.Track) bool {
	if len(tracks) == 0 {
		return false
	}
	for i := range tracks {
		if tracks[i].MediaInfo.MediaType != media.MediaTypeSubtitle {
			return false
		}
	}
	return true
}

// handleHLSSubtitleIndex builds the media playlist of one embedded subtitle
// rendition. The segment windows are the media rendition's (the video
// key-frame grid under fMP4, the nominal grid under MPEG-TS), so
// `index-t2.m3u8` lists exactly the seg-N-t2.vtt the A/V playlist would cover
// in each interval; BuildIndexPlaylist emits the .vtt suffix and no MAP for a
// subtitle-only set.
func (s *Server) handleHLSSubtitleIndex(route *httpx.Route, asset *httpx.Asset, tracks []media.Track) (*response, error) {
	// Derive the grid from the A/V rendition of the SAME asset, served
	// through ServeTracks exactly as index-v1-a1.m3u8 is: same track masks
	// (one per A/V type), same timescale normalisation, same duration
	// functions. Subtitles are derived from the MEDIA duration, never from
	// the last cue end, so the rendition cannot drift from the media playlist
	// (a cue at 5.5 s must land in seg-2, and an asset whose cues stop at 4 s
	// still has the media rendition's segments).
	av, avErr := s.engine.MediaRenditionTracks(asset, media.HLSTimescale)
	var durs *segment.SegmentDurations
	var err error
	if route.Transcode != nil {
		// A transcoded stream's segments sit on the fixed encoder grid, not on
		// the remux grid: the rendition playlist must name the same windows.
		total := transcodeVideoDuration(asset)
		if total == 0 {
			return nil, httpx.NotFound("no video stream was found for the transcode grid")
		}
		durs = transcodeDurations(total, uint64(s.engine.SegmentConf().SegmentDuration))
	} else if avErr != nil || len(av) == 0 {
		// No A/V rendition (a subtitle-only asset): fall back to the item's
		// own timeline, as the side-file path does.
		durs, err = s.engine.ManifestDurations(asset)
	} else if hlsContainer(route, asset, av) == hls.ContainerFMP4 {
		durs, err = s.engine.ManifestDurationsForTracksAligned(asset, av)
	} else {
		durs, err = s.engine.ManifestDurationsForTracks(av)
	}
	if err != nil {
		return nil, err
	}
	conf := hls.DefaultConfig()
	base := relativeBase
	ht := hlsTracks(asset, tracks)
	if route.Transcode != nil {
		setTranscodeToken(ht, route.Transcode.Token())
	}
	body, err := hls.BuildIndexPlaylist(&hls.IndexParams{
		Conf:            conf,
		BaseURL:         base,
		SegmentsBaseURL: base,
		Container:       hls.ContainerMPEGTS,
		Set: hls.PlaylistSet{
			Tracks:          ht,
			MediaTypeVOD:    true,
			PresentationEnd: true,
		},
		Durations:          durs,
		MaxSegmentDuration: s.engine.SegmentConf().MaxSegmentDuration,
		Encryption:         hls.EncNone,
	})
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: hls.ContentTypeM3U8}, nil
}

func (s *Server) handleHLSIndex(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	tracks, err := s.engine.ServeTracks(route, asset)
	if err != nil {
		return nil, err
	}
	// An embedded subtitle rendition is a playlist of .vtt files, not a
	// segment stream: it has its own builder and the media grid.
	if subtitleOnly(tracks) {
		return s.handleHLSSubtitleIndex(route, asset, tracks)
	}
	// The segment grid is the max over the SERVED tracks (see
	// ManifestDurationsForTracks).
	var durs *segment.SegmentDurations
	if hlsContainer(route, asset, tracks) == hls.ContainerFMP4 {
		// fMP4 segments start on a video key frame (aligned grid); TS
		// keeps the nominal grid the reference emits.
		durs, err = s.engine.ManifestDurationsForTracksAligned(asset, tracks)
	} else {
		durs, err = s.engine.ManifestDurationsForTracks(tracks)
	}
	if err != nil {
		return nil, err
	}
	conf := hls.DefaultConfig()
	base := relativeBase
	body, err := hls.BuildIndexPlaylist(&hls.IndexParams{
		Conf:            conf,
		BaseURL:         base,
		SegmentsBaseURL: base,
		Container:       hlsContainer(route, asset, tracks),
		Set: hls.PlaylistSet{
			Tracks:          hlsTracks(asset, tracks),
			MediaTypeVOD:    true,
			PresentationEnd: true,
		},
		Durations:          durs,
		MaxSegmentDuration: s.engine.SegmentConf().MaxSegmentDuration,
		Encryption:         hls.EncNone,
	})
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: hls.ContentTypeM3U8}, nil
}

func (s *Server) handleHLSInit(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.InitBody(httpx.InitModeHLS, route, asset)
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: contentType}, nil
}

func (s *Server) handleHLSSegment(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.FragmentBody(route, asset)
	if err != nil {
		return nil, err
	}
	return s.withWindow(route, asset, &response{body: body, contentType: contentType}), nil
}

// handleAttachment serves attachment-<N>: the payload is located by the engine
// and read range by range when writeResponse sends it, so the Content-Type is
// the attachment's own MIME type and nothing is held in body.
func (s *Server) handleAttachment(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	p, err := s.engine.AttachmentPayload(asset, route.AttachmentIndex)
	if err != nil {
		return nil, err
	}
	return &response{contentType: p.MimeType, payload: p}, nil
}

// withWindow attaches the media time the segment/fragment covers, for the
// request hook. It never fails a response: a window the engine cannot compute
// (e.g. a subtitle route) reports zero.
func (s *Server) withWindow(route *httpx.Route, asset *httpx.Asset, resp *response) *response {
	resp.startMS, resp.endMS, _ = s.engine.SegmentWindow(route, asset)
	return resp
}

func (s *Server) handleDASHInit(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.InitBody(httpx.InitModeDASH, route, asset)
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: contentType}, nil
}

func (s *Server) handleDASHWebMInit(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.WebMInitBody(route, asset)
	if err != nil {
		return nil, err
	}
	return &response{body: body, contentType: contentType}, nil
}

func (s *Server) handleDASHWebMFragment(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.WebMFragmentBody(route, asset)
	if err != nil {
		return nil, err
	}
	return s.withWindow(route, asset, &response{body: body, contentType: contentType}), nil
}

func (s *Server) handleDASHFragment(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	body, contentType, err := s.engine.FragmentBody(route, asset)
	if err != nil {
		return nil, err
	}
	return s.withWindow(route, asset, &response{body: body, contentType: contentType}), nil
}

func (s *Server) handleDASHManifest(route *httpx.Route, asset *httpx.Asset) (*response, error) {
	tracks, err := s.engine.ServeTracks(route, asset)
	if err != nil {
		return nil, err
	}
	dt := make([]dash.Track, len(tracks))
	for i := range tracks {
		rfcLang := tracks[i].MediaInfo.Tags.LangStr
		if tracks[i].MediaInfo.MediaType == media.MediaTypeSubtitle {
			// The subtitle AdaptationSet carries lang in ISO-639-2
			// ("eng", set directly by subtitle_parse) while the
			// representation id needs the RFC 5646 short name ("en",
			// lang_get_rfc_5646_name). Media tracks resolve LangStr to
			// the short form in ServeTracks already; subtitles
			// deliberately skip that (see engine.go), so convert here.
			if short, _ := httpx.ResolveRFC5646(rfcLang); short != "" {
				rfcLang = short
			}
		}
		dt[i] = dash.Track{
			Info:                tracks[i].MediaInfo,
			Index:               tracks[i].Index,
			RFC5646Lang:         rfcLang,
			SubtitleToken:       subtitleToken(asset, tracks[i]),
			Frames:              tracks[i].Frames,
			TotalFramesDuration: tracks[i].TotalFramesDuration,
		}
	}
	cfg := dash.DefaultConfig()
	base := relativeBase
	// DASH has no DEFAULT attribute, so the -da<N> selection is expressed by
	// moving that audio track's AdaptationSet to the first audio position.
	defaultAudio := -1
	if route.DefaultAudio > 0 {
		for i := range tracks {
			if tracks[i].MediaInfo.MediaType == media.MediaTypeAudio &&
				int(tracks[i].Index)+1 == route.DefaultAudio {
				defaultAudio = i
				break
			}
		}
	}
	// The -dt<N> selection moves that text set to the first text position.
	defaultSubtitle := -1
	if route.DefaultSubtitle > 0 {
		for i := range tracks {
			if tracks[i].MediaInfo.MediaType == media.MediaTypeSubtitle &&
				int(tracks[i].Index)+1 == route.DefaultSubtitle {
				defaultSubtitle = i
				break
			}
		}
	}
	// Timing carries no clip timeline (nil Durations) for local files —
	// exactly like the reference's media_set (segmenter_get_segment_durations
	// then derives per-type totals via segmenter_get_total_duration, so
	// video gets 3 segments and audio 4 on avc_aac.mp4). TotalDuration feeds
	// only the MPD mediaPresentationDuration header.
	//
	// mediaPresentationDuration is the max over the SERVED A/V tracks, not
	// over the whole asset and never over a subtitle track: for a single-track
	// request the reference reports that track's duration (measured:
	// manifest-v1.mpd on avc_aac.mp4 is PT12.000S video-only, while the asset
	// is 12.021 s because of the longer audio), and a subtitle's own extent
	// must not stretch the timeline (task B1b). A subtitle-only request keeps
	// the asset duration.
	mediaDuration := httpx.TrackSetDurationMillis(tracks)
	// A side-file WebVTT asset has no frame table (its cue bodies come from
	// the parsed document), so ServeTracks' rescale leaves
	// TotalFramesDuration zero and the track set reports no duration. The
	// document's last cue end is the item's extent, which parseSubtitleAsset
	// stored as the asset duration; subs_en.vtt ends at 11.000 s.
	if mediaDuration == 0 && subtitleOnly(tracks) {
		mediaDuration = asset.DurationMillis
	}
	if asset.Format == media.FormatIDMKV ||
		(asset.Format == media.FormatIDMP4 && len(asset.SubDocs) > 0) {
		// An embedded subtitle rendition is not A/V: the MPD duration stays
		// on the media timeline (a t-only request would otherwise report 0,
		// and a subtitle extent must never stretch it). MP4 assets without
		// embedded subtitles and WebVTT side files keep the old expression so
		// the pinned side-file MPD (and G8) is unchanged.
		mediaDuration = httpx.TrackSetDurationMillis(avTracks(tracks))
		if mediaDuration == 0 {
			mediaDuration = httpx.TrackSetDurationMillis(httpx.AVTracks(asset))
		}
		if mediaDuration == 0 {
			mediaDuration = asset.DurationMillis
		}
	}
	out, err := dash.BuildMPD(cfg, s.engine.SegmentConf(), base, dash.Input{
		Type:   media.MediaSetVOD,
		Timing: media.ClipTiming{TotalDuration: mediaDuration},
		Clips:  [][]dash.Track{dt},

		DefaultAudioTrack:    defaultAudio,
		DefaultSubtitleTrack: defaultSubtitle,
	})
	if err != nil {
		return nil, err
	}
	return &response{body: []byte(out), contentType: contentTypeMPD}, nil
}

// isCORSPreflight reports a browser CORS preflight: OPTIONS carrying an Origin
// and an Access-Control-Request-Method. A bare OPTIONS (no preflight headers)
// stays a 405 like every non-GET/HEAD method.
func isCORSPreflight(r *http.Request) bool {
	return r.Method == http.MethodOptions &&
		r.Header.Get("Origin") != "" &&
		r.Header.Get("Access-Control-Request-Method") != ""
}

// answerPreflight answers a preflight with 204 and permissive CORS headers.
// It deliberately runs before the Authorizer and before any item lookup: a
// preflight never carries credentials and must not reveal whether an item
// exists. The actual GET/HEAD that follows is authorised normally, so this
// grants nothing the response headers (ACAO: *) did not already.
func (s *Server) answerPreflight(w http.ResponseWriter, r *http.Request) {
	h := w.Header()
	h.Set("Access-Control-Allow-Origin", "*")
	h.Set("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
	if req := r.Header.Get("Access-Control-Request-Headers"); req != "" {
		h.Set("Access-Control-Allow-Headers", req)
	} else {
		h.Set("Access-Control-Allow-Headers", "Range, If-None-Match, If-Range, Authorization")
	}
	h.Set("Access-Control-Max-Age", "86400")
	h.Add("Vary", "Access-Control-Request-Headers")
	w.WriteHeader(http.StatusNoContent)
}
