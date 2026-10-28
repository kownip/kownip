package libraries

import (
	"context"
	"net/http"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

func TestCreateLibraryKinds(t *testing.T) {
	cases := []struct {
		name     string
		kind     string
		status   int
		wantCode string
	}{
		{"movies", "movies", http.StatusCreated, ""},
		{"shows", "shows", http.StatusCreated, ""},
		{"unknown", "music", http.StatusBadRequest, "invalid_kind"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			store, ts := newTestServer(t)
			status, body := callJSON(t, ts, "POST", "/api/v1/libraries", map[string]any{
				"name": "Library", "kind": tc.kind, "root_path": t.TempDir(),
			})
			if status != tc.status {
				t.Fatalf("POST = %d %v, want %d", status, body, tc.status)
			}
			if tc.wantCode != "" {
				if got := patchErrorCode(body); got != tc.wantCode {
					t.Errorf("error code = %q, want %q", got, tc.wantCode)
				}
				return
			}
			if body["kind"] != tc.kind {
				t.Errorf("kind = %v, want %q", body["kind"], tc.kind)
			}
			libs, err := store.ListLibraries(context.Background())
			if err != nil || len(libs) != 1 || libs[0].Kind != tc.kind {
				t.Errorf("stored libraries = %+v, %v", libs, err)
			}
		})
	}
}

func newShowLibrary(t *testing.T, store *catalog.Store) catalog.Library {
	t.Helper()
	lib := catalog.Library{Name: "Shows", Kind: catalog.KindShows, RootPath: "/media/shows"}
	if err := store.CreateLibrary(context.Background(), &lib); err != nil {
		t.Fatal(err)
	}
	return lib
}

// addMovieFile gives films one matched movie and one live, unprobed file.
func addMovieFile(t *testing.T, store *catalog.Store, lib catalog.Library, size int64) {
	t.Helper()
	ctx := context.Background()
	m := catalog.Movie{LibraryID: lib.ID, Title: "Film", SortTitle: "Film", MatchStatus: catalog.MatchMatched}
	if err := store.CreateMovie(ctx, &m); err != nil {
		t.Fatal(err)
	}
	f := catalog.VideoFile{
		OwnerKind: catalog.OwnerMovie, OwnerID: m.ID, LibraryID: lib.ID, RelPath: "film.mkv",
		Size: size, MTime: time.UnixMilli(1000), Version: "v1",
	}
	if err := store.SaveVideoFile(ctx, &f, nil); err != nil {
		t.Fatal(err)
	}
}

// addShowFiles gives shows one series with a season, two episodes and one file.
func addShowFiles(t *testing.T, store *catalog.Store, lib catalog.Library, size int64) {
	t.Helper()
	ctx := context.Background()
	ser := catalog.Series{LibraryID: lib.ID, Title: "Show", SortTitle: "Show"}
	if err := store.CreateSeries(ctx, &ser); err != nil {
		t.Fatal(err)
	}
	season := catalog.Season{SeriesID: ser.ID, Number: 1}
	if err := store.CreateSeason(ctx, &season); err != nil {
		t.Fatal(err)
	}
	var first catalog.Episode
	for i := 1; i <= 2; i++ {
		ep := catalog.Episode{SeasonID: season.ID, SeriesID: ser.ID, Number: i, Title: "Episode"}
		if err := store.SaveEpisode(ctx, &ep); err != nil {
			t.Fatal(err)
		}
		if i == 1 {
			first = ep
		}
	}
	f := catalog.VideoFile{
		OwnerKind: catalog.OwnerEpisode, OwnerID: first.ID, LibraryID: lib.ID, RelPath: "e1.mkv",
		Size: size, MTime: time.UnixMilli(1000), Version: "v1",
	}
	if err := store.SaveVideoFile(ctx, &f, nil); err != nil {
		t.Fatal(err)
	}
}

func TestLibraryJSONCounts(t *testing.T) {
	store, ts := newTestServer(t)
	films := newLibrary(t, store, 0)
	shows := newShowLibrary(t, store)
	addMovieFile(t, store, films, 123)
	addShowFiles(t, store, shows, 456)

	status, body := callJSON(t, ts, "GET", "/api/v1/libraries", nil)
	if status != http.StatusOK {
		t.Fatalf("GET = %d %v", status, body)
	}
	items := body["items"].([]any)
	if len(items) != 2 {
		t.Fatalf("items = %v", items)
	}
	filmItem := items[0].(map[string]any)
	filmCounts := filmItem["counts"].(map[string]any)
	wantFilm := map[string]float64{"movies": 1, "files": 1, "unprobed": 1, "unmatched": 0}
	for k, want := range wantFilm {
		if got := filmCounts[k]; got != want {
			t.Errorf("films counts[%s] = %v, want %v", k, got, want)
		}
	}
	for _, k := range []string{"series", "seasons", "episodes"} {
		if _, ok := filmCounts[k]; ok {
			t.Errorf("films counts has %q, want it omitted", k)
		}
	}
	if filmItem["size_bytes"] != float64(123) {
		t.Errorf("films size_bytes = %v, want 123", filmItem["size_bytes"])
	}

	showItem := items[1].(map[string]any)
	showCounts := showItem["counts"].(map[string]any)
	wantShow := map[string]float64{"series": 1, "seasons": 1, "episodes": 2, "files": 1, "unprobed": 1, "unmatched": 1}
	for k, want := range wantShow {
		if got := showCounts[k]; got != want {
			t.Errorf("shows counts[%s] = %v, want %v", k, got, want)
		}
	}
	if _, ok := showCounts["movies"]; ok {
		t.Error("shows counts has movies, want it omitted")
	}
	if showItem["size_bytes"] != float64(456) {
		t.Errorf("shows size_bytes = %v, want 456", showItem["size_bytes"])
	}

	status, body = callJSON(t, ts, "GET", "/api/v1/libraries/"+shows.ID, nil)
	if status != http.StatusOK {
		t.Fatalf("GET one = %d %v", status, body)
	}
	got := body["counts"].(map[string]any)
	if got["series"] != float64(1) || got["seasons"] != float64(1) ||
		got["episodes"] != float64(2) || body["size_bytes"] != float64(456) {
		t.Errorf("get library counts = %v, size_bytes = %v", got, body["size_bytes"])
	}
}
