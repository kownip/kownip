package main

import (
	"errors"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os/exec"
	"path/filepath"
	"testing"

	"github.com/kownip/vod"
)

// TestTranscodeOptions pins the transcode flags: no -ffmpeg disables
// transcoding, a bare name is resolved through PATH, a bad path is an error,
// and -ffmpeg alone leaves every other option at its documented default.
func TestTranscodeOptions(t *testing.T) {
	off, err := transcodeOptions("", "memory", "/tmp/vod-work", 1<<20, 3, "", "", "", 0, "")
	if err != nil {
		t.Fatalf("transcodeOptions(disabled): %v", err)
	}
	want := vod.TranscodeOptions{
		Storage:       vod.StorageMemory,
		WorkDir:       "/tmp/vod-work",
		CacheBytes:    1 << 20,
		MaxConcurrent: 3,
	}
	if off != want {
		t.Errorf("options = %+v, want %+v", off, want)
	}
	if off.FFmpegPath != "" {
		t.Errorf("FFmpegPath = %q, want empty (disabled)", off.FFmpegPath)
	}

	if _, err := transcodeOptions("/nonexistent/ffmpeg", "", "", 0, 0, "", "", "", 0, ""); err == nil {
		t.Error("a missing ffmpeg path did not fail")
	}

	path, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	on, err := transcodeOptions("ffmpeg", "", "", 0, 0, "", "", "", 0, "")
	if err != nil {
		t.Fatalf("transcodeOptions(ffmpeg): %v", err)
	}
	if on.FFmpegPath != path {
		t.Errorf("FFmpegPath = %q, want %q", on.FFmpegPath, path)
	}
	if on.Storage != "" || on.WorkDir != "" || on.CacheBytes != 0 || on.MaxConcurrent != 0 {
		t.Errorf("-ffmpeg alone set other fields: %+v", on)
	}
}

// TestOpenIndexDB pins the -index-db plumbing: a path becomes a usable SQLite
// handle, and an unusable path is an error rather than a silent memory-only
// start.
func TestOpenIndexDB(t *testing.T) {
	db, err := openIndexDB(filepath.Join(t.TempDir(), "index.db"))
	if err != nil {
		t.Fatalf("openIndexDB: %v", err)
	}
	defer db.Close()
	var one int
	if err := db.QueryRow("SELECT 1").Scan(&one); err != nil || one != 1 {
		t.Fatalf("database is not usable: %v (one=%d)", err, one)
	}

	if _, err := openIndexDB(filepath.Join(t.TempDir(), "missing", "dir", "index.db")); err == nil {
		t.Error("openIndexDB on a nonexistent directory succeeded")
	}
}

// TestParseLogLevel pins -log-level: the four slog levels in any case, and an
// error for anything else rather than a silent fallback.
func TestParseLogLevel(t *testing.T) {
	for _, tc := range []struct {
		in   string
		want slog.Level
	}{
		{"debug", slog.LevelDebug},
		{"DEBUG", slog.LevelDebug},
		{"info", slog.LevelInfo},
		{"warn", slog.LevelWarn},
		{"WARN", slog.LevelWarn},
		{"error", slog.LevelError},
	} {
		got, err := parseLogLevel(tc.in)
		if err != nil {
			t.Errorf("parseLogLevel(%q): %v", tc.in, err)
			continue
		}
		if got != tc.want {
			t.Errorf("parseLogLevel(%q) = %v, want %v", tc.in, got, tc.want)
		}
	}
	if _, err := parseLogLevel("trace"); err == nil {
		t.Error("parseLogLevel(trace) succeeded, want an error")
	}
}

func TestRewriteLegacyPath(t *testing.T) {
	cases := []struct {
		in, out string
		ok      bool
	}{
		{"/local/hls/content/a.mp4/master.m3u8", "/hls/a.mp4/master.m3u8", true},
		{"/local/hlsfmp4/content/a.mp4/seg-1-v1-a1.m4s", "/hlsfmp4/a.mp4/seg-1-v1-a1.m4s", true},
		{"/local/dash/content/a.mp4/manifest.mpd", "/dash/a.mp4/manifest.mpd", true},
		{"/local/hls/content/a%20b.mp4/master.m3u8", "/hls/a%20b.mp4/master.m3u8", true},
		{"/hls/a.mp4/master.m3u8", "", false},
		{"/local/hls/a.mp4/master.m3u8", "", false},
		{"/local/hls/content/a.mp4/master.m3u8/extra", "", false},
		{"/local/hls/content/a.mp4/", "", false},
	}
	for _, c := range cases {
		got, ok := rewriteLegacyPath(c.in)
		if got != c.out || ok != c.ok {
			t.Errorf("rewriteLegacyPath(%q) = (%q, %v), want (%q, %v)", c.in, got, ok, c.out, c.ok)
		}
	}
}

func TestLegacyGrammarHandler(t *testing.T) {
	next := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if got, want := r.URL.EscapedPath(), "/hls/a%20b.mp4/master.m3u8"; got != want {
			t.Errorf("rewritten escaped path = %q, want %q", got, want)
		}
		w.WriteHeader(http.StatusNoContent)
	})
	h := legacyGrammarHandler{next: next}

	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/local/hls/content/a%20b.mp4/master.m3u8", nil))
	if rec.Code != http.StatusNoContent {
		t.Fatalf("legacy request status = %d, want 204", rec.Code)
	}

	// A path already in the new grammar passes through untouched.
	next = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if got, want := r.URL.EscapedPath(), "/hls/a%20b.mp4/master.m3u8"; got != want {
			t.Errorf("passthrough escaped path = %q, want %q", got, want)
		}
		w.WriteHeader(http.StatusNoContent)
	})
	rec = httptest.NewRecorder()
	legacyGrammarHandler{next: next}.ServeHTTP(rec,
		httptest.NewRequest(http.MethodGet, "/hls/a%20b.mp4/master.m3u8", nil))
	if rec.Code != http.StatusNoContent {
		t.Fatalf("new-grammar request status = %d, want 204", rec.Code)
	}
}

func TestBearerAuthorizer(t *testing.T) {
	if bearerAuthorizer("") != nil {
		t.Fatal("empty token must disable the authorizer")
	}
	a := bearerAuthorizer("s3cret")
	mk := func(h string) *http.Request {
		r := httptest.NewRequest(http.MethodGet, "/hls/x/master.m3u8", nil)
		if h != "" {
			r.Header.Set("Authorization", h)
		}
		return r
	}
	for _, c := range []struct {
		hdr  string
		want error
	}{
		{"", vod.ErrUnauthorized},
		{"Basic abc", vod.ErrUnauthorized},
		{"Bearer ", vod.ErrUnauthorized},
		{"Bearer wrong", vod.ErrForbidden},
		{"Bearer s3cret", nil},
	} {
		if got := a(mk(c.hdr), "x"); !errors.Is(got, c.want) || (c.want == nil) != (got == nil) {
			t.Errorf("header %q: got %v, want %v", c.hdr, got, c.want)
		}
	}
}
