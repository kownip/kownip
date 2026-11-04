package collections

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/db/dbtest"
	"github.com/kownip/moss/internal/platform/identity"
)

// grantFake lets a user see the libraries listed for them.
type grantFake map[string][]string

func (g grantFake) Libraries(_ context.Context, userID string) ([]string, error) {
	return g[userID], nil
}

// twoLibraries makes one library with a two-movie collection "Alpha" and another
// with "Beta", and returns the library ids.
func twoLibraries(t *testing.T) (*catalog.Store, string, string) {
	t.Helper()
	ctx := context.Background()
	store := catalog.NewStore(dbtest.Open(t))
	var libs []string
	for _, spec := range []struct{ lib, collection, providerID string }{
		{"Films", "Alpha", "1"}, {"Archive", "Beta", "2"},
	} {
		lib := catalog.Library{Name: spec.lib, Kind: catalog.KindMovies, RootPath: "/media/" + spec.lib}
		if err := store.CreateLibrary(ctx, &lib); err != nil {
			t.Fatal(err)
		}
		libs = append(libs, lib.ID)
		for _, title := range []string{spec.collection + " one", spec.collection + " two"} {
			m := catalog.Movie{LibraryID: lib.ID, Title: title, SortTitle: title}
			if err := store.CreateMovie(ctx, &m); err != nil {
				t.Fatal(err)
			}
			u := catalog.MovieUpdate{Title: title, SortTitle: title, MatchStatus: catalog.MatchMatched,
				CollectionName: spec.collection, Collection: &catalog.CollectionRef{Provider: "tmdb", ProviderID: spec.providerID, Name: spec.collection}}
			if err := store.ApplyMovieMetadata(ctx, m.ID, u); err != nil {
				t.Fatal(err)
			}
		}
	}
	return store, libs[0], libs[1]
}

// listAsUser calls GET /api/v1/collections as the given user; admin marks an
// administrator. The handler runs with the given access rules.
func listAsUser(t *testing.T, store *catalog.Store, access identity.Access, path string, user identity.User) (int, map[string]any) {
	t.Helper()
	mux := api.NewMux()
	New(store, slog.New(slog.NewTextHandler(io.Discard, nil))).WithAccess(access).Routes(mux)
	req := httptest.NewRequest(http.MethodGet, path, nil)
	req = req.WithContext(identity.WithUser(req.Context(), user))
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, req)
	var body map[string]any
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatalf("decode %q: %v", rec.Body, err)
	}
	return rec.Code, body
}

func namesOf(t *testing.T, body map[string]any) []string {
	t.Helper()
	var names []string
	for _, item := range body["items"].([]any) {
		names = append(names, item.(map[string]any)["name"].(string))
	}
	return names
}

func TestCollectionsAcrossLibrariesFollowAccess(t *testing.T) {
	store, films, _ := twoLibraries(t)
	access := grantFake{"viewer": {films}}

	status, body := listAsUser(t, store, access, "/api/v1/collections", identity.User{ID: "viewer"})
	if status != http.StatusOK || len(namesOf(t, body)) != 1 || namesOf(t, body)[0] != "Alpha" {
		t.Errorf("viewer of Films = %d %v, want only Alpha", status, body)
	}

	_, body = listAsUser(t, store, access, "/api/v1/collections", identity.User{ID: "nobody"})
	if items, ok := body["items"].([]any); !ok || len(items) != 0 {
		t.Errorf("user with no libraries = %v, want an empty list", body["items"])
	}

	_, body = listAsUser(t, store, access, "/api/v1/collections", identity.User{ID: "root", IsAdmin: true})
	if got := namesOf(t, body); len(got) != 2 || got[0] != "Alpha" || got[1] != "Beta" {
		t.Errorf("admin = %v, want Alpha and Beta", got)
	}
}

func TestCollectionsAcrossLibrariesPage(t *testing.T) {
	store, _, _ := twoLibraries(t)
	admin := identity.User{ID: "root", IsAdmin: true}

	_, first := listAsUser(t, store, nil, "/api/v1/collections?limit=1", admin)
	if got := namesOf(t, first); len(got) != 1 || got[0] != "Alpha" || first["next_cursor"] == nil {
		t.Fatalf("first page = %v", first)
	}
	cursor := first["next_cursor"].(string)
	_, second := listAsUser(t, store, nil, "/api/v1/collections?limit=1&cursor="+cursor, admin)
	if got := namesOf(t, second); len(got) != 1 || got[0] != "Beta" || second["next_cursor"] != nil {
		t.Errorf("second page = %v", second)
	}
}
