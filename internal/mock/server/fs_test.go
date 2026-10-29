package server_test

import (
	"net/http"
	"net/url"
	"testing"
)

func TestMockDirectoryBrowserServesTheFakeTree(t *testing.T) {
	srv, _ := newServer(t)

	// Omitted path is the root, with no parent.
	rec, root := do(t, srv, "GET", "/api/v1/admin/fs", "")
	if rec.Code != http.StatusOK || root["path"] != "/" || root["parent"] != nil {
		t.Fatalf("root = %d %v", rec.Code, root)
	}
	if root["truncated"] != false {
		t.Errorf("root truncated = %v", root["truncated"])
	}

	// A nested directory names its parent and its children with full paths.
	rec, media := do(t, srv, "GET", "/api/v1/admin/fs?path="+url.QueryEscape("/srv/media"), "")
	if rec.Code != http.StatusOK || media["parent"] != "/srv" {
		t.Fatalf("media = %d %v", rec.Code, media)
	}
	entries := media["entries"].([]any)
	if len(entries) != 3 {
		t.Fatalf("media entries = %v", entries)
	}
	first := entries[0].(map[string]any)
	if first["name"] != "movies" || first["path"] != "/srv/media/movies" {
		t.Errorf("first entry = %v", first)
	}

	// A directory with no subdirectories lists an empty array, not null.
	rec, empty := do(t, srv, "GET", "/api/v1/admin/fs?path="+url.QueryEscape("/srv/media/movies"), "")
	if rec.Code != http.StatusOK {
		t.Fatalf("empty = %d %v", rec.Code, empty)
	}
	if list, ok := empty["entries"].([]any); !ok || len(list) != 0 {
		t.Errorf("empty entries = %#v, want []", empty["entries"])
	}
}

func TestMockDirectoryBrowserErrors(t *testing.T) {
	srv, _ := newServer(t)
	cases := []struct {
		name   string
		path   string
		status int
		code   string
	}{
		{"relative", "srv/media", http.StatusBadRequest, "invalid_path"},
		{"NUL", "/srv\x00", http.StatusBadRequest, "invalid_path"},
		{"regular file", "/srv/notes.txt", http.StatusBadRequest, "not_a_directory"},
		{"denied", "/srv/private", http.StatusForbidden, "permission_denied"},
		{"missing", "/srv/nowhere", http.StatusNotFound, "path_not_found"},
	}
	for _, tc := range cases {
		rec, body := do(t, srv, "GET", "/api/v1/admin/fs?path="+url.QueryEscape(tc.path), "")
		if rec.Code != tc.status {
			t.Errorf("%s: status = %d, want %d (%v)", tc.name, rec.Code, tc.status, body)
			continue
		}
		errBody, _ := body["error"].(map[string]any)
		if errBody["code"] != tc.code {
			t.Errorf("%s: code = %v, want %s", tc.name, errBody["code"], tc.code)
		}
	}
}
