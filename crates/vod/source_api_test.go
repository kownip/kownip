package vod_test

import (
	"errors"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/sourcetest"
)

// Compile-time pins: the root aliases are the internal interfaces, so a media
// server can implement them without importing internal/.
var (
	_ vod.Source = vod.DirSource{}
	_ vod.Source = (*sourcetest.CountingSource)(nil)
)

// TestNewWithCustomSource is the stage-2a public API gate: Options.Source
// builds a working handler, and the engine really reads through it.
func TestNewWithCustomSource(t *testing.T) {
	corpus := filepath.Join("tests", "corpus", "files")
	if _, err := os.Stat(filepath.Join(corpus, "avc_aac.mp4")); err != nil {
		if os.Getenv("VOD_ALLOW_NO_CORPUS") == "1" {
			t.Skipf("test corpus not built (%v); run: make -C tests corpus", err)
		}
		t.Fatalf("test corpus missing (%v); run: make -C tests corpus, or set VOD_ALLOW_NO_CORPUS=1 to skip", err)
	}

	counting := sourcetest.NewCountingSource(source.DirSource{Root: corpus})
	e, err := vod.New(vod.Options{
		Source: counting,
		Logger: slog.New(slog.NewTextHandler(io.Discard, nil)),
	})
	if err != nil {
		t.Fatalf("vod.New(Source): %v", err)
	}
	h := e.Handler()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet,
		"/hls/avc_aac.mp4/master.m3u8", nil))
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, want 200", rec.Code)
	}
	if !strings.Contains(rec.Body.String(), "#EXT-X-STREAM-INF") {
		t.Errorf("not an HLS master playlist:\n%s", rec.Body.String())
	}
	if counting.OpenCalls() == 0 {
		t.Error("the handler never called Source.Open")
	}

	// Exactly one of Root and Source.
	if _, err := vod.New(vod.Options{Root: corpus, Source: counting}); err == nil {
		t.Error("Root and Source together must fail")
	}
	if _, err := vod.New(vod.Options{}); err == nil {
		t.Error("neither Root nor Source must fail")
	}
}

// TestErrNotFoundAlias pins that the root error is the internal sentinel, so
// errors.Is works across the package boundary.
func TestErrNotFoundAlias(t *testing.T) {
	if !errors.Is(vod.ErrNotFound, source.ErrNotFound) {
		t.Error("vod.ErrNotFound is not source.ErrNotFound")
	}
}
