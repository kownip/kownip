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
)

// fixture is one library with two collections: "Saga" holds three movies,
// "Pair" holds two, and "Loner" holds one.
type fixture struct {
	srv     *httptest.Server
	libID   string
	sagaID  string
	members []string
}

func newFixture(t *testing.T) fixture {
	t.Helper()
	ctx := context.Background()
	store := catalog.NewStore(dbtest.Open(t))
	lib := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: "/media/films"}
	if err := store.CreateLibrary(ctx, &lib); err != nil {
		t.Fatal(err)
	}
	mux := api.NewMux()
	New(store, slog.New(slog.NewTextHandler(io.Discard, nil))).Routes(mux)
	srv := httptest.NewServer(mux)
	t.Cleanup(srv.Close)

	f := fixture{srv: srv, libID: lib.ID}
	add := func(title string, year int, release, collection, providerID string) string {
		m := catalog.Movie{LibraryID: lib.ID, Title: title, SortTitle: title, Year: year}
		if err := store.CreateMovie(ctx, &m); err != nil {
			t.Fatal(err)
		}
		u := catalog.MovieUpdate{Title: title, SortTitle: title, Year: year, ReleaseDate: release, MatchStatus: catalog.MatchMatched}
		if collection != "" {
			u.CollectionName = collection
			u.Collection = &catalog.CollectionRef{Provider: "tmdb", ProviderID: providerID, Name: collection}
		}
		if err := store.ApplyMovieMetadata(ctx, m.ID, u); err != nil {
			t.Fatal(err)
		}
		return m.ID
	}
	// Saga's first film has no release date and is added first, so release
	// order must put the dated ones before it.
	undated := add("Saga Undated", 0, "", "Saga", "1")
	f.members = []string{
		add("Saga Two", 2002, "2002-05-01", "Saga", "1"),
		add("Saga One", 2001, "2001-05-01", "Saga", "1"),
		undated,
	}
	add("Pair A", 1990, "1990-01-01", "Pair", "2")
	add("Pair B", 1991, "1991-01-01", "Pair", "2")
	add("Loner", 1980, "1980-01-01", "Loner", "3")
	add("Standalone", 1970, "1970-01-01", "", "")

	libs, err := store.ListLibraries(ctx)
	if err != nil || len(libs) != 1 {
		t.Fatalf("libraries = %v, %v", libs, err)
	}
	f.sagaID = collectionIDByName(t, store, lib.ID, "Saga")
	return f
}

func collectionIDByName(t *testing.T, store *catalog.Store, libID, name string) string {
	t.Helper()
	page, err := store.CollectionsPage(context.Background(), libID, 1, "", "", 50)
	if err != nil {
		t.Fatal(err)
	}
	for _, c := range page {
		if c.Name == name {
			return c.ID
		}
	}
	t.Fatalf("no collection %q", name)
	return ""
}

func get(t *testing.T, srv *httptest.Server, path string) (int, map[string]any) {
	t.Helper()
	resp, err := http.Get(srv.URL + path)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	var body map[string]any
	_ = json.NewDecoder(resp.Body).Decode(&body)
	return resp.StatusCode, body
}

func TestListLibraryCollectionsMinItems(t *testing.T) {
	f := newFixture(t)
	status, body := get(t, f.srv, "/api/v1/libraries/"+f.libID+"/collections")
	if status != http.StatusOK {
		t.Fatalf("list = %d %v", status, body)
	}
	items := body["items"].([]any)
	if len(items) != 2 {
		t.Fatalf("default min_items 2 gave %d collections, want Pair and Saga", len(items))
	}
	if first := items[0].(map[string]any); first["name"] != "Pair" || first["source"] != "provider" || first["item_count"] != float64(2) {
		t.Errorf("first = %v", first)
	}
	if body["next_cursor"] != nil {
		t.Errorf("next_cursor = %v, want null", body["next_cursor"])
	}

	_, body = get(t, f.srv, "/api/v1/libraries/"+f.libID+"/collections?min_items=1")
	if n := len(body["items"].([]any)); n != 3 {
		t.Errorf("min_items=1 gave %d, want 3", n)
	}
	if status, _ := get(t, f.srv, "/api/v1/libraries/"+f.libID+"/collections?min_items=0"); status != http.StatusBadRequest {
		t.Errorf("min_items=0 = %d, want 400", status)
	}
}

func TestListLibraryCollectionsPaging(t *testing.T) {
	f := newFixture(t)
	status, first := get(t, f.srv, "/api/v1/libraries/"+f.libID+"/collections?min_items=1&limit=2")
	if status != http.StatusOK || first["next_cursor"] == nil {
		t.Fatalf("first page = %d %v", status, first)
	}
	cursor := first["next_cursor"].(string)
	_, second := get(t, f.srv, "/api/v1/libraries/"+f.libID+"/collections?min_items=1&limit=2&cursor="+cursor)
	items := second["items"].([]any)
	if len(items) != 1 || items[0].(map[string]any)["name"] != "Saga" {
		t.Fatalf("second page = %v", second)
	}
	if second["next_cursor"] != nil {
		t.Errorf("last page next_cursor = %v", second["next_cursor"])
	}
	if status, _ := get(t, f.srv, "/api/v1/libraries/"+f.libID+"/collections?cursor=!!"); status != http.StatusBadRequest {
		t.Errorf("bad cursor = %d, want 400", status)
	}
}

func TestGetCollectionMembersInReleaseOrder(t *testing.T) {
	f := newFixture(t)
	status, body := get(t, f.srv, "/api/v1/collections/"+f.sagaID)
	if status != http.StatusOK {
		t.Fatalf("get = %d %v", status, body)
	}
	if body["item_count"] != float64(3) || body["name"] != "Saga" || body["library_id"] != f.libID {
		t.Fatalf("collection = %v", body)
	}
	items := body["items"].([]any)
	if len(items) != 3 {
		t.Fatalf("members = %v", items)
	}
	order := []string{
		items[0].(map[string]any)["id"].(string),
		items[1].(map[string]any)["id"].(string),
		items[2].(map[string]any)["id"].(string),
	}
	// Oldest release first; the undated movie is last.
	if order[0] != f.members[1] || order[1] != f.members[0] || order[2] != f.members[2] {
		t.Errorf("order = %v, want One, Two, Undated", order)
	}
	if items[2].(map[string]any)["release_date"] != nil {
		t.Errorf("undated release_date = %v, want null", items[2].(map[string]any)["release_date"])
	}

	if status, _ := get(t, f.srv, "/api/v1/collections/ghost"); status != http.StatusNotFound {
		t.Errorf("missing collection = %d, want 404", status)
	}
}
