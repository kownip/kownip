package vod_test

// Backlog C7: the embedder's logger receives vod's lines at levels, and the
// global log package stays silent during requests, index failures and
// transcodes.

import (
	"bytes"
	"context"
	"io"
	"log"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os/exec"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod"
)

// captureLog keeps every record at or above level.
type captureLog struct {
	level slog.Level
	mu    sync.Mutex
	recs  []slog.Record
}

func newCaptureLog(level slog.Level) *captureLog { return &captureLog{level: level} }

func (c *captureLog) Enabled(_ context.Context, level slog.Level) bool {
	return level >= c.level
}

func (c *captureLog) Handle(_ context.Context, r slog.Record) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.recs = append(c.recs, r.Clone())
	return nil
}

func (c *captureLog) WithAttrs([]slog.Attr) slog.Handler { return c }
func (c *captureLog) WithGroup(string) slog.Handler      { return c }

func (c *captureLog) records() []slog.Record {
	c.mu.Lock()
	defer c.mu.Unlock()
	return append([]slog.Record(nil), c.recs...)
}

func (c *captureLog) matching(msg string) []slog.Record {
	var out []slog.Record
	for _, r := range c.records() {
		if r.Message == msg {
			out = append(out, r)
		}
	}
	return out
}

func captureAttr(r slog.Record, key string) (slog.Value, bool) {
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

// capturePlayback drives master, index, segment, a Range request and a 404
// through the handler.
func capturePlayback(t *testing.T, h http.Handler) {
	t.Helper()
	for _, target := range []string{
		"/hls/avc_aac.mp4/master.m3u8",
		"/hls/avc_aac.mp4/index.m3u8",
		"/hls/avc_aac.mp4/seg-1-v1-a1.ts",
		"/hls/no-such.mp4/master.m3u8",
	} {
		if rec := get(t, h, target); rec.Code == 0 {
			t.Fatalf("GET %s wrote no status", target)
		}
	}
	req := httptest.NewRequest(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1.ts", nil)
	req.Header.Set("Range", "bytes=0-99")
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	if rec.Code != http.StatusPartialContent {
		t.Fatalf("range request = %d, want 206", rec.Code)
	}
}

// transcodeHarness is one engine with transcoding on plus its test server.
// Close is idempotent so a test can close it before asserting (the run end is
// logged during Close) while a Fatal still cleans up.
type transcodeHarness struct {
	srv    *httptest.Server
	engine *vod.Engine
	once   sync.Once
	err    error
}

func (h *transcodeHarness) Close() error {
	h.once.Do(func() {
		h.srv.Close()
		h.err = h.engine.Close()
	})
	return h.err
}

// captureTranscodeEngine builds an engine with transcoding on and the given
// logger. The test skips when ffmpeg is missing, like the other transcode gates.
func captureTranscodeEngine(t *testing.T, logger *slog.Logger) *transcodeHarness {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	e, err := vod.New(vod.Options{
		Root:   snapshotCorpusDir(t),
		Logger: logger,
		Transcode: vod.TranscodeOptions{
			FFmpegPath:     ffmpeg,
			Storage:        vod.StorageMemory,
			CacheBytes:     64 << 20,
			SegmentTimeout: 60 * time.Second,
		},
	})
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	h := &transcodeHarness{srv: httptest.NewServer(e.Handler()), engine: e}
	t.Cleanup(func() {
		if err := h.Close(); err != nil {
			t.Errorf("Close: %v", err)
		}
	})
	return h
}

func captureTranscodeRun(t *testing.T, srv *httptest.Server) {
	t.Helper()
	resp, err := http.Get(srv.URL + "/hls/avc_aac.mp4/seg-1-v1-a1-qh240r0.ts")
	if err != nil {
		t.Fatalf("GET transcoded segment: %v", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("transcoded segment = %d, want 200", resp.StatusCode)
	}
	// Read the whole segment: closing early makes the server's body write fail,
	// which is logged at Warn.
	if _, err := io.Copy(io.Discard, resp.Body); err != nil {
		t.Fatalf("read transcoded segment: %v", err)
	}
}

// TestWarnLevelPlaybackIsSilent is the backlog gate: at Warn, a full playback
// session and a transcode run produce nothing, because every line they emit is
// Info or Debug.
func TestWarnLevelPlaybackIsSilent(t *testing.T) {
	cap := newCaptureLog(slog.LevelWarn)
	slogger := slog.New(cap)

	e, err := vod.New(vod.Options{Root: snapshotCorpusDir(t), Logger: slogger})
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	capturePlayback(t, e.Handler())
	if recs := cap.records(); len(recs) != 0 {
		t.Fatalf("a playback session at Warn logged %d lines: %+v", len(recs), recs)
	}

	t.Run("transcode", func(t *testing.T) {
		h := captureTranscodeEngine(t, slogger)
		captureTranscodeRun(t, h.srv)
		if err := h.Close(); err != nil {
			t.Fatalf("Close: %v", err)
		}
		if recs := cap.records(); len(recs) != 0 {
			t.Fatalf("a transcode run at Warn logged %d lines: %+v", len(recs), recs)
		}
	})
}

// TestDebugLogsOneLinePerSegment is the other half: at Debug each served
// segment has exactly one request line, and a transcode run logs its start and
// its end once each.
func TestDebugLogsOneLinePerSegment(t *testing.T) {
	cap := newCaptureLog(slog.LevelDebug)
	slogger := slog.New(cap)

	e, err := vod.New(vod.Options{Root: snapshotCorpusDir(t), Logger: slogger})
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	h := e.Handler()
	for _, target := range []string{
		"/hls/avc_aac.mp4/seg-1-v1-a1.ts",
		"/hls/avc_aac.mp4/seg-2-v1-a1.ts",
		"/hls/avc_aac.mp4/seg-3-v1-a1.ts",
	} {
		if rec := get(t, h, target); rec.Code != http.StatusOK {
			t.Fatalf("GET %s = %d", target, rec.Code)
		}
	}
	lines := cap.matching("vod: request")
	if len(lines) != 3 {
		t.Fatalf("request lines = %d, want 3 (one per served segment)", len(lines))
	}
	for _, r := range lines {
		if kind, _ := captureAttr(r, "kind"); kind.String() != "segment" {
			t.Errorf("kind = %q, want segment", kind.String())
		}
		if r.Level != slog.LevelDebug {
			t.Errorf("segment request level = %v, want debug", r.Level)
		}
	}

	t.Run("transcode", func(t *testing.T) {
		tcap := newCaptureLog(slog.LevelDebug)
		h := captureTranscodeEngine(t, slog.New(tcap))
		captureTranscodeRun(t, h.srv)
		if err := h.Close(); err != nil {
			t.Fatalf("Close: %v", err)
		}

		starts := tcap.matching("transcode: run started")
		ends := tcap.matching("transcode: run ended")
		if len(starts) == 0 {
			t.Fatal("the transcode run logged no start")
		}
		if len(starts) != len(ends) {
			t.Errorf("%d starts, %d ends; every run must log both", len(starts), len(ends))
		}
		segLines := 0
		for _, r := range tcap.matching("vod: request") {
			if kind, _ := captureAttr(r, "kind"); kind.String() == "segment" {
				segLines++
			}
		}
		if segLines != 1 {
			t.Errorf("transcoded segment request lines = %d, want 1", segLines)
		}
	})
}

// TestGlobalLogSilentDuringPlayback sets the global log output to a buffer and
// proves the request path and a transcode run no longer write to it.
func TestGlobalLogSilentDuringPlayback(t *testing.T) {
	var buf bytes.Buffer
	old := log.Writer()
	log.SetOutput(&buf)
	t.Cleanup(func() { log.SetOutput(old) })

	e, err := vod.New(vod.Options{
		Root:   snapshotCorpusDir(t),
		Logger: slog.New(slog.NewTextHandler(io.Discard, nil)),
	})
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	capturePlayback(t, e.Handler())
	if buf.Len() != 0 {
		t.Fatalf("the global log received %d bytes during requests:\n%s", buf.Len(), buf.String())
	}

	t.Run("transcode", func(t *testing.T) {
		buf.Reset()
		h := captureTranscodeEngine(t, slog.New(slog.NewTextHandler(io.Discard, nil)))
		captureTranscodeRun(t, h.srv)
		if err := h.Close(); err != nil {
			t.Fatalf("Close: %v", err)
		}
		if buf.Len() != 0 {
			t.Fatalf("the global log received %d bytes during a transcode run:\n%s", buf.Len(), buf.String())
		}
	})
}

// TestGlobalLogSilentDuringIndexRead closes the index database before the
// first request, so the index read fails and the queued save fails too. Both
// must reach the embedder's logger at Warn and nothing may reach the global
// log.
func TestGlobalLogSilentDuringIndexRead(t *testing.T) {
	var buf bytes.Buffer
	old := log.Writer()
	log.SetOutput(&buf)
	t.Cleanup(func() { log.SetOutput(old) })

	cap := newCaptureLog(slog.LevelDebug)
	db := indexTestDB(t)
	e, err := vod.New(vod.Options{
		Root:         indexCorpusDir(t),
		Logger:       slog.New(cap),
		IndexDB:      db,
		IndexDialect: vod.IndexSQLite,
	})
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	if err := db.Close(); err != nil {
		t.Fatalf("close index db: %v", err)
	}
	if rec := get(t, e.Handler(), "/hls/media.mkv/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("status = %d, want 200 despite the failing index", rec.Code)
	}
	// The index write runs in the background; wait for its failure line.
	deadline := time.Now().Add(10 * time.Second)
	for len(cap.matching("vod: index write failed")) == 0 && time.Now().Before(deadline) {
		time.Sleep(5 * time.Millisecond)
	}

	if buf.Len() != 0 {
		t.Fatalf("the global log received %d bytes during an index failure:\n%s", buf.Len(), buf.String())
	}
	for _, msg := range []string{"vod: index read failed", "vod: index write failed"} {
		recs := cap.matching(msg)
		if len(recs) != 1 {
			t.Errorf("%q records = %d, want 1", msg, len(recs))
			continue
		}
		if recs[0].Level != slog.LevelWarn {
			t.Errorf("%q level = %v, want warn", msg, recs[0].Level)
		}
	}
}
