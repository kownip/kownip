package server

import (
	"net/http/httptest"
	"testing"
)

func TestIntentOf(t *testing.T) {
	for v, want := range map[string]string{"": "", "bulk": "bulk", " Bulk ": "bulk", "download": ""} {
		r := httptest.NewRequest("GET", "/x", nil)
		if v != "" {
			r.Header.Set(IntentHeader, v)
		}
		if got := intentOf(r); got != want {
			t.Errorf("%q: %q want %q", v, got, want)
		}
	}
}
