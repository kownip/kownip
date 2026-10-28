package server

// Backlog C7: vod logs through the embedder's logger at levels. These tests
// pin the status-to-level mapping, the one-line-per-request rule, the failed
// body write at Warn, the 5xx at Error and the transcode lifecycle lines.

import (
	"context"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/transcode/session"
)

// captureHandler keeps every record at or above level. Its Enabled gate is the
// same contract slog uses, so a filtered-out line never reaches the slice.
type captureHandler struct {
	level slog.Level
	mu    sync.Mutex
	recs  []slog.Record
}

func newCaptureHandler(level slog.Level) *captureHandler {
	return &captureHandler{level: level}
}

func (c *captureHandler) Enabled(_ context.Context, level slog.Level) bool {
	return level >= c.level
}

func (c *captureHandler) Handle(_ context.Context, r slog.Record) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.recs = append(c.recs, r.Clone())
	return nil
}

func (c *captureHandler) WithAttrs([]slog.Attr) slog.Handler { return c }
func (c *captureHandler) WithGroup(string) slog.Handler      { return c }

func (c *captureHandler) records() []slog.Record {
	c.mu.Lock()
	defer c.mu.Unlock()
	return append([]slog.Record(nil), c.recs...)
}

// matching returns the records whose message is exactly msg.
func (c *captureHandler) matching(msg string) []slog.Record {
	var out []slog.Record
	for _, r := range c.records() {
		if r.Message == msg {
			out = append(out, r)
		}
	}
	return out
}

// recordAttr returns one attribute of r.
func recordAttr(r slog.Record, key string) (slog.Value, bool) {
	var (
		val slog.Value
		ok  bool
	)
	r.Attrs(func(a slog.Attr) bool {
		if a.Key == key {
			val, ok = a.Value, true
			return false
		}
		return true
	})
	return val, ok
}

// TestRequestLevelMapping pins the mapping the backlog fixes: 2xx and 304 are
// Debug, 4xx Info, 5xx Error, and a failed body write Warn (even though its
// status line already said 200 or 206).
func TestRequestLevelMapping(t *testing.T) {
	boom := errors.New("boom")
	cases := []struct {
		name   string
		status int
		err    error
		want   slog.Level
	}{
		{"200", http.StatusOK, nil, slog.LevelDebug},
		{"204", http.StatusNoContent, nil, slog.LevelDebug},
		{"206", http.StatusPartialContent, nil, slog.LevelDebug},
		{"304", http.StatusNotModified, nil, slog.LevelDebug},
		{"400", http.StatusBadRequest, nil, slog.LevelInfo},
		{"404", http.StatusNotFound, nil, slog.LevelInfo},
		{"416 range", http.StatusRequestedRangeNotSatisfiable, httpx.RangeNotSatisfiable(), slog.LevelInfo},
		{"500", http.StatusInternalServerError, boom, slog.LevelError},
		{"502", http.StatusBadGateway, boom, slog.LevelError},
		{"503", http.StatusServiceUnavailable, boom, slog.LevelError},
		{"failed body write 200", http.StatusOK, io.ErrClosedPipe, slog.LevelWarn},
		{"failed body write 206", http.StatusPartialContent, io.ErrClosedPipe, slog.LevelWarn},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := requestLevel(tc.status, tc.err); got != tc.want {
				t.Errorf("requestLevel(%d, %v) = %v, want %v", tc.status, tc.err, got, tc.want)
			}
		})
	}
}

// newLoggingRig serves the corpus with a capture logger and no config.
func newLoggingRig(t *testing.T, cap *captureHandler) http.Handler {
	t.Helper()
	engine, err := httpx.NewEngine(source.DirSource{Root: transcodeCorpus(t)}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = engine.Close() })
	return NewWithConfig(engine, slog.New(cap), Config{}).Mux()
}

func serveLogging(h http.Handler, method, target, rangeHeader, ifNoneMatch string) *httptest.ResponseRecorder {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	req := httptest.NewRequestWithContext(ctx, method, target, nil)
	if rangeHeader != "" {
		req.Header.Set("Range", rangeHeader)
	}
	if ifNoneMatch != "" {
		req.Header.Set("If-None-Match", ifNoneMatch)
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	return rec
}

// TestOneRequestLineAtDebug drives a playback session (master, index, two
// segment requests, a 404, a 304) and pins one request line per request, at
// the level of its status.
func TestOneRequestLineAtDebug(t *testing.T) {
	cap := newCaptureHandler(slog.LevelDebug)
	h := newLoggingRig(t, cap)

	master := serveLogging(h, http.MethodGet, "/hls/avc_aac.mp4/master.m3u8", "", "")
	serveLogging(h, http.MethodGet, "/hls/avc_aac.mp4/index.m3u8", "", "")
	serveLogging(h, http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1.ts", "", "")
	serveLogging(h, http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1.ts", "bytes=0-99", "")
	serveLogging(h, http.MethodGet, "/hls/no-such.mp4/master.m3u8", "", "")
	serveLogging(h, http.MethodGet, "/hls/avc_aac.mp4/master.m3u8", "", master.Header().Get("ETag"))

	lines := cap.matching("vod: request")
	if len(lines) != 6 {
		t.Fatalf("request lines = %d, want one per request (6): %+v", len(lines), lines)
	}

	var segments, notFound, notModified int
	for _, r := range lines {
		kind, _ := recordAttr(r, "kind")
		status, _ := recordAttr(r, "status")
		switch {
		case kind.String() == "segment":
			segments++
			if r.Level != slog.LevelDebug {
				t.Errorf("segment line level = %v, want debug", r.Level)
			}
			if status.Int64() != http.StatusOK && status.Int64() != http.StatusPartialContent {
				t.Errorf("segment status = %d", status.Int64())
			}
			if seg, ok := recordAttr(r, "segment"); !ok || seg.Int64() != 1 {
				t.Errorf("segment line carries segment=%v, want 1", seg)
			}
		case status.Int64() == http.StatusNotFound:
			notFound++
			if r.Level != slog.LevelInfo {
				t.Errorf("404 line level = %v, want info", r.Level)
			}
		case status.Int64() == http.StatusNotModified:
			notModified++
			if r.Level != slog.LevelDebug {
				t.Errorf("304 line level = %v, want debug", r.Level)
			}
		}
		if _, ok := recordAttr(r, "path"); ok {
			t.Error("request line carries a path")
		}
	}
	if segments != 2 || notFound != 1 || notModified != 1 {
		t.Errorf("lines: %d segments, %d 404s, %d 304s; want 2, 1, 1", segments, notFound, notModified)
	}
}

// TestRequestErrorLevels pins the two provoked cases: an authorizer failure is
// a 500 and logs at Error, and a body write that fails after a 200 logs at
// Warn.
func TestRequestErrorLevels(t *testing.T) {
	t.Run("5xx", func(t *testing.T) {
		cap := newCaptureHandler(slog.LevelDebug)
		engine, err := httpx.NewEngine(source.DirSource{Root: transcodeCorpus(t)}, 4000)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = engine.Close() })
		h := NewWithConfig(engine, slog.New(cap), Config{
			Authorize: func(*http.Request, string) error { return errors.New("boom") },
		}).Mux()

		rec := serveLogging(h, http.MethodGet, "/hls/avc_aac.mp4/master.m3u8", "", "")
		if rec.Code != http.StatusInternalServerError {
			t.Fatalf("status = %d, want 500", rec.Code)
		}
		lines := cap.matching("vod: request")
		if len(lines) != 1 {
			t.Fatalf("request lines = %d, want 1", len(lines))
		}
		if lines[0].Level != slog.LevelError {
			t.Errorf("500 line level = %v, want error", lines[0].Level)
		}
	})

	t.Run("failed body write", func(t *testing.T) {
		cap := newCaptureHandler(slog.LevelDebug)
		h := newLoggingRig(t, cap)

		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()
		req := httptest.NewRequestWithContext(ctx, http.MethodGet, "/hls/avc_aac.mp4/master.m3u8", nil)
		h.ServeHTTP(&failingWriter{header: http.Header{}}, req)

		lines := cap.matching("vod: request")
		if len(lines) != 1 {
			t.Fatalf("request lines = %d, want 1: %+v", len(lines), lines)
		}
		if lines[0].Level != slog.LevelWarn {
			t.Errorf("failed write line level = %v, want warn", lines[0].Level)
		}
		if status, _ := recordAttr(lines[0], "status"); status.Int64() != http.StatusOK {
			t.Errorf("failed write status = %d, want 200", status.Int64())
		}
	})
}

// failingWriter fails every body write after the headers.
type failingWriter struct {
	header http.Header
	code   int
}

func (w *failingWriter) Header() http.Header  { return w.header }
func (w *failingWriter) WriteHeader(code int) { w.code = code }
func (w *failingWriter) Write([]byte) (int, error) {
	return 0, io.ErrClosedPipe
}

// newCaptureTranscodeRig builds the fake-ffmpeg rig with the capture logger
// wired into both the HTTP front end and the session Manager.
func newCaptureTranscodeRig(t *testing.T, cap *captureHandler, cfg session.Config) *transcodeRig {
	t.Helper()
	cfg.Logger = slog.New(cap)
	return newTranscodeRig(t, transcodeCorpus(t), cfg)
}

func waitForMessage(t *testing.T, cap *captureHandler, msg string, n int) []slog.Record {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for {
		recs := cap.matching(msg)
		if len(recs) >= n {
			return recs
		}
		if time.Now().After(deadline) {
			t.Fatalf("waited for %d %q lines, have %d", n, msg, len(recs))
		}
		time.Sleep(time.Millisecond)
	}
}

// TestTranscodeRunLogLevels pins the run lifecycle: a start and a normal end
// at Info, the ffmpeg spawn at Debug, and exactly one request line for the
// transcoded segment.
func TestTranscodeRunLogLevels(t *testing.T) {
	cap := newCaptureHandler(slog.LevelDebug)
	rig := newCaptureTranscodeRig(t, cap, session.Config{SegmentTimeout: 5 * time.Second})

	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", "") }()
	rig.waitStarts(1)
	waitForMessage(t, cap, "transcode: ffmpeg started", 1)
	if code := rig.reg.get(0).upload("seg-0.ts", strings.NewReader("segment-bytes")); code != http.StatusCreated {
		t.Fatalf("upload answered %d", code)
	}
	rec := <-done
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body.String())
	}

	rig.starter.proc(0).finish(nil, "")
	starts := waitForMessage(t, cap, "transcode: run started", 1)
	ends := waitForMessage(t, cap, "transcode: run ended", 1)
	if starts[0].Level != slog.LevelInfo {
		t.Errorf("start level = %v, want info", starts[0].Level)
	}
	if ends[0].Level != slog.LevelInfo {
		t.Errorf("end level = %v, want info", ends[0].Level)
	}
	if reason, _ := recordAttr(ends[0], "reason"); reason.String() != "finished" {
		t.Errorf("end reason = %q, want %q", reason.String(), "finished")
	}
	if spawn := cap.matching("transcode: ffmpeg started"); spawn[0].Level != slog.LevelDebug {
		t.Errorf("spawn level = %v, want debug", spawn[0].Level)
	}

	lines := cap.matching("vod: request")
	if len(lines) != 1 {
		t.Fatalf("request lines = %d, want 1 for one transcoded segment", len(lines))
	}
	if kind, _ := recordAttr(lines[0], "kind"); kind.String() != "segment" {
		t.Errorf("kind = %q, want segment", kind.String())
	}
}

// TestTranscodeErrorEndLogsWarn pins the failure case: an "error" end is Warn
// and its stderr attribute is the redacted tail, so the loopback token never
// reaches the log.
func TestTranscodeErrorEndLogsWarn(t *testing.T) {
	cap := newCaptureHandler(slog.LevelDebug)
	rig := newCaptureTranscodeRig(t, cap, session.Config{SegmentTimeout: 5 * time.Second})

	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", "") }()
	rig.waitStarts(1)
	rig.starter.proc(0).finish(errors.New("exit status 1"),
		"http://127.0.0.1:9/in/tok1: connection refused\nlast line\n")
	if rec := <-done; rec.Code != http.StatusBadGateway {
		t.Fatalf("status %d, want 502: %s", rec.Code, rec.Body.String())
	}

	recs := waitForMessage(t, cap, "transcode: run failed", 1)
	failed := recs[0]
	if failed.Level != slog.LevelWarn {
		t.Errorf("failed end level = %v, want warn", failed.Level)
	}
	stderr, ok := recordAttr(failed, "stderr")
	if !ok {
		t.Fatal("failed end carries no stderr attribute")
	}
	if strings.Contains(stderr.String(), "tok1") {
		t.Errorf("stderr attribute leaked the run token: %q", stderr.String())
	}
	if !strings.Contains(stderr.String(), "<token>") || !strings.Contains(stderr.String(), "last line") {
		t.Errorf("stderr attribute = %q, want the redacted tail", stderr.String())
	}
	for _, r := range cap.records() {
		if strings.Contains(r.Message, "tok1") {
			t.Errorf("a log message carries the run token: %q", r.Message)
		}
	}
}

// TestTranscodeBusyLogsInfo pins a reject (busy) at Info.
func TestTranscodeBusyLogsInfo(t *testing.T) {
	cap := newCaptureHandler(slog.LevelDebug)
	rig := newCaptureTranscodeRig(t, cap, session.Config{
		MaxConcurrent: 1, SegmentTimeout: 5 * time.Second,
	})

	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh720r3000.ts", "") }()
	rig.waitStarts(1)
	if rec := rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh480r1000.ts", ""); rec.Code != http.StatusServiceUnavailable {
		t.Fatalf("status %d, want 503", rec.Code)
	}

	busy := waitForMessage(t, cap, "transcode: busy", 1)
	if busy[0].Level != slog.LevelInfo {
		t.Errorf("busy level = %v, want info", busy[0].Level)
	}

	_ = rig.reg.get(0).upload("seg-0.ts", strings.NewReader("x"))
	<-done
	rig.starter.proc(0).finish(nil, "")
}
