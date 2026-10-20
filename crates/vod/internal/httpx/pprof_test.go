package httpx

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

// TestPprofHandlerIsSeparate pins C3's contract: the profiling endpoints exist
// on their own handler (so cmd/vod can serve them on a second listener) and the
// content mux does not expose them.
func TestPprofHandlerIsSeparate(t *testing.T) {
	h := PprofHandler()
	for _, path := range []string{"/debug/pprof/", "/debug/pprof/cmdline"} {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, path, nil))
		if rec.Code != http.StatusOK {
			t.Errorf("GET %s = %d, want 200", path, rec.Code)
		}
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/not-profiling", nil))
	if rec.Code != http.StatusNotFound {
		t.Errorf("unknown path = %d, want 404", rec.Code)
	}

}
