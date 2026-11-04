package server

import (
	"net/http"
	"os"
	"path/filepath"
	"testing"

	"github.com/kownip/moss/internal/platform/config"
)

// webDir is a stand-in for dist/app: the three files the app ships with and
// one hashed asset.
func webDir(t *testing.T) string {
	t.Helper()
	dir := t.TempDir()
	for name, body := range map[string]string{
		"index.html":           "<!doctype html><title>kow</title>",
		"config.json":          `{"server":"same origin"}`,
		"assets/index-a1b2.js": "console.log('kow')",
	} {
		path := filepath.Join(dir, name)
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	return dir
}

// plain sends a GET without following redirects, so a test can read the
// status and Location of a redirect.
func (e *env) plain(path string) *http.Response {
	e.t.Helper()
	client := &http.Client{CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	resp, err := client.Get(e.ts.URL + path)
	if err != nil {
		e.t.Fatal(err)
	}
	resp.Body.Close()
	return resp
}

func TestWebAppIsServedWhenConfigured(t *testing.T) {
	dir := webDir(t)
	e := newEnvWith(t, &fakeEngine{}, func(c *config.Config) { c.WebDir = dir })

	// index.html is served at the directory; its own name redirects there.
	for _, path := range []string{"/app/", "/app/config.json"} {
		resp := e.plain(path)
		if resp.StatusCode != http.StatusOK || resp.Header.Get("Cache-Control") != "no-cache" {
			t.Errorf("GET %s = %d, Cache-Control %q; want 200 no-cache", path, resp.StatusCode, resp.Header.Get("Cache-Control"))
		}
	}
	resp := e.plain("/app/assets/index-a1b2.js")
	if resp.StatusCode != http.StatusOK || resp.Header.Get("Cache-Control") != "public, max-age=31536000, immutable" {
		t.Errorf("asset = %d, Cache-Control %q", resp.StatusCode, resp.Header.Get("Cache-Control"))
	}
	if resp := e.plain("/app/assets/missing.js"); resp.StatusCode != http.StatusNotFound {
		t.Errorf("missing asset = %d, want 404 (no SPA fallback)", resp.StatusCode)
	}
}

func TestWebAppRedirects(t *testing.T) {
	e := newEnvWith(t, &fakeEngine{}, func(c *config.Config) { c.WebDir = webDir(t) })
	cases := []struct {
		path, location string
		status         int
	}{
		{"/", "/app/", http.StatusFound},
		{"/app", "/app/", http.StatusPermanentRedirect},
		{"/admin", "/app/#/admin/", http.StatusPermanentRedirect},
		{"/admin/", "/app/#/admin/", http.StatusPermanentRedirect},
	}
	for _, c := range cases {
		resp := e.plain(c.path)
		if resp.StatusCode != c.status || resp.Header.Get("Location") != c.location {
			t.Errorf("GET %s = %d -> %q, want %d -> %q", c.path, resp.StatusCode, resp.Header.Get("Location"), c.status, c.location)
		}
	}
}

func TestWebAppLeavesTheAPIAlone(t *testing.T) {
	e := newEnvWith(t, &fakeEngine{}, func(c *config.Config) { c.WebDir = webDir(t) })
	if status, body, _ := e.callWith("", http.MethodGet, "/api/v1/server", nil); status != http.StatusOK || body["spec_version"] != SpecVersion {
		t.Errorf("GET /api/v1/server = %d %v", status, body)
	}
	if status, body, _ := e.callWith("", http.MethodGet, "/api/v1/nope", nil); status != http.StatusNotFound || str(body, "error", "code") != "not_found" {
		t.Errorf("unknown API path = %d %v, want a JSON 404", status, body)
	}
}

func TestWebAppIsOffWithoutTheSetting(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	for _, path := range []string{"/", "/app/", "/app", "/admin"} {
		if resp := e.plain(path); resp.StatusCode != http.StatusNotFound {
			t.Errorf("GET %s without MOSS_WEB_DIR = %d, want 404", path, resp.StatusCode)
		}
	}
}
