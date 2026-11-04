package server_test

import (
	"net/http"
	"net/url"
	"testing"
)

func TestMockLibraryImport(t *testing.T) {
	srv, _ := newServer(t)

	rec, preview := do(t, srv, "GET", "/api/v1/libraries/import/preview?path="+url.QueryEscape("/srv/media"), "")
	if rec.Code != http.StatusOK {
		t.Fatalf("preview = %d %v", rec.Code, preview)
	}
	byName := map[string]map[string]any{}
	for _, it := range preview["items"].([]any) {
		m := it.(map[string]any)
		byName[m["name"].(string)] = m
	}
	if byName["movies"]["kind"] != "movies" || byName["shows"]["kind"] != "shows" ||
		byName["music"]["kind"] != nil || byName["music"]["recommended"] != false {
		t.Fatalf("preview items = %v", byName)
	}

	body := `{"items":[
		{"name":"Movies","kind":"movies","root_path":"/srv/media/movies"},
		{"name":"Shows","kind":"shows","root_path":"/srv/media/shows"},
		{"name":"Shows again","kind":"shows","root_path":"/srv/media/shows"},
		{"name":"Bad","kind":"music","root_path":"/srv/media/music"}]}`
	rec, res := do(t, srv, "POST", "/api/v1/libraries/import", body)
	if rec.Code != http.StatusOK {
		t.Fatalf("import = %d %v", rec.Code, res)
	}
	want := []string{"created", "created", "exists", "failed"}
	for i, r := range res["results"].([]any) {
		if got := r.(map[string]any)["status"]; got != want[i] {
			t.Errorf("result %d = %v, want %s", i, r, want[i])
		}
	}

	// Imported folders now show as existing libraries.
	_, preview = do(t, srv, "GET", "/api/v1/libraries/import/preview?path="+url.QueryEscape("/srv/media"), "")
	for _, it := range preview["items"].([]any) {
		m := it.(map[string]any)
		if m["name"] == "movies" && m["existing_library"] == nil {
			t.Errorf("movies not marked as existing: %v", m)
		}
	}

	if rec, _ := do(t, srv, "POST", "/api/v1/libraries/import", `{"items":[]}`); rec.Code != http.StatusBadRequest {
		t.Errorf("empty import = %d", rec.Code)
	}
}
