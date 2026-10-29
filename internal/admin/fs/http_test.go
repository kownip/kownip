package fs

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/url"
	"path/filepath"
	"testing"

	"github.com/kownip/moss/internal/platform/api"
)

// get calls the endpoint as a loopback peer, unless remote is set.
func get(t *testing.T, query url.Values, remote string) (int, []byte) {
	t.Helper()
	mux := api.NewMux()
	New(nil).Routes(mux)
	req := httptest.NewRequest(http.MethodGet, "/api/v1/admin/fs?"+query.Encode(), nil)
	req.RemoteAddr = "127.0.0.1:5555"
	if remote != "" {
		req.RemoteAddr = remote
	}
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, req)
	return rec.Code, rec.Body.Bytes()
}

// errorCode decodes the standard error body.
func errorCode(t *testing.T, body []byte) string {
	t.Helper()
	var resp struct {
		Error struct {
			Code string `json:"code"`
		} `json:"error"`
	}
	if err := json.Unmarshal(body, &resp); err != nil {
		t.Fatalf("decode error body %s: %v", body, err)
	}
	return resp.Error.Code
}

func TestHTTPDefaultsToRoot(t *testing.T) {
	t.Parallel()
	status, body := get(t, url.Values{}, "")
	if status != http.StatusOK {
		t.Fatalf("status = %d: %s", status, body)
	}
	var resp map[string]json.RawMessage
	if err := json.Unmarshal(body, &resp); err != nil {
		t.Fatal(err)
	}
	if string(resp["path"]) != `"/"` {
		t.Errorf("path = %s, want \"/\"", resp["path"])
	}
	if string(resp["parent"]) != "null" {
		t.Errorf("parent = %s, want null", resp["parent"])
	}
	if string(resp["entries"]) == "null" {
		t.Error("entries is null, want an array")
	}
	if string(resp["truncated"]) != "false" && string(resp["truncated"]) != "true" {
		t.Errorf("truncated = %s, want a boolean", resp["truncated"])
	}
}

func TestHTTPShape(t *testing.T) {
	t.Parallel()
	root := tree(t)
	status, body := get(t, url.Values{"path": {filepath.Join(root, "a")}}, "")
	if status != http.StatusOK {
		t.Fatalf("status = %d: %s", status, body)
	}
	want := `{"path":"` + filepath.Join(root, "a") + `","parent":"` + root +
		`","entries":[{"name":"nested","path":"` + filepath.Join(root, "a", "nested") +
		`"}],"truncated":false}`
	if string(body) != want+"\n" && string(body) != want {
		t.Errorf("body =\n%s\nwant\n%s", body, want)
	}
}

func TestHTTPEmptyEntriesIsArray(t *testing.T) {
	t.Parallel()
	root := tree(t)
	_, body := get(t, url.Values{"path": {filepath.Join(root, "b")}}, "")
	var resp struct {
		Entries []any `json:"entries"`
	}
	if err := json.Unmarshal(body, &resp); err != nil {
		t.Fatal(err)
	}
	if resp.Entries == nil {
		t.Errorf("entries = null in %s, want []", body)
	}
}

func TestHTTPErrors(t *testing.T) {
	t.Parallel()
	root := tree(t)
	cases := []struct {
		name   string
		path   string
		status int
		code   string
	}{
		{"relative", "srv/media", http.StatusBadRequest, "invalid_path"},
		{"empty", "", http.StatusBadRequest, "invalid_path"},
		{"NUL", "/tmp\x00", http.StatusBadRequest, "invalid_path"},
		{"missing", filepath.Join(root, "nope"), http.StatusNotFound, "path_not_found"},
		{"regular file", filepath.Join(root, "file.txt"), http.StatusBadRequest, "not_a_directory"},
	}
	for _, tc := range cases {
		status, body := get(t, url.Values{"path": {tc.path}}, "")
		if status != tc.status {
			t.Errorf("%s: status = %d, want %d (%s)", tc.name, status, tc.status, body)
			continue
		}
		if got := errorCode(t, body); got != tc.code {
			t.Errorf("%s: code = %q, want %q", tc.name, got, tc.code)
		}
	}
}

func TestHTTPLoopbackOnly(t *testing.T) {
	t.Parallel()
	status, body := get(t, url.Values{}, "203.0.113.9:1234")
	if status != http.StatusForbidden {
		t.Fatalf("status = %d, want 403: %s", status, body)
	}
	if got := errorCode(t, body); got != "loopback_only" {
		t.Errorf("code = %q, want loopback_only", got)
	}
}

func TestPeerLoopback(t *testing.T) {
	t.Parallel()
	cases := map[string]bool{
		"127.0.0.1:5555": true,
		"[::1]:5555":     true,
		"localhost:80":   true,
		"203.0.113.9:80": false,
		"10.0.0.2:80":    false,
		"not-an-address": false,
	}
	for addr, want := range cases {
		if got := peerLoopback(addr); got != want {
			t.Errorf("peerLoopback(%q) = %v, want %v", addr, got, want)
		}
	}
}
