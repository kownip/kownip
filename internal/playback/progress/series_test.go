package progress

import (
	"context"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
)

// watchedSet returns a watched predicate over the given ids.
func watchedSet(ids ...string) func(string) bool {
	return func(id string) bool { return slices.Contains(ids, id) }
}

func TestNextEpisodeID(t *testing.T) {
	episodes := []string{"e1", "e2", "e3", "e4"}
	cases := []struct {
		name    string
		watched []string
		want    string
	}{
		{"nothing watched starts at the first episode", nil, "e1"},
		{"after the last watched episode", []string{"e1", "e2"}, "e3"},
		{"a watched episode in the middle does not hide the ones after it", []string{"e2"}, "e3"},
		{"skipped episodes after the last watched one come next", []string{"e1", "e4"}, "e2"},
		{"when nothing follows, the first unwatched episode", []string{"e2", "e3", "e4"}, "e1"},
		{"every episode watched has no next", []string{"e1", "e2", "e3", "e4"}, ""},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			if got := nextEpisodeID(episodes, watchedSet(c.watched...)); got != c.want {
				t.Errorf("nextEpisodeID(watched %v) = %q, want %q", c.watched, got, c.want)
			}
		})
	}
	if got := nextEpisodeID(nil, watchedSet()); got != "" {
		t.Errorf("nextEpisodeID of an empty series = %q, want none", got)
	}
}

func seriesEnv(t *testing.T) *handlerEnv {
	t.Helper()
	e := newHandlerEnv(t)
	e.items.series = map[string][]string{
		"s1": {"e1", "e2", "e3"},
		"s2": {},
	}
	return e
}

func TestSeriesProgressListsProgressInOrderAndNextEpisode(t *testing.T) {
	e := seriesEnv(t)
	ctx := context.Background()
	mustSave := func(id string, position, duration int64, watched bool) {
		t.Helper()
		if err := e.store.Upsert(ctx, Entry{UserID: "local", OwnerKind: KindEpisode, OwnerID: id,
			PositionMS: position, DurationMS: duration, Watched: watched}); err != nil {
			t.Fatal(err)
		}
	}
	mustSave("e1", 1000, 1000, true)
	mustSave("e2", 300, 1000, false)

	rec := e.do(http.MethodGet, "/api/v1/series/s1/progress", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", rec.Code, rec.Body)
	}
	body := decode[map[string]any](t, rec)
	items := body["items"].([]any)
	if len(items) != 2 {
		t.Fatalf("items = %v, want the two episodes with progress", items)
	}
	first := items[0].(map[string]any)
	second := items[1].(map[string]any)
	if first["episode_id"] != "e1" || first["watched"] != true || first["duration_ms"] != float64(1000) {
		t.Errorf("first item = %v", first)
	}
	if second["episode_id"] != "e2" || second["watched"] != false || second["position_ms"] != float64(300) {
		t.Errorf("second item = %v", second)
	}
	if body["next_episode_id"] != "e2" {
		t.Errorf("next_episode_id = %v, want e2 (the partly watched one follows the last watched)", body["next_episode_id"])
	}
}

func TestSeriesProgressNextEpisodeCases(t *testing.T) {
	ctx := context.Background()

	t.Run("nothing watched gives the first episode", func(t *testing.T) {
		e := seriesEnv(t)
		body := decode[map[string]any](t, e.do(http.MethodGet, "/api/v1/series/s1/progress", ""))
		if body["next_episode_id"] != "e1" {
			t.Errorf("next_episode_id = %v, want e1", body["next_episode_id"])
		}
		if items := body["items"].([]any); len(items) != 0 {
			t.Errorf("items = %v, want an empty list", items)
		}
	})

	t.Run("after the last watched episode", func(t *testing.T) {
		e := seriesEnv(t)
		if err := e.store.Upsert(ctx, Entry{UserID: "local", OwnerKind: KindEpisode, OwnerID: "e1", PositionMS: 1000, DurationMS: 1000, Watched: true}); err != nil {
			t.Fatal(err)
		}
		body := decode[map[string]any](t, e.do(http.MethodGet, "/api/v1/series/s1/progress", ""))
		if body["next_episode_id"] != "e2" {
			t.Errorf("next_episode_id = %v, want e2", body["next_episode_id"])
		}
	})

	t.Run("every episode watched leaves the key out", func(t *testing.T) {
		e := seriesEnv(t)
		for _, id := range []string{"e1", "e2", "e3"} {
			if err := e.store.Upsert(ctx, Entry{UserID: "local", OwnerKind: KindEpisode, OwnerID: id, PositionMS: 1000, DurationMS: 1000, Watched: true}); err != nil {
				t.Fatal(err)
			}
		}
		rec := e.do(http.MethodGet, "/api/v1/series/s1/progress", "")
		if strings.Contains(rec.Body.String(), "next_episode_id") {
			t.Errorf("body = %s, want no next_episode_id", rec.Body)
		}
	})
}

func TestSeriesProgressEmptySeriesAndMissing(t *testing.T) {
	e := seriesEnv(t)
	rec := e.do(http.MethodGet, "/api/v1/series/s2/progress", "")
	if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), `"items":[]`) || strings.Contains(rec.Body.String(), "next_episode_id") {
		t.Errorf("empty series = %d %s", rec.Code, rec.Body)
	}
	rec = e.do(http.MethodGet, "/api/v1/series/nope/progress", "")
	if rec.Code != http.StatusNotFound || errorCode(t, rec) != "not_found" {
		t.Errorf("missing series = %d %s", rec.Code, rec.Body)
	}
}

// fixedAccess sees the libraries listed; seriesLibrary places each series.
type fixedAccess struct{ libraries []string }

func (a fixedAccess) Libraries(context.Context, string) ([]string, error) { return a.libraries, nil }

type seriesLibraries map[string]string

func (m seriesLibraries) OwnerLibraryID(_ context.Context, kind, id string) (string, error) {
	lib, ok := m[id]
	if !ok || kind != "series" {
		return "", catalog.ErrNotFound
	}
	return lib, nil
}

func TestSeriesProgressRespectsLibraryAccess(t *testing.T) {
	e := seriesEnv(t)
	owners := seriesLibraries{"s1": "lib-a"}
	mux := api.NewMux()
	New(e.store, e.items, nil).WithAccess(fixedAccess{libraries: []string{"lib-b"}}, owners).Routes(mux)

	req := httptest.NewRequest(http.MethodGet, "/api/v1/series/s1/progress", nil)
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, req.WithContext(identity.WithUser(req.Context(), identity.User{ID: "local"})))
	if rec.Code != http.StatusNotFound || errorCode(t, rec) != "not_found" {
		t.Errorf("hidden series = %d %s, want 404 not_found", rec.Code, rec.Body)
	}
}

func TestSeriesProgressRevision(t *testing.T) {
	e := seriesEnv(t)
	ctx := context.Background()
	get := func(user, tag string) *httptest.ResponseRecorder {
		t.Helper()
		req := httptest.NewRequest(http.MethodGet, "/api/v1/series/s1/progress", nil)
		req.Header.Set("If-None-Match", tag)
		rec := httptest.NewRecorder()
		e.mux.ServeHTTP(rec, req.WithContext(identity.WithUser(req.Context(), identity.User{ID: user})))
		return rec
	}
	first := get("local", "")
	tag := first.Header().Get("ETag")
	if first.Code != http.StatusOK || tag == "" {
		t.Fatalf("initial: %d %q", first.Code, tag)
	}
	unchanged := get("local", tag)
	if unchanged.Code != http.StatusNotModified || unchanged.Body.Len() != 0 {
		t.Fatalf("unchanged: %d %s", unchanged.Code, unchanged.Body)
	}
	if other := get("other", tag); other.Code != http.StatusOK {
		t.Fatalf("other user: %d", other.Code)
	}
	if err := e.store.Upsert(ctx, Entry{UserID: "local", OwnerKind: KindEpisode, OwnerID: "e1", PositionMS: 20, DurationMS: 100}); err != nil {
		t.Fatal(err)
	}
	updated := get("local", tag)
	if updated.Code != http.StatusOK || !strings.Contains(updated.Body.String(), `"position_ms":20`) {
		t.Fatalf("updated: %d %s", updated.Code, updated.Body)
	}
	updatedTag := updated.Header().Get("ETag")
	if err := e.store.Delete(ctx, "local", KindEpisode, "e1"); err != nil {
		t.Fatal(err)
	}
	deleted := get("local", updatedTag)
	if deleted.Code != http.StatusOK || strings.Contains(deleted.Body.String(), `"position_ms":20`) {
		t.Fatalf("deleted: %d %s", deleted.Code, deleted.Body)
	}
	e.items.series["s1"] = []string{"e2", "e1"}
	if reordered := get("local", deleted.Header().Get("ETag")); reordered.Code != http.StatusOK {
		t.Fatalf("reordered: %d", reordered.Code)
	}
}
