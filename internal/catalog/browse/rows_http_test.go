package browse

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/url"
	"reflect"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

// seedRows adds three movies to films A, added in order Alpha, Bravo, Charlie,
// with ratings 6.0, 9.0 and none, and Delta, a series in shows, rated 3.0.
// Alpha and Charlie are Anime.
func seedRows(t *testing.T, e *titlesEnv) (films, shows catalog.Library) {
	t.Helper()
	ctx := context.Background()
	films = e.library()
	shows = catalog.Library{Name: "Shows", Kind: catalog.KindShows, RootPath: "/shows"}
	if err := e.store.CreateLibrary(ctx, &shows); err != nil {
		t.Fatal(err)
	}
	rated := func(v float64) json.RawMessage {
		return json.RawMessage(fmt.Sprintf(`[{"source":"tmdb","value":%v,"votes":1}]`, v))
	}
	add := func(title string, rating json.RawMessage, genres ...string) {
		m := e.movie(films, title)
		e.file(films, m, title+".mkv")
		u := catalog.MovieUpdate{Title: title, SortTitle: title, Ratings: rating, Genres: genres, MatchStatus: catalog.MatchMatched}
		if err := e.store.ApplyMovieMetadata(ctx, m.ID, u); err != nil {
			t.Fatal(err)
		}
		time.Sleep(2 * time.Millisecond)
	}
	add("Alpha", rated(6.0), "Anime")
	add("Bravo", rated(9.0), "Drama")
	add("Charlie", nil, "Anime")
	delta := e.series(shows, "Delta")
	u := catalog.SeriesUpdate{Title: "Delta", SortTitle: "Delta", Ratings: rated(3.0), MatchStatus: catalog.MatchMatched}
	if err := e.store.ApplySeriesMetadata(ctx, delta.ID, u); err != nil {
		t.Fatal(err)
	}
	return films, shows
}

func TestRowsListsTheOfferedRows(t *testing.T) {
	e := newTitlesEnv(t, nil)
	status, body, raw := e.get("", "/api/v1/rows")
	if status != http.StatusOK {
		t.Fatalf("status = %d: %s", status, raw)
	}
	want := []map[string]any{
		{"id": "just_added", "title": "Just added", "sort": "added_desc"},
		{"id": "top_rated", "title": "Top rated", "sort": "rating_desc"},
	}
	if got := body["items"]; !reflect.DeepEqual(got, toAny(want)) {
		t.Errorf("rows = %v", got)
	}
}

func toAny(in []map[string]any) []any {
	out := make([]any, 0, len(in))
	for _, m := range in {
		out = append(out, m)
	}
	return out
}

func TestRowsAreSortedByTheirTemplate(t *testing.T) {
	e := newTitlesEnv(t, nil)
	seedRows(t, e)

	_, body, raw := e.get("", "/api/v1/rows/just_added")
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Delta", "Charlie", "Bravo", "Alpha"}) {
		t.Errorf("just_added = %v: %s", got, raw)
	}
	_, body, _ = e.get("", "/api/v1/rows/top_rated")
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Bravo", "Alpha", "Delta", "Charlie"}) {
		t.Errorf("top_rated = %v", got)
	}
}

func TestRowFilterIsAnIntersection(t *testing.T) {
	e := newTitlesEnv(t, nil)
	_, shows := seedRows(t, e)

	// "Anime plus Just added" is the row with a genre filter.
	_, body, raw := e.get("", "/api/v1/rows/just_added?genre=Anime")
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Charlie", "Alpha"}) {
		t.Errorf("anime just added = %v: %s", got, raw)
	}
	_, body, _ = e.get("", "/api/v1/rows/top_rated?genre=Anime&kind=movie")
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Alpha", "Charlie"}) {
		t.Errorf("anime top rated = %v", got)
	}
	_, body, _ = e.get("", "/api/v1/rows/top_rated?library_id="+shows.ID)
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Delta"}) {
		t.Errorf("top rated in shows = %v", got)
	}
}

func TestRowPagesWithHasMore(t *testing.T) {
	e := newTitlesEnv(t, nil)
	seedRows(t, e)

	status, body, raw := e.get("", "/api/v1/rows/top_rated?limit=2")
	if status != http.StatusOK || body["has_more"] != true {
		t.Fatalf("first page = %d has_more %v: %s", status, body["has_more"], raw)
	}
	cursor := url.QueryEscape(body["next_cursor"].(string))
	_, body, _ = e.get("", "/api/v1/rows/top_rated?limit=2&cursor="+cursor)
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Delta", "Charlie"}) {
		t.Errorf("second page = %v", got)
	}
	if body["has_more"] != false || body["next_cursor"] != nil {
		t.Errorf("last page has_more = %v", body["has_more"])
	}

	// A cursor from one row does not page another.
	_, first, _ := e.get("", "/api/v1/rows/just_added?limit=1")
	cursor = url.QueryEscape(first["next_cursor"].(string))
	status, _, raw = e.get("", "/api/v1/rows/top_rated?cursor="+cursor)
	if status != http.StatusBadRequest || errorCode(t, raw) != "invalid_cursor" {
		t.Errorf("cursor across rows = %d %s", status, raw)
	}
}

func TestRowErrors(t *testing.T) {
	e := newTitlesEnv(t, nil)
	seedRows(t, e)

	cases := []struct {
		target string
		status int
		code   string
	}{
		{"/api/v1/rows/nope", http.StatusNotFound, "not_found"},
		{"/api/v1/rows/just_added?sort=title", http.StatusBadRequest, "invalid_sort"},
		{"/api/v1/rows/just_added?q=alpha", http.StatusBadRequest, "invalid_query"},
		{"/api/v1/rows/just_added?kind=album", http.StatusBadRequest, "invalid_kind"},
	}
	for _, c := range cases {
		status, _, raw := e.get("", c.target)
		if status != c.status || errorCode(t, raw) != c.code {
			t.Errorf("%s = %d %s, want %d %s", c.target, status, raw, c.status, c.code)
		}
	}
	// Naming the row's own sort is allowed.
	if status, _, raw := e.get("", "/api/v1/rows/just_added?sort=added_desc"); status != http.StatusOK {
		t.Errorf("own sort = %d %s", status, raw)
	}
}

func TestRowsRespectAccess(t *testing.T) {
	access := fixedAccess{}
	e := newTitlesEnv(t, access)
	films, shows := seedRows(t, e)
	access["u1"] = []string{films.ID}

	_, body, _ := e.get("u1", "/api/v1/rows/just_added")
	if got := titles(t, body); !reflect.DeepEqual(got, []string{"Charlie", "Bravo", "Alpha"}) {
		t.Errorf("u1 just_added = %v", got)
	}
	_, body, _ = e.get("u1", "/api/v1/rows/just_added?library_id="+shows.ID)
	if got := titles(t, body); len(got) != 0 {
		t.Errorf("u1 filtered to shows saw %v", got)
	}
}
