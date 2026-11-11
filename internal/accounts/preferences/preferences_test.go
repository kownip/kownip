package preferences_test

import (
	"context"
	"encoding/json"
	"errors"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/accounts/preferences"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/db/dbtest"
	"github.com/kownip/moss/internal/platform/identity"
)

const style = `{"version":1,"preset":"cinema","size":5,"overrides":{"font":"serif"}}`

func newStore(t *testing.T) *preferences.Store {
	t.Helper()
	return preferences.NewStore(dbtest.Open(t), nil)
}

func TestStoreRoundTrip(t *testing.T) {
	ctx := context.Background()
	store := newStore(t)

	if _, err := store.Get(ctx, "u1", "subtitle-style"); !errors.Is(err, preferences.ErrNotFound) {
		t.Fatalf("Get before Put = %v, want ErrNotFound", err)
	}
	if err := store.Put(ctx, "u1", "subtitle-style", []byte(style)); err != nil {
		t.Fatal(err)
	}
	got, err := store.Get(ctx, "u1", "subtitle-style")
	if err != nil || string(got.Value) != style {
		t.Fatalf("Get = %q, %v", got.Value, err)
	}
	if time.Since(got.UpdatedAt) > time.Minute {
		t.Errorf("UpdatedAt = %v", got.UpdatedAt)
	}

	// Put replaces; another user is unaffected.
	if err := store.Put(ctx, "u1", "subtitle-style", []byte(`{"version":2}`)); err != nil {
		t.Fatal(err)
	}
	if got, _ := store.Get(ctx, "u1", "subtitle-style"); string(got.Value) != `{"version":2}` {
		t.Errorf("after replace = %q", got.Value)
	}
	if _, err := store.Get(ctx, "u2", "subtitle-style"); !errors.Is(err, preferences.ErrNotFound) {
		t.Errorf("other user's Get = %v, want ErrNotFound", err)
	}

	if err := store.Delete(ctx, "u1", "subtitle-style"); err != nil {
		t.Fatal(err)
	}
	if err := store.Delete(ctx, "u1", "subtitle-style"); err != nil {
		t.Errorf("deleting nothing = %v, want nil", err)
	}
	if _, err := store.Get(ctx, "u1", "subtitle-style"); !errors.Is(err, preferences.ErrNotFound) {
		t.Errorf("Get after Delete = %v", err)
	}
}

// call sends one request through the handler as user (empty means signed out).
func call(t *testing.T, store *preferences.Store, user, method, path, body string) (int, map[string]any) {
	t.Helper()
	mux := api.NewMux()
	preferences.New(store, nil).Routes(mux)
	req := httptest.NewRequest(method, path, strings.NewReader(body))
	if user != "" {
		req = req.WithContext(identity.WithUser(req.Context(), identity.User{ID: user}))
	}
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, req)
	var out map[string]any
	_ = json.Unmarshal(rec.Body.Bytes(), &out)
	return rec.Code, out
}

func code(body map[string]any) string {
	e, _ := body["error"].(map[string]any)
	s, _ := e["code"].(string)
	return s
}

func TestHandlerSaveReadClear(t *testing.T) {
	store := newStore(t)
	const path = "/api/v1/me/preferences/subtitle-style"

	if status, body := call(t, store, "u1", "GET", path, ""); status != 404 || code(body) != "no_preference" {
		t.Fatalf("GET before save = %d %v", status, body)
	}
	status, body := call(t, store, "u1", "PUT", path, `{"value": `+style+`}`)
	if status != 200 || body["key"] != "subtitle-style" {
		t.Fatalf("PUT = %d %v", status, body)
	}
	if v, _ := body["value"].(map[string]any); v["preset"] != "cinema" || v["version"] != float64(1) {
		t.Errorf("PUT value = %v", body["value"])
	}
	if body["updated_at"] == nil {
		t.Errorf("PUT has no updated_at: %v", body)
	}
	if status, body := call(t, store, "u1", "GET", path, ""); status != 200 || body["value"] == nil {
		t.Errorf("GET after save = %d %v", status, body)
	}
	// Preferences belong to the person who saved them.
	if status, body := call(t, store, "u2", "GET", path, ""); status != 404 || code(body) != "no_preference" {
		t.Errorf("other user's GET = %d %v", status, body)
	}
	if status, _ := call(t, store, "u1", "DELETE", path, ""); status != 204 {
		t.Errorf("DELETE = %d", status)
	}
	if status, _ := call(t, store, "u1", "DELETE", path, ""); status != 204 {
		t.Errorf("DELETE again = %d, want 204", status)
	}
	if status, body := call(t, store, "u1", "GET", path, ""); status != 404 || code(body) != "no_preference" {
		t.Errorf("GET after DELETE = %d %v", status, body)
	}
}

func TestHandlerRefusals(t *testing.T) {
	store := newStore(t)
	const path = "/api/v1/me/preferences/subtitle-style"
	big := `{"version":1,"pad":"` + strings.Repeat("x", 9<<10) + `"}`

	for name, tc := range map[string]struct {
		user, method, path, body string
		status                   int
		code                     string
	}{
		"unknown key on GET":    {"u1", "GET", "/api/v1/me/preferences/nope", "", 404, "unknown_preference"},
		"unknown key on PUT":    {"u1", "PUT", "/api/v1/me/preferences/nope", `{"value":{"version":1}}`, 404, "unknown_preference"},
		"unknown key on DELETE": {"u1", "DELETE", "/api/v1/me/preferences/nope", "", 404, "unknown_preference"},
		"signed out":            {"", "GET", path, "", 401, "unauthenticated"},
		"missing value":         {"u1", "PUT", path, `{}`, 400, "invalid_preference"},
		"value not an object":   {"u1", "PUT", path, `{"value":"hi"}`, 400, "invalid_preference"},
		"value is null":         {"u1", "PUT", path, `{"value":null}`, 400, "invalid_preference"},
		"no version":            {"u1", "PUT", path, `{"value":{"size":5}}`, 400, "invalid_preference"},
		"version zero":          {"u1", "PUT", path, `{"value":{"version":0}}`, 400, "invalid_preference"},
		"version not whole":     {"u1", "PUT", path, `{"value":{"version":1.5}}`, 400, "invalid_preference"},
		"version is text":       {"u1", "PUT", path, `{"value":{"version":"1"}}`, 400, "invalid_preference"},
		"too large":             {"u1", "PUT", path, `{"value":` + big + `}`, 400, "invalid_preference"},
		"unknown field in body": {"u1", "PUT", path, `{"value":{"version":1},"extra":1}`, 400, "invalid_json"},
		"malformed JSON":        {"u1", "PUT", path, `{"value":`, 400, "invalid_json"},
	} {
		t.Run(name, func(t *testing.T) {
			status, body := call(t, store, tc.user, tc.method, tc.path, tc.body)
			if status != tc.status || code(body) != tc.code {
				t.Errorf("= %d %q (%v), want %d %q", status, code(body), body, tc.status, tc.code)
			}
		})
	}
	if _, err := store.Get(context.Background(), "u1", "subtitle-style"); !errors.Is(err, preferences.ErrNotFound) {
		t.Errorf("a refused PUT stored something: %v", err)
	}
}

func TestHandlerAppearance(t *testing.T) {
	store := newStore(t)
	const path = "/api/v1/me/preferences/appearance"

	status, body := call(t, store, "u1", "PUT", path, `{"value": {"version": 1, "scheme": "ocean"}}`)
	if status != 200 || body["key"] != "appearance" {
		t.Fatalf("PUT = %d %v", status, body)
	}
	status, body = call(t, store, "u1", "GET", path, "")
	if v, _ := body["value"].(map[string]any); status != 200 || v["scheme"] != "ocean" {
		t.Errorf("GET = %d %v", status, body)
	}
	// The registry name is an alias for the key.
	alias := "/api/v1/me/preferences/user.settings.appearance.scheme"
	if status, body := call(t, store, "u1", "GET", alias, ""); status != 200 || body["key"] != "appearance" {
		t.Errorf("GET by registry name = %d %v", status, body)
	}
	if status, body := call(t, store, "u1", "PUT", path, `{"value": {"scheme": "ocean"}}`); status != 400 {
		t.Errorf("PUT without version = %d %v, want 400", status, body)
	}
}

func TestHandlerPlaybackDocument(t *testing.T) {
	store := newStore(t)
	const path = "/api/v1/me/preferences/playback"
	doc := `{"value": {"version": 1, "audio": {"language": "ja"}, "subtitles": {"mode": "foreign_only", "language": "en"}, "autoplay_next_episode": true, "some_client_field": [1, 2]}}`

	status, body := call(t, store, "u1", "PUT", path, doc)
	if status != 200 || body["key"] != "playback" {
		t.Fatalf("PUT = %d %v", status, body)
	}
	// Stored as given: fields moss does not read come back unchanged.
	status, body = call(t, store, "u1", "GET", path, "")
	v, _ := body["value"].(map[string]any)
	if status != 200 || v["autoplay_next_episode"] != true || v["some_client_field"] == nil {
		t.Errorf("GET = %d %v", status, body)
	}
	// The registry name for the autoplay setting reaches the same document.
	alias := "/api/v1/me/preferences/user.settings.playback.autoplay_next_episode"
	if status, body := call(t, store, "u1", "GET", alias, ""); status != 200 || body["key"] != "playback" {
		t.Errorf("GET by registry name = %d %v", status, body)
	}
	// A document over 8 KiB is refused.
	big := `{"value":{"version":1,"pad":"` + strings.Repeat("x", 8<<10) + `"}}`
	if status, body := call(t, store, "u1", "PUT", path, big); status != 400 || code(body) != "invalid_preference" {
		t.Errorf("oversize PUT = %d %v, want 400", status, body)
	}
	if status, _ := call(t, store, "u1", "DELETE", path, ""); status != 204 {
		t.Errorf("DELETE = %d", status)
	}
}

func TestRegistryListsAutoplay(t *testing.T) {
	var found bool
	for _, s := range preferences.Registry {
		if s.Name == "user.settings.playback.autoplay_next_episode" {
			found = s.Key == "playback" && s.Page == "playback" && s.Label == "Play next episode automatically"
		}
	}
	if !found {
		t.Error("registry has no playback autoplay entry with the expected key, page and label")
	}
}

func TestItemSubtitlePreferencesArePerUserAndItem(t *testing.T) {
	store := newStore(t)
	const path = "/api/v1/me/preferences/item-subtitle-episode-1"
	if status, _ := call(t, store, "u1", "PUT", path, `{"value":{"version":1,"pick":{"track":3},"fileId":"file-1"}}`); status != 200 {
		t.Fatalf("PUT = %d", status)
	}
	if status, body := call(t, store, "u1", "GET", path, ""); status != 200 || body["value"].(map[string]any)["fileId"] != "file-1" {
		t.Fatalf("GET = %d, %v", status, body)
	}
	for _, tc := range []struct{ user, path string }{{"u2", path}, {"u1", "/api/v1/me/preferences/item-subtitle-episode-2"}} {
		if status, _ := call(t, store, tc.user, "GET", tc.path, ""); status != 404 {
			t.Errorf("GET %s %s = %d", tc.user, tc.path, status)
		}
	}
	if status, _ := call(t, store, "u1", "PUT", "/api/v1/me/preferences/item-subtitle-", `{"value":{"version":1}}`); status != 404 {
		t.Errorf("empty item key = %d", status)
	}
}
