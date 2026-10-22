package vod_test

import (
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod"
)

// corpusFile returns a path in the generated test corpus. The corpus is
// derived data (gitignored, rebuilt by `make -C tests corpus`), so a checkout
// without it skips visibly rather than silently passing.
func corpusFile(t *testing.T, name string) string {
	t.Helper()
	path := filepath.Join("tests", "corpus", "files", name)
	if _, err := os.Stat(path); err != nil {
		t.Skipf("test corpus not built (%v); run: make -C tests corpus", err)
	}
	return path
}

func newHandler(t *testing.T) http.Handler {
	t.Helper()
	root := filepath.Join("tests", "corpus", "files")
	if _, err := os.Stat(filepath.Join(root, "avc_aac.mp4")); err != nil {
		t.Skipf("test corpus not built (%v); run: make -C tests corpus", err)
	}
	e, err := vod.New(vod.Options{Root: root})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	return e.Handler()
}

func get(t *testing.T, h http.Handler, target string) *httptest.ResponseRecorder {
	t.Helper()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, target, nil))
	return rec
}

func TestNewRejectsBadRoot(t *testing.T) {
	if _, err := vod.New(vod.Options{}); err == nil {
		t.Error("empty Root must fail")
	}
	if _, err := vod.New(vod.Options{Root: filepath.Join(t.TempDir(), "missing")}); err == nil {
		t.Error("missing Root must fail")
	}
	file := filepath.Join(t.TempDir(), "not-a-dir")
	if err := os.WriteFile(file, []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := vod.New(vod.Options{Root: file}); err == nil {
		t.Error("a file as Root must fail")
	}
}

// TestServesTheGrammar is the embedding contract: the handler serves the
// stage-2b URL grammar with real bytes, and owns nothing outside it.
func TestServesTheGrammar(t *testing.T) {
	h := newHandler(t)

	t.Run("hls master", func(t *testing.T) {
		rec := get(t, h, "/hls/avc_aac.mp4/master.m3u8")
		if rec.Code != http.StatusOK {
			t.Fatalf("status = %d, want 200", rec.Code)
		}
		body := rec.Body.String()
		// A master references media playlists, not segments; the exact MIME
		// string below is the reference's (measured), not the IANA spelling.
		if !strings.Contains(body, "#EXT-X-STREAM-INF") || !strings.Contains(body, "index-v1-a1.m3u8") {
			t.Errorf("not an HLS master playlist:\n%s", body)
		}
	})

	t.Run("hls media playlist", func(t *testing.T) {
		rec := get(t, h, "/hls/avc_aac.mp4/index.m3u8")
		if rec.Code != http.StatusOK {
			t.Fatalf("status = %d, want 200", rec.Code)
		}
		if !strings.Contains(rec.Body.String(), "#EXT-X-TARGETDURATION:4") {
			t.Errorf("segment duration not reflected:\n%s", rec.Body.String())
		}
	})

	t.Run("ts segment bytes", func(t *testing.T) {
		rec := get(t, h, "/hls/avc_aac.mp4/seg-1-v1-a1.ts")
		if rec.Code != http.StatusOK {
			t.Fatalf("status = %d, want 200", rec.Code)
		}
		body := rec.Body.Bytes()
		if len(body) < 1000 {
			t.Fatalf("segment too short: %d bytes", len(body))
		}
		if body[0] != 0x47 {
			t.Errorf("first byte = 0x%02x, want TS sync 0x47", body[0])
		}
		if ct := rec.Header().Get("Content-Type"); ct != "video/MP2T" {
			t.Errorf("Content-Type = %q, want video/MP2T (the reference's spelling)", ct)
		}
	})

	t.Run("dash manifest", func(t *testing.T) {
		rec := get(t, h, "/dash/avc_aac.mp4/manifest.mpd")
		if rec.Code != http.StatusOK {
			t.Fatalf("status = %d, want 200", rec.Code)
		}
		if !strings.Contains(rec.Body.String(), "<MPD") {
			t.Errorf("not a DASH manifest")
		}
	})

	t.Run("query strings pass through for signed URLs", func(t *testing.T) {
		rec := get(t, h, "/hls/avc_aac.mp4/master.m3u8?token=abc&exp=1")
		if rec.Code != http.StatusOK {
			t.Fatalf("status = %d, want 200", rec.Code)
		}
	})

	t.Run("nothing outside the grammar", func(t *testing.T) {
		for _, target := range []string{"/", "/media", "/local", "/local/"} {
			if rec := get(t, h, target); rec.Code != http.StatusNotFound {
				t.Errorf("%s: status = %d, want 404", target, rec.Code)
			}
		}
	})

	t.Run("traversal is refused", func(t *testing.T) {
		for _, target := range []string{
			"/hls/../../etc/passwd/index.m3u8",
			"/hls/..%2f..%2fetc/passwd/index.m3u8",
			"/hls//etc/passwd/index.m3u8",
			"/hls/..%2F..%2Fetc%2Fpasswd/master.m3u8",
		} {
			if rec := get(t, h, target); rec.Code == http.StatusOK {
				t.Errorf("%s: served 200, want a refusal", target)
			}
		}
	})
}

// TestNewGrammarAtTheHandler checks the grammar at the HTTP boundary: encoded
// ids reach the Source, manifests stay relative (the id never appears in a
// URL), and the old grammar is a 404 from the library handler.
func TestNewGrammarAtTheHandler(t *testing.T) {
	corpus := filepath.Join("tests", "corpus", "files")
	src, err := filepath.Abs(filepath.Join(corpus, "avc_aac.mp4"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(src); err != nil {
		t.Skipf("test corpus not built (%v); run: make -C tests corpus", err)
	}
	root := t.TempDir()
	for _, name := range []string{"a b.mp4", "café.mp4", "100%.mp4"} {
		if err := os.Symlink(src, filepath.Join(root, name)); err != nil {
			t.Fatalf("symlink %q: %v", name, err)
		}
	}
	e, err := vod.New(vod.Options{Root: root})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	h := e.Handler()

	for _, c := range []struct{ target, want, id string }{
		{"/hls/a%20b.mp4/master.m3u8", "index-v1-a1.m3u8", "a%20b.mp4"},
		{"/hls/caf%C3%A9.mp4/master.m3u8", "index-v1-a1.m3u8", "caf%C3%A9.mp4"},
		{"/hls/100%25.mp4/master.m3u8", "index-v1-a1.m3u8", "100%25.mp4"},
	} {
		rec := get(t, h, c.target)
		if rec.Code != http.StatusOK {
			t.Errorf("%s: status = %d, want 200", c.target, rec.Code)
			continue
		}
		body := rec.Body.String()
		if !strings.Contains(body, c.want) {
			t.Errorf("%s: manifest does not contain %q:\n%s", c.target, c.want, body)
		}
		if strings.Contains(body, c.id) {
			t.Errorf("%s: manifest contains the item id %q:\n%s", c.target, c.id, body)
		}
	}

	for _, target := range []string{
		"/local/hls/content/a%20b.mp4/master.m3u8",
		"/hls/a%2Fb/master.m3u8",
		"/hls/a%00b/master.m3u8",
		"/HLS/a%20b.mp4/master.m3u8",
		"/hls/a%20b.mp4/master.m3u8/extra",
		"/hls/a%20b.mp4/",
	} {
		if rec := get(t, h, target); rec.Code != http.StatusNotFound {
			t.Errorf("%s: status = %d, want 404", target, rec.Code)
		}
	}
}

// TestRangeRequests guards the property every CDN and player depends on.
func TestRangeRequests(t *testing.T) {
	h := newHandler(t)
	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1.ts", nil)
	req.Header.Set("Range", "bytes=0-187")
	h.ServeHTTP(rec, req)
	if rec.Code != http.StatusPartialContent {
		t.Fatalf("status = %d, want 206", rec.Code)
	}
	if got, want := rec.Body.Len(), 188; got != want {
		t.Errorf("body = %d bytes, want %d", got, want)
	}
	if cr := rec.Header().Get("Content-Range"); cr == "" {
		t.Error("no Content-Range on a 206")
	}
}

// TestHeadIsBodyless keeps the handler usable behind caches that probe with HEAD.
func TestHeadIsBodyless(t *testing.T) {
	h := newHandler(t)
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodHead, "/hls/avc_aac.mp4/master.m3u8", nil))
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, want 200", rec.Code)
	}
	if b, _ := io.ReadAll(rec.Body); len(b) != 0 {
		t.Errorf("HEAD returned %d body bytes", len(b))
	}
}
