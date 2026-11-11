package api

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestConditionalJSON(t *testing.T) {
	response := func(tag string, value string) *httptest.ResponseRecorder {
		t.Helper()
		req := httptest.NewRequest(http.MethodGet, "/", nil)
		if tag != "" {
			req.Header.Set("If-None-Match", tag)
		}
		rec := httptest.NewRecorder()
		if err := WriteConditionalJSON(rec, req, map[string]string{"value": value}); err != nil {
			t.Fatal(err)
		}
		return rec
	}
	first := response("", "one")
	tag := first.Header().Get("ETag")
	if first.Code != http.StatusOK || tag == "" || first.Header().Get("Cache-Control") != "private, no-cache" {
		t.Fatalf("initial response: %d %v", first.Code, first.Header())
	}
	if vary := first.Header().Values("Vary"); !strings.Contains(strings.Join(vary, ","), "Authorization") || !strings.Contains(strings.Join(vary, ","), "Cookie") {
		t.Fatalf("vary: %v", vary)
	}
	same := response(`"other", W/`+tag, "one")
	if same.Code != http.StatusNotModified || same.Body.Len() != 0 || same.Header().Get("ETag") != tag {
		t.Fatalf("unchanged: %d %q", same.Code, same.Body.String())
	}
	changed := response(tag, "two")
	if changed.Code != http.StatusOK || changed.Header().Get("ETag") == tag || !strings.Contains(changed.Body.String(), "two") {
		t.Fatalf("changed: %d %q", changed.Code, changed.Body.String())
	}
}
