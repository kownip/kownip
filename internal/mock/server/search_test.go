package server_test

import (
	"net/http"
	"net/url"
	"strings"
	"testing"
)

func TestMockSearch(t *testing.T) {
	srv, state := newServer(t)
	movie := state.Movies[0]
	word := strings.Fields(movie.Title)[0]

	_, body := asUser(t, srv, "mock-token", "GET", "/api/v1/search?q="+url.QueryEscape(word))
	items, _ := body["items"].([]any)
	if len(items) == 0 {
		t.Fatalf("search %q found nothing", word)
	}
	found := false
	for _, it := range items {
		h := it.(map[string]any)
		for _, k := range []string{"kind", "id", "title", "subtitle", "tier", "matched"} {
			if _, ok := h[k]; !ok {
				t.Errorf("hit %v lacks %q", h, k)
			}
		}
		if h["id"] == movie.ID {
			found = true
		}
	}
	if !found {
		t.Errorf("search %q missed movie %q", word, movie.Title)
	}

	// Carol sees one library; nothing from the others reaches her.
	carol := login(t, srv, "carol")
	_, libs := asUser(t, srv, carol, "GET", "/api/v1/libraries")
	visible := libs["items"].([]any)[0].(map[string]any)["id"]
	for _, m := range state.Movies {
		_, body := asUser(t, srv, carol, "GET", "/api/v1/search?q="+url.QueryEscape(m.Title)+"&limit=50")
		for _, it := range body["items"].([]any) {
			if lib := it.(map[string]any)["library_id"]; lib != visible {
				t.Errorf("carol got a hit from library %v", lib)
			}
		}
	}

	// Unknown kinds return nothing; the library filter narrows.
	_, body = asUser(t, srv, "mock-token", "GET", "/api/v1/search?q="+url.QueryEscape(word)+"&kind=setting")
	if items := body["items"].([]any); len(items) != 0 {
		t.Errorf("kind=setting = %d hits, want 0", len(items))
	}
	_, body = asUser(t, srv, "mock-token", "GET", "/api/v1/search?q="+url.QueryEscape(word)+"&library_id=nope")
	if items := body["items"].([]any); len(items) != 0 {
		t.Errorf("library_id=nope = %d hits, want 0", len(items))
	}

	// Paging walks every hit once.
	_, full := asUser(t, srv, "mock-token", "GET", "/api/v1/search?q=a&limit=50")
	want := len(full["items"].([]any))
	seen, cursor := 0, ""
	for i := 0; i < 100; i++ {
		target := "/api/v1/search?q=a&limit=2"
		if cursor != "" {
			target += "&cursor=" + url.QueryEscape(cursor)
		}
		_, page := asUser(t, srv, "mock-token", "GET", target)
		seen += len(page["items"].([]any))
		next, _ := page["next_cursor"].(string)
		if next == "" {
			break
		}
		cursor = next
	}
	if seen != want {
		t.Errorf("paged %d hits, want %d", seen, want)
	}

	rec, _ := asUser(t, srv, "mock-token", "GET", "/api/v1/search?q=")
	if rec.Code != http.StatusBadRequest {
		t.Errorf("empty q = %d, want 400", rec.Code)
	}
	rec, _ = asUser(t, srv, "mock-token", "POST", "/api/v1/admin/search/reindex")
	if rec.Code != http.StatusAccepted {
		t.Errorf("reindex = %d, want 202", rec.Code)
	}
}
