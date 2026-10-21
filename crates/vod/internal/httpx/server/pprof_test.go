package server

import (
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/source"
)

// TestPprofNotOnContentMux pins C3's other half: profiling is opt-in on a
// separate listener, and the content mux never serves it. "debug" is not a
// proto (and the trailing slash has an empty artifact), so this is a 404 by
// construction - the test stops a future refactor from mounting pprof on the
// content port.
func TestPprofNotOnContentMux(t *testing.T) {
	engine, err := httpx.NewEngine(source.DirSource{Root: t.TempDir()}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	h := New(engine, nil).Mux()
	for _, path := range []string{"/debug/pprof/", "/debug/pprof/profile"} {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, path, nil))
		if rec.Code != http.StatusNotFound {
			t.Errorf("content mux served %s with %d, want 404", path, rec.Code)
		}
	}
}
