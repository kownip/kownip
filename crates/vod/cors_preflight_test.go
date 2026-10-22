package vod

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestCORSPreflight(t *testing.T) {
	denied := false
	e, err := New(Options{Root: "tests/corpus/files", Authorizer: func(r *http.Request, id string) error {
		denied = true
		return ErrForbidden
	}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = e.Close() })
	h := e.Handler()

	do := func(method string, hdr map[string]string) *httptest.ResponseRecorder {
		r := httptest.NewRequest(method, "http://vod.test/hls/avc_aac.mp4/seg-1-v1-a1.ts", nil)
		for k, v := range hdr {
			r.Header.Set(k, v)
		}
		w := httptest.NewRecorder()
		h.ServeHTTP(w, r)
		return w
	}

	w := do(http.MethodOptions, map[string]string{
		"Origin":                         "http://player.test",
		"Access-Control-Request-Method":  "GET",
		"Access-Control-Request-Headers": "authorization, range",
	})
	if w.Code != http.StatusNoContent {
		t.Fatalf("preflight = %d, want 204", w.Code)
	}
	if denied {
		t.Fatal("the Authorizer ran for a preflight")
	}
	for k, want := range map[string]string{
		"Access-Control-Allow-Origin":  "*",
		"Access-Control-Allow-Methods": "GET, HEAD, OPTIONS",
		"Access-Control-Allow-Headers": "authorization, range",
		"Access-Control-Max-Age":       "86400",
	} {
		if got := w.Header().Get(k); got != want {
			t.Errorf("%s = %q, want %q", k, got, want)
		}
	}
	if w.Body.Len() != 0 {
		t.Errorf("preflight body = %d bytes", w.Body.Len())
	}

	// A bare OPTIONS (no preflight headers) is still a 405, and so are other methods.
	if w := do(http.MethodOptions, nil); w.Code != http.StatusMethodNotAllowed {
		t.Errorf("bare OPTIONS = %d, want 405", w.Code)
	}
	if w := do(http.MethodPost, map[string]string{"Origin": "http://x", "Access-Control-Request-Method": "GET"}); w.Code != http.StatusMethodNotAllowed {
		t.Errorf("POST = %d, want 405", w.Code)
	}
	// The real request is still authorised.
	if w := do(http.MethodGet, nil); w.Code != http.StatusForbidden || !denied {
		t.Errorf("GET after preflight = %d (authorizer ran: %v), want 403", w.Code, denied)
	}
}
