package browse

import (
	"context"
	"database/sql"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"net/url"
	"reflect"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/db/dbtest"
	"github.com/kownip/moss/internal/platform/identity"
)

// fixedAccess lists the libraries each user may see.
type fixedAccess map[string][]string

func (a fixedAccess) Libraries(_ context.Context, userID string) ([]string, error) {
	return a[userID], nil
}

// titlesEnv serves the browse handlers with access enforced. The X-User header
// names the signed-in user; a request without it has no user.
type titlesEnv struct {
	*env
	url string
	db  *sql.DB
}

func newTitlesEnv(t *testing.T, access identity.Access) *titlesEnv {
	t.Helper()
	database := dbtest.Open(t)
	base := &env{t: t, store: catalog.NewStore(database), dataDir: t.TempDir()}
	mux := api.NewMux()
	New(base.store, base.dataDir, slog.New(slog.NewTextHandler(io.Discard, nil))).WithAccess(access).Routes(mux)
	srv := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if u := r.Header.Get("X-User"); u != "" {
			r = r.WithContext(identity.WithUser(r.Context(), identity.User{ID: u}))
		}
		mux.ServeHTTP(w, r)
	})
	ts := httptest.NewServer(srv)
	t.Cleanup(ts.Close)
	return &titlesEnv{env: base, url: ts.URL, db: database}
}

// get fetches target as user ("" = no signed-in user) and decodes the JSON body.
func (e *titlesEnv) get(user, target string) (int, map[string]any, []byte) {
	e.t.Helper()
	req, err := http.NewRequest(http.MethodGet, e.url+target, nil)
	if err != nil {
		e.t.Fatal(err)
	}
	if user != "" {
		req.Header.Set("X-User", user)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	var body map[string]any
	if len(raw) > 0 {
		if err := json.Unmarshal(raw, &body); err != nil {
			e.t.Fatalf("response is not JSON: %v: %s", err, raw)
		}
	}
	return resp.StatusCode, body, raw
}

// titles returns the title of each item of a list response, in order.
func titles(t *testing.T, body map[string]any) []string {
	t.Helper()
	items, _ := body["items"].([]any)
	var out []string
	for _, it := range items {
		m := it.(map[string]any)
		out = append(out, m["title"].(string))
	}
	return out
}

// series creates a series with one episode file in lib.
func (e *titlesEnv) series(lib catalog.Library, title string) catalog.Series {
	e.t.Helper()
	ctx := context.Background()
	ser := catalog.Series{LibraryID: lib.ID, Title: title, SortTitle: title}
	if err := e.store.CreateSeries(ctx, &ser); err != nil {
		e.t.Fatal(err)
	}
	season := catalog.Season{SeriesID: ser.ID, Number: 1}
	if err := e.store.CreateSeason(ctx, &season); err != nil {
		e.t.Fatal(err)
	}
	ep := catalog.Episode{SeasonID: season.ID, SeriesID: ser.ID, Number: 1, Title: "Pilot"}
	if err := e.store.SaveEpisode(ctx, &ep); err != nil {
		e.t.Fatal(err)
	}
	f := catalog.VideoFile{OwnerKind: catalog.OwnerEpisode, OwnerID: ep.ID, LibraryID: lib.ID,
		RelPath: title + ".mkv", Size: 100, MTime: time.UnixMilli(1000), Version: "v1"}
	if err := e.store.SaveVideoFile(ctx, &f, nil); err != nil {
		e.t.Fatal(err)
	}
	return ser
}

// seedTitles adds Alpha, Bravo and Charlie (movies) and Delta (a series), added
// in that order: Alpha and Bravo to films A, Charlie to films B, Delta to shows.
func seedTitles(t *testing.T, e *titlesEnv) (films, filmsB, shows catalog.Library) {
	t.Helper()
	films = e.library()
	filmsB = catalog.Library{Name: "Films B", Kind: catalog.KindMovies, RootPath: "/films-b"}
	if err := e.store.CreateLibrary(context.Background(), &filmsB); err != nil {
		t.Fatal(err)
	}
	shows = catalog.Library{Name: "Shows", Kind: catalog.KindShows, RootPath: "/shows"}
	if err := e.store.CreateLibrary(context.Background(), &shows); err != nil {
		t.Fatal(err)
	}
	// Titles added in the same millisecond would tie on added_at; the sleeps
	// keep the order the test asserts.
	add := func(f func()) {
		f()
		time.Sleep(2 * time.Millisecond)
	}
	add(func() { e.file(films, e.movie(films, "Alpha"), "alpha.mkv") })
	add(func() { e.file(films, e.movie(films, "Bravo"), "bravo.mkv") })
	add(func() { e.file(filmsB, e.movie(filmsB, "Charlie"), "charlie.mkv") })
	add(func() { e.series(shows, "Delta") })
	return films, filmsB, shows
}

func TestTitlesAcrossLibrariesDefaultToNewestAdded(t *testing.T) {
	e := newTitlesEnv(t, nil)
	films, filmsB, shows := seedTitles(t, e)

	status, body, raw := e.get("", "/api/v1/titles")
	if status != http.StatusOK {
		t.Fatalf("status = %d: %s", status, raw)
	}
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Delta", "Charlie", "Bravo", "Alpha"}) {
		t.Errorf("titles = %v", got)
	}
	if body["has_more"] != false || body["next_cursor"] != nil {
		t.Errorf("has_more = %v, next_cursor = %v", body["has_more"], body["next_cursor"])
	}
	items := body["items"].([]any)
	first := items[0].(map[string]any)
	if first["kind"] != "series" || first["library_id"] != shows.ID {
		t.Errorf("first item = %v", first)
	}
	if items[1].(map[string]any)["library_id"] != filmsB.ID || items[3].(map[string]any)["library_id"] != films.ID {
		t.Errorf("library ids are wrong: %v", items)
	}
}

func TestTitlesPagesWithHasMore(t *testing.T) {
	e := newTitlesEnv(t, nil)
	seedTitles(t, e)

	status, body, raw := e.get("", "/api/v1/titles?limit=2&sort=title")
	if status != http.StatusOK {
		t.Fatalf("first page = %d: %s", status, raw)
	}
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Alpha", "Bravo"}) {
		t.Fatalf("first page = %v", got)
	}
	if body["has_more"] != true || body["next_cursor"] == nil {
		t.Fatalf("first page has_more = %v, next_cursor = %v", body["has_more"], body["next_cursor"])
	}
	cursor := url.QueryEscape(body["next_cursor"].(string))

	status, body, raw = e.get("", "/api/v1/titles?limit=2&sort=title&cursor="+cursor)
	if status != http.StatusOK {
		t.Fatalf("second page = %d: %s", status, raw)
	}
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Charlie", "Delta"}) {
		t.Errorf("second page = %v", got)
	}
	if body["has_more"] != false || body["next_cursor"] != nil {
		t.Errorf("last page has_more = %v, next_cursor = %v", body["has_more"], body["next_cursor"])
	}
}

func TestTitlesSortAndFilterErrors(t *testing.T) {
	e := newTitlesEnv(t, nil)
	films, _, _ := seedTitles(t, e)

	cases := []struct {
		target string
		code   string
	}{
		{"/api/v1/titles?sort=popularity", "invalid_sort"},
		{"/api/v1/titles?kind=album", "invalid_kind"},
		{"/api/v1/titles?year=20x5", "invalid_year"},
		{"/api/v1/titles?library_id=", "invalid_library_id"},
		{"/api/v1/titles?limit=0", "invalid_limit"},
		{"/api/v1/titles?cursor=%%%", "invalid_query_string"},
		{"/api/v1/titles?cursor=bogus", "invalid_cursor"},
		{"/api/v1/libraries/" + films.ID + "/titles?sort=popularity", "invalid_sort"},
	}
	for _, c := range cases {
		status, _, raw := e.get("", c.target)
		if status != http.StatusBadRequest || errorCode(t, raw) != c.code {
			t.Errorf("%s = %d %s, want 400 %s", c.target, status, raw, c.code)
		}
	}

	// A cursor made for one sort does not page another.
	_, body, _ := e.get("", "/api/v1/titles?limit=1&sort=title")
	cursor := url.QueryEscape(body["next_cursor"].(string))
	status, _, raw := e.get("", "/api/v1/titles?sort=added_desc&cursor="+cursor)
	if status != http.StatusBadRequest || errorCode(t, raw) != "invalid_cursor" {
		t.Errorf("cursor across sorts = %d %s", status, raw)
	}
}

func TestTitlesFiltersNarrowTheSortedList(t *testing.T) {
	e := newTitlesEnv(t, nil)
	films, filmsB, shows := seedTitles(t, e)

	cases := []struct {
		target string
		want   []string
	}{
		{"/api/v1/titles?kind=movie&sort=title", []string{"Alpha", "Bravo", "Charlie"}},
		{"/api/v1/titles?kind=series", []string{"Delta"}},
		{"/api/v1/titles?library_id=" + films.ID + "&sort=title", []string{"Alpha", "Bravo"}},
		{"/api/v1/titles?library_id=" + films.ID + "&library_id=" + filmsB.ID + "&sort=title", []string{"Alpha", "Bravo", "Charlie"}},
		{"/api/v1/titles?library_id=" + shows.ID + "&kind=movie", nil},
		{"/api/v1/titles?year=2099", nil},
	}
	for _, c := range cases {
		status, body, raw := e.get("", c.target)
		if status != http.StatusOK {
			t.Fatalf("%s = %d: %s", c.target, status, raw)
		}
		if got := titles(t, body); !reflect.DeepEqual(got, c.want) {
			t.Errorf("%s = %v, want %v", c.target, got, c.want)
		}
	}
}

func TestTitlesAccessIsAppliedBeforeThePage(t *testing.T) {
	// The fixed access is set once the libraries exist, so it names their ids.
	access := fixedAccess{}
	e := newTitlesEnv(t, access)
	films, filmsB, shows := seedTitles(t, e)
	access["u1"] = []string{films.ID}
	access["u2"] = []string{shows.ID, filmsB.ID}

	// u1 sees films A only, so a page of one never hands back a hidden title.
	var seen []string
	target := "/api/v1/titles?limit=1&sort=title"
	for pages := 0; pages < 5; pages++ {
		status, body, raw := e.get("u1", target)
		if status != http.StatusOK {
			t.Fatalf("u1 page = %d: %s", status, raw)
		}
		seen = append(seen, titles(t, body)...)
		if body["has_more"] != true {
			break
		}
		target = "/api/v1/titles?limit=1&sort=title&cursor=" + url.QueryEscape(body["next_cursor"].(string))
	}
	if !reflect.DeepEqual(seen, []string{"Alpha", "Bravo"}) {
		t.Errorf("u1 saw %v, want only films A", seen)
	}

	// A filter for a library the user cannot see matches nothing.
	if _, body, _ := e.get("u1", "/api/v1/titles?library_id="+filmsB.ID); len(titles(t, body)) != 0 {
		t.Errorf("u1 filtered to films B saw %v", titles(t, body))
	}
	// Two libraries the user can see, one of them the filter.
	if _, body, _ := e.get("u2", "/api/v1/titles?sort=title&library_id="+shows.ID+"&library_id="+films.ID); !reflect.DeepEqual(titles(t, body), []string{"Delta"}) {
		t.Errorf("u2 saw %v, want the series only", titles(t, body))
	}
	// No signed-in user sees nothing.
	if _, body, _ := e.get("", "/api/v1/titles"); len(titles(t, body)) != 0 {
		t.Errorf("anonymous saw %v", titles(t, body))
	}
	// A library list for a hidden library answers as if it did not exist.
	if status, _, _ := e.get("u1", "/api/v1/libraries/"+filmsB.ID+"/titles"); status != http.StatusNotFound {
		t.Errorf("u1 hidden library list = %d, want 404", status)
	}
}

func TestLibraryTitlesTakeTheSortParameter(t *testing.T) {
	e := newTitlesEnv(t, nil)
	films, _, shows := seedTitles(t, e)

	_, body, _ := e.get("", "/api/v1/libraries/"+films.ID+"/titles")
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Alpha", "Bravo"}) {
		t.Errorf("default sort = %v, want title order", got)
	}
	_, body, _ = e.get("", "/api/v1/libraries/"+films.ID+"/titles?sort=added_desc")
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Bravo", "Alpha"}) {
		t.Errorf("added_desc = %v", got)
	}
	_, body, _ = e.get("", "/api/v1/libraries/"+shows.ID+"/titles?sort=added_desc")
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Delta"}) {
		t.Errorf("shows added_desc = %v", got)
	}
	// The per-library list has has_more too.
	_, body, _ = e.get("", "/api/v1/libraries/"+films.ID+"/titles?limit=1&sort=added_desc")
	if body["has_more"] != true || body["next_cursor"] == nil {
		t.Errorf("first page has_more = %v", body["has_more"])
	}
}
