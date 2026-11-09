package server

import (
	"bytes"
	"context"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"net/url"
	"testing"

	"github.com/kownip/moss/internal/app"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb/tmdbstub"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/secrets"
)

// newStubEnv is newEnv with TMDB configured and pointed at the stand-in, so
// online search runs end to end without the real API (decision Q27).
func newStubEnv(t *testing.T) (*env, *tmdbstub.Server) {
	t.Helper()
	stub := tmdbstub.Start(nil)
	t.Cleanup(stub.Close)
	e := &env{t: t, logs: &bytes.Buffer{}}
	a, err := app.New(context.Background(), config.Config{
		HTTPAddr: "127.0.0.1:0", DataDir: t.TempDir(), DBDriver: "sqlite", DBDSN: ":memory:",
		LogLevel: "info", SigningKey: secrets.New("k"), TMDBAPIKey: secrets.New("stub"),
		SearchOnlinePerMinute: 10,
	}, app.Deps{Engine: &fakeEngine{}, Logger: slog.New(slog.NewTextHandler(e, nil)), TMDBBaseURL: stub.URL()})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { a.Close() })
	e.app = a
	e.ts = httptest.NewServer(New(a))
	t.Cleanup(e.ts.Close)
	e.token = e.signIn("admin", true)
	return e, stub
}

func items(body obj) []obj {
	raw, _ := body["items"].([]any)
	out := make([]obj, 0, len(raw))
	for _, it := range raw {
		out = append(out, it.(obj))
	}
	return out
}

func TestOnlineSearch(t *testing.T) {
	e, stub := newStubEnv(t)
	user := e.signIn("bob", false)

	code, body, _ := e.callWith(user, "GET", "/api/v1/search/online?q=dune&kind=movie", nil)
	if code != http.StatusOK {
		t.Fatalf("online = %d %v", code, body)
	}
	hits := items(body)
	if len(hits) != 3 {
		t.Fatalf("online dune = %d hits, want 3: %v", len(hits), hits)
	}
	for _, h := range hits {
		if h["discovery"] != true || h["provider"] != "tmdb" || h["library_id"] != nil || h["poster_url"] == nil {
			t.Errorf("online hit = %v", h)
		}
	}
	if hits[0]["title"] != "Dune: Part Two" { // most popular first
		t.Errorf("first online hit = %v", hits[0]["title"])
	}
	providers, _ := body["providers"].([]any)
	if len(providers) != 1 || providers[0].(obj)["ok"] != true || providers[0].(obj)["cached"] != false {
		t.Errorf("providers = %v", providers)
	}

	// The same query is answered from memory.
	calls := stub.Calls("/search/movie")
	code, body, _ = e.callWith(user, "GET", "/api/v1/search/online?q=Dune&kind=movie", nil)
	if code != http.StatusOK || stub.Calls("/search/movie") != calls || body["providers"].([]any)[0].(obj)["cached"] != true {
		t.Errorf("repeat online = %d, provider calls %d -> %d", code, calls, stub.Calls("/search/movie"))
	}

	// Type-ahead now finds the stored rows, without asking the provider.
	code, body, _ = e.callWith(user, "GET", "/api/v1/search?q=dune", nil)
	if code != http.StatusOK || len(items(body)) != 3 || stub.Calls("/search/movie") != calls {
		t.Fatalf("type-ahead after online = %d %v", code, body)
	}
	first := items(body)[0]
	if first["discovery"] != true || first["subtitle"] == "" {
		t.Errorf("type-ahead discovery hit = %v", first)
	}

	// A discovery hit opens as stored metadata, claiming no library.
	code, title, _ := e.callWith(user, "GET", "/api/v1/metadata/"+first["id"].(string), nil)
	if code != http.StatusOK || title["provider"] != "tmdb" || len(title["library_items"].([]any)) != 0 {
		t.Errorf("metadata = %d %v", code, title)
	}
	if code, _, _ := e.callWith(user, "GET", "/api/v1/metadata/missing", nil); code != http.StatusNotFound {
		t.Errorf("missing metadata = %d", code)
	}

	// Errors.
	for target, want := range map[string]int{
		"/api/v1/search/online":                 http.StatusBadRequest,
		"/api/v1/search/online?q=%20":           http.StatusBadRequest,
		"/api/v1/search/online?q=a&kind=person": http.StatusBadRequest,
		"/api/v1/search/online?q=a&year=99":     http.StatusBadRequest,
	} {
		if code, _, _ := e.callWith(user, "GET", target, nil); code != want {
			t.Errorf("GET %s = %d, want %d", target, code, want)
		}
	}
	if code, _, _ := e.callWith("", "GET", "/api/v1/search/online?q=dune", nil); code != http.StatusUnauthorized {
		t.Errorf("anonymous online = %d", code)
	}
}

func TestOnlineSearchPolicy(t *testing.T) {
	e, _ := newStubEnv(t)
	user := e.signIn("bob", false)

	// The per-user limit counts provider requests, not cached answers.
	if code, body, _ := e.call("PATCH", "/api/v1/admin/config", obj{"admin.settings.search.online_per_minute": 2}); code != http.StatusOK {
		t.Fatalf("set limit = %d %v", code, body)
	}
	for _, q := range []string{"batman", "amelie", "batman"} {
		if code, body, _ := e.callWith(user, "GET", "/api/v1/search/online?q="+q, nil); code != http.StatusOK {
			t.Fatalf("online %s = %d %v", q, code, body)
		}
	}
	code, body, hdr := e.callWith(user, "GET", "/api/v1/search/online?q=heat", nil)
	if code != http.StatusTooManyRequests || body["error"].(obj)["code"] != "rate_limited" || hdr.Get("Retry-After") == "" {
		t.Errorf("over the limit = %d %v %v", code, body, hdr)
	}

	// Turning online search off for users leaves administrators allowed.
	if code, _, _ := e.call("PATCH", "/api/v1/admin/config", obj{"MOSS_SEARCH_ONLINE_FOR_USERS": "false"}); code != http.StatusOK {
		t.Fatal("disable online search")
	}
	code, body, _ = e.callWith(user, "GET", "/api/v1/search/online?q=dune", nil)
	if code != http.StatusForbidden || body["error"].(obj)["code"] != "online_search_disabled" {
		t.Errorf("disabled for users = %d %v", code, body)
	}
	if code, _, _ := e.call("GET", "/api/v1/search/online?q=dune", nil); code != http.StatusOK {
		t.Errorf("admin while disabled = %d", code)
	}
	// The settings list shows the search settings by name.
	_, cfg, _ := e.call("GET", "/api/v1/admin/config", nil)
	found := false
	for _, it := range items(cfg) {
		if it["name"] == "admin.settings.search.online_for_users" {
			found = it["value"] == "false" && it["page"] == "search" && it["label"] != ""
		}
	}
	if !found {
		t.Error("admin config lacks the online search setting by name")
	}
}

func TestOnlineSearchWithoutProviders(t *testing.T) {
	e := newEnv(t, &fakeEngine{}) // no TMDB key
	code, body, _ := e.call("GET", "/api/v1/search/online?q=dune", nil)
	if code != http.StatusServiceUnavailable || body["error"].(obj)["code"] != "no_providers" {
		t.Errorf("without providers = %d %v", code, body)
	}
}

func TestAdminSearch(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	user := e.signIn("bob", false)
	e.signIn("carol", false)

	code, body, _ := e.call("GET", "/api/v1/admin/search?q=usres", nil) // typo for "users"
	if code != http.StatusOK {
		t.Fatalf("admin search = %d %v", code, body)
	}
	if hits := items(body); len(hits) == 0 || hits[0]["kind"] != "page" || hits[0]["id"] != "admin.pages.users" {
		t.Errorf("usres = %v", hits)
	}
	_, body, _ = e.call("GET", "/api/v1/admin/search?q=concurrency&kind=setting", nil)
	if hits := items(body); len(hits) == 0 || hits[0]["id"] != "admin.settings.transcode.max_concurrent" {
		t.Errorf("concurrency = %v", hits)
	}
	_, body, _ = e.call("GET", "/api/v1/admin/search?q=car&kind=user", nil)
	if hits := items(body); len(hits) != 1 || hits[0]["title"] != "carol" {
		t.Errorf("car = %v", hits)
	}
	// Setting values are not searched: the default log level "info" finds nothing.
	_, body, _ = e.call("GET", "/api/v1/admin/search?q=info&kind=setting", nil)
	if hits := items(body); len(hits) != 0 {
		t.Errorf("value search = %v", hits)
	}
	if code, _, _ := e.callWith(user, "GET", "/api/v1/admin/search?q=users", nil); code != http.StatusForbidden {
		t.Errorf("non-admin admin search = %d, want 403", code)
	}
	if code, _, _ := e.call("GET", "/api/v1/admin/search", nil); code != http.StatusBadRequest {
		t.Errorf("empty admin search = %d", code)
	}
	// The in-app search never returns admin kinds.
	_, body, _ = e.callWith(user, "GET", "/api/v1/search?q=users", nil)
	for _, h := range items(body) {
		if h["kind"] == "page" || h["kind"] == "user" {
			t.Errorf("in-app search returned an admin hit: %v", h)
		}
	}
}

func TestUserSettingsRegistry(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	user := e.signIn("bob", false)

	code, body, _ := e.callWith(user, "PUT", "/api/v1/me/preferences/user.settings.playback.audio_language",
		obj{"value": obj{"version": 1, "language": "fr"}})
	if code != http.StatusOK || body["key"] != "audio-language" {
		t.Fatalf("put by name = %d %v", code, body)
	}
	if code, body, _ := e.callWith(user, "GET", "/api/v1/me/preferences/audio-language", nil); code != http.StatusOK ||
		body["value"].(obj)["language"] != "fr" {
		t.Errorf("get by key = %d %v", code, body)
	}
	_, body, _ = e.callWith(user, "GET", "/api/v1/me/settings", nil)
	set := map[string]bool{}
	for _, it := range items(body) {
		set[it["name"].(string)] = it["set"].(bool)
	}
	if !set["user.settings.playback.audio_language"] || set["user.settings.subtitles.style"] {
		t.Errorf("settings = %v", body)
	}

	// The in-app search finds user settings, typos tolerated, after the titles.
	code, body, _ = e.callWith(user, "GET", "/api/v1/search?q="+url.QueryEscape("audo language"), nil)
	if code != http.StatusOK {
		t.Fatalf("search = %d %v", code, body)
	}
	hits := items(body)
	if len(hits) != 1 || hits[0]["kind"] != "setting" || hits[0]["id"] != "user.settings.playback.audio_language" {
		t.Errorf("setting hits = %v", hits)
	}
	_, body, _ = e.callWith(user, "GET", "/api/v1/search?q=language&kind=movie", nil)
	if len(items(body)) != 0 {
		t.Errorf("kind=movie returned settings: %v", body)
	}
	// Paging continues from titles into settings.
	_, body, _ = e.callWith(user, "GET", "/api/v1/search?q=language&limit=1", nil)
	next, _ := body["next_cursor"].(string)
	if len(items(body)) != 1 || next == "" {
		t.Fatalf("first settings page = %v", body)
	}
	_, body, _ = e.callWith(user, "GET", "/api/v1/search?q=language&limit=1&cursor="+url.QueryEscape(next), nil)
	if hits := items(body); len(hits) != 1 || hits[0]["kind"] != "setting" {
		t.Errorf("second settings page = %v", body)
	}
}
